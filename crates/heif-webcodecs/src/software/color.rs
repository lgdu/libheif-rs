// SPDX-License-Identifier: LGPL-3.0-or-later
//! SDR display conversion of straight RGBA8. Decode just the 256 input
//! levels of each channel, then use a bounded table for the sRGB encoding.
use heif_core::{BoxView, ItemError as Error, Nclx};

#[path = "lut.rs"]
mod lut;
type Result<T> = std::result::Result<T, Error>;

type Matrix = [[f64; 3]; 3];
type Curve = [f64; 256];
const BAD: Error = Error::Invalid("HEIC ICC profile");
const UNSUPPORTED: Error = Error::Unsupported("HEIC ICC profile");
const IDENTITY: Matrix = [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]];

// Column vectors, D50 PCS (ICC), chromatically adapted to sRGB.
const FROM_D50: Matrix = [
    [3.1338561, -1.6168667, -0.4906146],
    [-0.9787684, 1.9161415, 0.0334540],
    [0.0719453, -0.2289914, 1.4052427],
];

fn srgb(x: f64) -> f64 {
    if x <= 0.04045 {
        x / 12.92
    } else {
        ((x + 0.055) / 1.055).powf(2.4)
    }
}

fn nclx(color: Nclx) -> Result<(Matrix, [Curve; 3])> {
    let matrix = match color.primaries {
        1 => IDENTITY,
        9 => [
            [1.660491, -0.587641, -0.072850],
            [-0.124550, 1.132900, -0.008349],
            [-0.018151, -0.100579, 1.118730],
        ],
        12 => [
            [1.224940, -0.224940, 0.],
            [-0.042057, 1.042057, 0.],
            [-0.019638, -0.078636, 1.098274],
        ],
        _ => return Err(Error::Unsupported("HEIC color primaries")),
    };
    let mut curve = [0.; 256];
    for (i, v) in curve.iter_mut().enumerate() {
        let x = i as f64 / 255.;
        *v = match color.transfer {
            1 | 6 | 14 | 15 => {
                let (a, t) = if color.transfer == 15 {
                    (1.0993, 0.0181)
                } else {
                    (1.099, 0.018)
                };
                if x < 4.5 * t {
                    x / 4.5
                } else {
                    ((x + a - 1.) / a).powf(1. / 0.45)
                }
            }
            4 => x.powf(2.2),
            5 => x.powf(2.8),
            8 => x,
            13 => srgb(x),
            _ => return Err(Error::Unsupported("HEIC transfer function")),
        };
    }
    Ok((matrix, [curve; 3]))
}

pub(super) fn profile<'a>(
    boxes: impl Iterator<Item = Result<BoxView<'a>>>,
) -> Result<Option<&'a [u8]>> {
    let mut profile = None;
    for b in boxes {
        let b = b?;
        if &b.kind == b"colr"
            && matches!(b.payload.get(..4), Some(b"prof" | b"rICC"))
            && profile.replace(&b.payload[4..]).is_some()
        {
            return Err(BAD);
        }
    }
    Ok(profile)
}

fn word(s: &[u8], pos: usize) -> Result<u32> {
    Ok(u32::from_be_bytes(
        s.get(pos..pos + 4).ok_or(BAD)?.try_into().unwrap(),
    ))
}
fn short(s: &[u8], pos: usize) -> Result<u16> {
    Ok(u16::from_be_bytes(
        s.get(pos..pos + 2).ok_or(BAD)?.try_into().unwrap(),
    ))
}
fn fixed(s: &[u8], pos: usize) -> Result<f64> {
    Ok(f64::from(word(s, pos)? as i32) / 65536.)
}

// ICC.1 curveType and parametricCurveType. Raw and parametric curves
// describe device code to linear intensity, before the colorant matrix.
enum Transfer<'a> {
    Identity,
    Table(&'a [u8]),
    Power(usize, [f64; 7]),
}

impl<'a> Transfer<'a> {
    // Return the exact element size. Embedded mAB curves are each padded
    // to four bytes and do not carry an enclosing tag length.
    fn parse(tag: &'a [u8]) -> Result<(Self, usize)> {
        if tag.get(4..8) != Some(&[0; 4]) {
            return Err(BAD);
        }
        match tag.get(..4) {
            Some(b"curv") => {
                let n = word(tag, 8)? as usize;
                if n > 65536 || tag.len() < 12 + 2 * n {
                    return Err(BAD);
                }
                let len = 12 + 2 * n;
                let function = match n {
                    0 => Self::Identity,
                    1 => {
                        let gamma = short(tag, 12)?;
                        if gamma == 0 {
                            return Err(BAD);
                        }
                        let mut p = [0.; 7];
                        p[0] = f64::from(gamma) / 256.;
                        Self::Power(0, p)
                    }
                    _ => Self::Table(&tag[12..len]),
                };
                Ok((function, len))
            }
            Some(b"para") => {
                let kind = short(tag, 8)? as usize;
                let count = *[1, 3, 4, 5, 7].get(kind).ok_or(UNSUPPORTED)?;
                let mut p = [0.; 7];
                for (i, v) in p[..count].iter_mut().enumerate() {
                    *v = fixed(tag, 12 + i * 4)?;
                }
                if short(tag, 10)? != 0 || p[0] <= 0. || (kind != 0 && p[1] <= 0.) {
                    return Err(BAD);
                }
                Ok((Self::Power(kind, p), 12 + count * 4))
            }
            _ => Err(UNSUPPORTED),
        }
    }

