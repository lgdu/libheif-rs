// SPDX-License-Identifier: LGPL-3.0-or-later
//! Three-channel ICC.1 floating-point multi-process elements. Unlike
//! lutAToBType, numeric XYZ components in an mpet are already in PCS units.
use super::{
    IccIntent, Profile, Result,
    pipeline::{decode_reference_black, encode_reference_black, interpolate},
    word,
};
use crate::DecodeError::{Invalid, Limit, Unsupported};

#[derive(Debug)]
enum Element {
    Matrix([f64; 12]),
    Clut([usize; 3], Vec<f32>, f64),
    Curves(Vec<curve::Curve>, Vec<usize>),
}

#[derive(Debug)]
pub(super) struct Pipeline {
    elements: Vec<Element>,
    order: Vec<usize>,
    black: bool,
}

fn float(data: &[u8]) -> Result<f32> {
    let v = f32::from_bits(word(data) as u32);
    if v.is_finite() {
        Ok(v)
    } else {
        Err(Invalid("non-finite ICC element"))
    }
}

mod curve;

fn entries<T>(
    tag: &[u8],
    head: usize,
    n: usize,
    parse: impl Fn(&[u8]) -> Result<T>,
) -> Result<(Vec<T>, Vec<usize>)> {
    let bad = Invalid("ICC element ranges");
    let directory = tag.get(head..head + 8 * n).ok_or(bad)?;
    let mut ranges: Vec<(usize, usize)> = Vec::new();
    let mut order = Vec::with_capacity(n);
    for entry in directory.chunks_exact(8) {
        let start = word(entry);
        let end = start.checked_add(word(&entry[4..])).ok_or(bad)?;
        if start < head + 8 * n || start % 4 != 0 || end > tag.len() || end <= start {
            return Err(bad);
        }
        let id = if let Some(id) = ranges.iter().position(|&r| r == (start, end)) {
            id
        } else {
            if ranges.iter().any(|&(lo, hi)| start < hi && lo < end) {
                return Err(bad);
            }
            ranges.push((start, end));
            ranges.len() - 1
        };
        order.push(id);
    }
    let elements = ranges
        .into_iter()
        .map(|(s, e)| parse(&tag[s..e]))
        .collect::<Result<Vec<_>>>()?;

    Ok((elements, order))
}

impl Element {
    fn parse(bytes: &[u8]) -> Result<Self> {
        let bad = Invalid("ICC multi-process element");
        if bytes.len() < 12 || bytes[4..8] != [0; 4] {
            return Err(bad);
        }
        if bytes[8..12] != [0, 3, 0, 3] {
            return Err(Unsupported("ICC multi-process channels"));
        }
        match &bytes[..4] {
            b"cvst" => {
                let (curves, order) = entries(bytes, 12, 3, curve::Curve::parse)?;
                Ok(Self::Curves(curves, order))
            }
            b"matf" => {
                if bytes.len() != 60 {
                    return Err(bad);
                }
                let mut m = [0.; 12];
                for (val, data) in m.iter_mut().zip(bytes[12..].chunks_exact(4)) {
                    *val = f64::from(float(data)?);
                }
                Ok(Self::Matrix(m))
            }
            b"clut" => {
                if bytes.len() < 28 || bytes[15..28] != [0; 13] {
                    return Err(bad);
                }
                let dims: [usize; 3] = std::array::from_fn(|i| bytes[12 + i] as usize);
                // Three u8 dimensions, three f32 output samples per node.
                let n = dims.iter().product::<usize>() * 3;
                if dims.contains(&0) || dims.contains(&1) || bytes.len() != 28 + 4 * n {
                    return Err(bad);
                }
                let mut values = Vec::new();
                values.try_reserve_exact(n).map_err(|_| Limit)?;
                let mut peak = 0f32;
                for f in bytes[28..].chunks_exact(4) {
                    let value = float(f)?;
                    peak = peak.max(value.abs());
                    values.push(value);
                }
                Ok(Self::Clut(dims, values, f64::from(peak)))
            }
            _ => Err(Unsupported("ICC multi-process element type")),
        }
    }

    fn apply(&self, v: [f64; 3]) -> [f64; 3] {
        match self {
            Self::Matrix(m) => std::array::from_fn(|i| {
                let p = 3 * i;
                m[p] * v[0] + m[p + 1] * v[1] + m[p + 2] * v[2] + m[9 + i]
            }),
            Self::Curves(curves, order) => std::array::from_fn(|i| curves[order[i]].apply(v[i])),
            Self::Clut(d, c, _) => interpolate(*d, v, false, |i| f64::from(c[i])),
        }
    }
}

impl Pipeline {
    // A floating-point tag has priority. In its presence, no other intent
    // or older A2B/B2A table may be silently substituted for this direction.
    pub(super) fn display(
        data: &[u8],
        profile: &Profile<'_>,
        intent: IccIntent,
        output: bool,
    ) -> Result<Option<Self>> {
        let Some(tag) = select(profile, intent, output)? else {
            return Ok(None);
        };
        if &data[20..24] != b"XYZ " {
            return Err(Unsupported("ICC multi-process PCS"));
        }
        let mut pipeline = Self::parse(data, tag)?;
        pipeline.black = intent.reference_black();
        Ok(Some(pipeline))
    }