    fn value(&self, x: f64) -> f64 {
        let x = x.clamp(0., 1.);
        match *self {
            Self::Identity => x,
            Self::Table(bytes) => {
                let pos = x * (bytes.len() / 2 - 1) as f64;
                let i = (pos as usize).min(bytes.len() / 2 - 2);
                let read =
                    |j: usize| f64::from(u16::from_be_bytes([bytes[j * 2], bytes[j * 2 + 1]]));
                (read(i) + (read(i + 1) - read(i)) * (pos - i as f64)) / 65535.
            }
            Self::Power(kind, [g, a, b, c, d, e, f]) => match kind {
                0 => x.powf(g),
                1 | 2 => (a * x + b).max(0.).powf(g) + c,
                _ if x >= d => (a * x + b).max(0.).powf(g) + e,
                _ => c * x + f,
            },
        }
    }
}

fn curve(tag: &[u8]) -> Result<Curve> {
    let (transfer, _) = Transfer::parse(tag)?;
    let values: Curve = std::array::from_fn(|i| transfer.value(i as f64 / 255.));
    if !values.iter().all(|x| (-0.01..=1.01).contains(x))
        || values.windows(2).any(|w| w[1] + 1e-5 < w[0])
    {
        return Err(BAD);
    }
    Ok(values)
}

fn icc(bytes: &[u8], rgba: &mut [u8]) -> Result<()> {
    if word(bytes, 0)? as usize != bytes.len() || bytes.get(36..40) != Some(b"acsp") {
        return Err(BAD);
    }
    if !matches!(&bytes[16..24], b"RGB XYZ " | b"RGB Lab ")
        || !matches!(&bytes[12..16], b"mntr" | b"scnr" | b"spac")
        || !matches!(bytes[8], 2 | 4)
    {
        return Err(UNSUPPORTED);
    }
    let tags = [
        b"rXYZ", b"gXYZ", b"bXYZ", b"rTRC", b"gTRC", b"bTRC", b"A2B0", b"A2B1", b"D2B0", b"D2B1",
    ];
    let mut found = [None; 10];
    let n = word(bytes, 128)? as usize;
    if n > 4096 || bytes.len() < 132 + 12 * n {
        return Err(BAD);
    }
    for record in bytes[132..132 + 12 * n].chunks_exact(12) {
        if let Some(i) = tags.iter().position(|&name| name == &record[..4]) {
            let offset = word(record, 4)? as usize;
            let size = word(record, 8)? as usize;
            let data = bytes
                .get(offset..offset.checked_add(size).ok_or(BAD)?)
                .ok_or(BAD)?;
            if offset < 132 + 12 * n || offset % 4 != 0 || found[i].replace(data).is_some() {
                return Err(BAD);
            }
        }
    }
    let lab = &bytes[20..24] == b"Lab ";
    // Prefer the relative-colorimetric intent over a perceptual
    // fallback, and floating point over the integer LUT of the same intent.
    if let Some(tag) = found[9].or_else(|| found[8].filter(|_| found[7].is_none())) {
        if bytes[8] != 4 || !tag.starts_with(b"mpet") {
            return Err(BAD);
        }
        return lut::mpet::convert(tag, lab, rgba);
    }
    if let Some(tag) = found[7].or(found[6]) {
        if tag.starts_with(b"mAB ") && bytes[8] != 4 {
            return Err(BAD);
        }
        return lut::convert(tag, lab, rgba);
    }
    if lab {
        return Err(UNSUPPORTED);
    }
    let mut rgb = [[0.; 3]; 3];
    let mut curves = [[0.; 256]; 3];
    for i in 0..3 {
        let xyz = found[i].ok_or(UNSUPPORTED)?;
        if xyz.get(..4) != Some(b"XYZ ") {
            return Err(BAD);
        }
        for (row, m) in rgb.iter_mut().zip(FROM_D50) {
            row[i] = m[0] * fixed(xyz, 8)? + m[1] * fixed(xyz, 12)? + m[2] * fixed(xyz, 16)?;
            if row[i].abs() > 8. {
                return Err(BAD);
            }
        }
        curves[i] = curve(found[i + 3].ok_or(UNSUPPORTED)?)?;
    }
    matrix_convert(rgba, rgb, curves);
    Ok(())
}