    pub(super) fn parse(data: &[u8], tag: &[u8]) -> Result<Self> {
        if data[8] != 4 || data[9] < 0x30 || &tag[..4] != b"mpet" {
            return Err(Unsupported("ICC multi-process version or tag"));
        }
        let bad = Invalid("ICC multi-process directory");
        if tag.len() < 16 || tag[4..8] != [0; 4] {
            return Err(bad);
        }
        if tag[8..12] != [0, 3, 0, 3] {
            return Err(Unsupported("ICC multi-process channels"));
        }
        let n = word(&tag[12..]);
        if n == 0 {
            return Err(bad);
        }
        if n > 64 {
            return Err(Limit);
        }
        let (elements, order) = entries(tag, 16, n, Element::parse)?;
        // Exact aliases cost no duplicate table storage but each application
        // counts. Bound affine amplification before accepting the transform.
        let mut peak = 1.;
        for &i in &order {
            peak = match &elements[i] {
                Element::Matrix(m) => (0..3)
                    .map(|j| {
                        m[9 + j].abs()
                            + peak * (m[3 * j].abs() + m[3 * j + 1].abs() + m[3 * j + 2].abs())
                    })
                    .fold(0., f64::max),
                Element::Clut(_, _, max) => *max,
                Element::Curves(curves, _) => {
                    curves.iter().map(|c| c.bound(peak)).fold(0., f64::max)
                }
            };
            if !peak.is_finite() || peak > f64::from(f32::MAX) {
                return Err(Limit);
            }
        }
        Ok(Self {
            elements,
            order,
            black: false,
        })
    }

    pub(super) fn apply(&self, mut rgb: [f64; 3]) -> [f64; 3] {
        for &id in &self.order {
            rgb = self.elements[id].apply(rgb);
        }
        rgb
    }
    pub(super) fn source(&self, rgb: [u16; 3]) -> [f64; 3] {
        let v = self.apply(rgb.map(|c| f64::from(c) / 65535.));
        if self.black {
            decode_reference_black(v)
        } else {
            v
        }
    }
    pub(super) fn target(&self, xyz: [f64; 3]) -> [f64; 3] {
        self.apply(if self.black {
            encode_reference_black(xyz)
        } else {
            xyz
        })
    }
}

pub(super) fn select<'a>(
    profile: &Profile<'a>,
    intent: IccIntent,
    output: bool,
) -> Result<Option<&'a [u8]>> {
    let mut key = if output { *b"B2D0" } else { *b"D2B0" };
    key[3] = match intent {
        IccIntent::Perceptual => b'0',
        IccIntent::RelativeColorimetric => b'1',
        IccIntent::Saturation => b'2',
        IccIntent::AbsoluteColorimetric => b'3',
    };
    if let Some(tag) = profile.tags().get(&key) {
        return Ok(Some(tag));
    }
    if profile
        .tags()
        .keys()
        .any(|s| s[..3] == key[..3] && matches!(s[3], b'0'..=b'3'))
    {
        return Err(Unsupported("missing ICC multi-process intent"));
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::super::{IccDeviceLink, IccIntent, IccLut, IccSource, IccTarget};

    #[test]
    fn p235_shared_float_elements_run_in_order_only_as_an_explicit_link() {
        let mut data = IccLut::identity_profile(true);
        data.truncate(144);
        data[8..10].copy_from_slice(&[4, 0x30]);
        data[12..24].copy_from_slice(b"linkRGB RGB ");
        data[132..136].copy_from_slice(b"D2B0");
        data[140..144].copy_from_slice(&92u32.to_be_bytes());
        data.extend(b"mpet\0\0\0\0\0\x03\0\x03");
        data.extend(
            [2u32, 32, 60, 32, 60]
                .into_iter()
                .flat_map(u32::to_be_bytes),
        );
        data.extend(b"matf\0\0\0\0\0\x03\0\x03");
        let m = [0.5f32, 0., 0., 0., 0.5, 0., 0., 0., 0.5, 0., 0.125, 0.25];
        data.extend(m.into_iter().flat_map(f32::to_be_bytes));
        let len = data.len() as u32;
        data[..4].copy_from_slice(&len.to_be_bytes());
        assert!(IccSource::from_profile(&data, IccIntent::Perceptual).is_err());
        assert!(IccTarget::from_profile(&data, IccIntent::Perceptual).is_err());
        let link = IccDeviceLink::from_profile(&data).unwrap();
        assert_eq!(link.transform_rgb16([u16::MAX; 3]), [16384, 28672, 40959]);
        data[172..176].copy_from_slice(&56u32.to_be_bytes());
        assert!(IccDeviceLink::from_profile(&data).is_err());
        data[172..176].copy_from_slice(&60u32.to_be_bytes());
        data[188..192].copy_from_slice(&f32::NAN.to_be_bytes());
        assert!(IccDeviceLink::from_profile(&data).is_err());
    }
}