pub(super) fn convert(rgba: &mut [u8], profile: Option<&[u8]>, source: Option<Nclx>) -> Result<()> {
    let (matrix, curves) = match profile {
        Some(profile) => return icc(profile, rgba),
        None => {
            let color = source.ok_or(Error::Unsupported("missing HEIC color profile"))?;
            if color.primaries == 1 && color.transfer == 13 {
                return Ok(());
            }
            nclx(color)?
        }
    };
    matrix_convert(rgba, matrix, curves);
    Ok(())
}

fn encode() -> &'static [u8; 65536] {
    static TABLE: std::sync::OnceLock<[u8; 65536]> = std::sync::OnceLock::new();
    TABLE.get_or_init(|| {
        let mut out = [0; 65536];
        let mut start = 0;
        for code in 0..255u8 {
            let end = (65535. * srgb((f64::from(code) + 0.5) / 255.)).ceil() as usize;
            out[start..end].fill(code);
            start = end;
        }
        out[start..].fill(255);
        out
    })
}

fn matrix_convert(rgba: &mut [u8], matrix: Matrix, curves: [Curve; 3]) {
    let out = encode();
    for p in rgba.chunks_exact_mut(4) {
        let [r, g, b] = std::array::from_fn(|i| curves[i][p[i] as usize]);
        for (dst, m) in p.iter_mut().zip(matrix) {
            let v = m[0] * r + m[1] * g + m[2] * b;
            *dst = out[(v.clamp(0., 1.) * 65535. + 0.5) as usize];
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_sdr_primaries_and_curves_can_be_presented_as_srgb() {
        let mut signal = Nclx {
            primaries: 1,
            transfer: 8,
            matrix: 6,
            full_range: true,
        };
        let mut rgba = [0, 128, 255, 81];
        convert(&mut rgba, None, Some(signal)).unwrap();
        assert_eq!(rgba, [0, 188, 255, 81]);
        signal.transfer = 13;
        convert(&mut rgba, None, Some(signal)).unwrap();
        assert_eq!(rgba, [0, 188, 255, 81]);
        for (primaries, transfer) in [(9, 16), (9, 18), (1, 2), (2, 13)] {
            signal.primaries = primaries;
            signal.transfer = transfer;
            assert!(matches!(
                convert(&mut rgba, None, Some(signal)),
                Err(Error::Unsupported(_))
            ));
        }
        // A present but unsupported profile must not silently fall back to NCLX.
        assert_eq!(convert(&mut rgba, Some(&[]), Some(signal)), Err(BAD));
        assert_eq!(rgba, [0, 188, 255, 81]);
    }

    #[test]
    fn icc_table_interpolates_and_gamma_tags_use_the_correct_fixed_point_format() {
        let mut tag = b"curv\0\0\0\0\0\0\0\x03\0\0\x40\0\xff\xff".to_vec();
        let values = curve(&tag).unwrap();
        assert_eq!(values[0], 0.);
        assert_eq!(values[255], 1.);
        assert!((values[127] - 0.24902).abs() < 0.00001);
        tag[11] = 1;
        tag[12] = 2;
        let gamma = curve(&tag).unwrap();
        let mut parametric = b"para\0\0\0\0\0\0\0\0\0\x02\0\0".to_vec();
        assert_eq!(curve(&parametric).unwrap(), gamma);
        assert!((gamma[127] - (127f64 / 255.).powi(2)).abs() < 1e-9);
        parametric[9] = 4;
        assert_eq!(curve(&parametric), Err(BAD));
    }

    #[test]
    fn icc_v2_v4_parametric_thresholds_preserve_linear_values() {
        for kind in 1..5 {
            let mut tag = b"para\0\0\0\0\0\0\0\0".to_vec();
            tag[9] = kind;
            for p in [1i32, 1, 0, if kind >= 3 { 1 } else { 0 }, 1, 0, 0] {
                tag.extend((p << 16).to_be_bytes());
            }
            let values = curve(&tag).unwrap();
            for (i, &v) in values.iter().enumerate() {
                assert!((v - i as f64 / 255.).abs() < 1e-10);
            }
        }
    }

    #[test]
    fn only_one_icc_property_per_image() {
        let icc = BoxView {
            kind: *b"colr",
            payload: b"rICCprofile",
            payload_offset: 0,
        };
        let nclx = BoxView {
            kind: *b"colr",
            payload: b"nclx",
            payload_offset: 0,
        };
        assert_eq!(
            profile([Ok(nclx), Ok(icc)].into_iter()).unwrap(),
            Some(&b"profile"[..])
        );
        assert_eq!(profile([Ok(icc), Ok(icc)].into_iter()), Err(BAD));
        assert_eq!(
            profile([Err(Error::Truncated)].into_iter()),
            Err(Error::Truncated)
        );
    }
}
