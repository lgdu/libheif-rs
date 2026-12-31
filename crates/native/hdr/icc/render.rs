// SPDX-License-Identifier: LGPL-3.0-or-later
//! Apply a display profile to the primary grid in display order.
use super::{IccIntent, IccLut, Profile, Result, Unsupported, tables};
use crate::{
    DecodeError::Invalid,
    HdrImage, HdrPrimaries,
    grid::{self, Target},
    hdr::{Compose, base_transfer, display::Matrix, index},
};

// Some phone files store a complete display profile followed by an
// eight-byte FPXR record. The header declares only the ICC portion. In
// this variant wtpt is the native D65 white, while the colourants are
// already in the D50 PCS. Verify the Bradford transform before supplying
// the PCS white to the regular matrix validator. Never rewrite the file,
// accept an arbitrary suffix or let ICC tags address bytes in the trailer.
fn display_profile(data: &[u8]) -> Option<std::borrow::Cow<'_, [u8]>> {
    use std::borrow::Cow;
    let size = super::word(data.get(..4)?);
    if size == data.len() {
        return Some(Cow::Borrowed(data));
    }
    let icc = data.strip_suffix(b"FPXR\0\0\0\0")?;
    if size != icc.len() || size > 65536 {
        return None;
    }
    let profile = Profile::parse(icc)?;
    profile.curves()?;
    let white = *profile.tags().get(b"wtpt")?;
    let chad = *profile.tags().get(b"chad")?;
    if white.len() != 20
        || &white[..8] != b"XYZ \0\0\0\0"
        || chad.len() != 44
        || &chad[..8] != b"sf32\0\0\0\0"
        || profile
            .tags()
            .values()
            .filter(|tag| tag.as_ptr() == white.as_ptr())
            .count()
            != 1
    {
        return None;
    }
    let near = |values: &[u8], expected: &[f64]| {
        values
            .chunks_exact(4)
            .zip(expected)
            .all(|(v, target)| (super::fixed(v) - target).abs() < 0.0001)
    };
    if !near(&white[8..], &[0.95046, 1., 1.08906])
        || !near(
            &chad[8..],
            &[
                1.04788, 0.02292, -0.05020, 0.02959, 0.99048, -0.01706, -0.00923, 0.01508, 0.75168,
            ],
        )
        || !near(&icc[68..80], &[0.9642, 1., 0.8249])
    {
        return None;
    }
    let mut normalized = icc.to_vec();
    let at = white.as_ptr() as usize - icc.as_ptr() as usize;
    normalized[at + 8..at + 20].copy_from_slice(&icc[68..80]);
    Some(Cow::Owned(normalized))
}

enum Input {
    Lut(IccLut),
    Gray(Vec<[f64; 3]>),
    Matrix([Vec<f64>; 3], Option<Matrix>, f64),
}

struct Renderer {
    input: Input,
    size: (usize, usize),
    depth: u8,
}

/// Decode the primary 8- or 10-bit grid or coded AVIF into linear BT.2020 RGB16.
/// Accept a monochrome kTRC profile on a one-plane image, or an RGB
/// display matrix/TRC profile or perceptual [IccLut]. The NCLX
/// range and YCbCr matrix are still used for codec sample conversion.
/// Clips to [0, 1] at output. Does not apply auxiliary gain or tone maps.
pub fn decode_icc_bt2020_with_threads(data: &[u8], threads: u32) -> Result<HdrImage> {
    decode_icc_bt2020_with_intent(data, threads, IccIntent::Perceptual)
}

/// Like [decode_icc_bt2020_with_threads], explicitly select the input
/// rendering intent. A missing table does not fall back to A2B0.
pub fn decode_icc_bt2020_with_intent(
    data: &[u8],
    threads: u32,
    intent: IccIntent,
) -> Result<HdrImage> {
    let image = index(data, threads)?;
    let mut grid = crate::iso_base(&image)?;
    let format = crate::grid_format(&grid)?;
    let depth = format.bit_depth();
    if !matches!(depth, 8 | 10) {
        return Err(Unsupported("ICC grid depth"));
    }
    let data = grid
        .icc_profile
        .ok_or(Unsupported("missing primary ICC profile"))?;
    let normalized = display_profile(data).ok_or(Invalid("ICC RGB profile"))?;
    let data = normalized.as_ref();
    grid.icc_profile = Some(data);
    let input = if data.get(16..20) == Some(b"GRAY") {
        if format.plane_count() != 1
            || grid
                .color
                .is_some_and(|c| c.primaries != 2 || c.transfer != 2)
        {
            return Err(Unsupported(
                "ICC gray needs a monochrome source without an explicit transfer",
            ));
        }
        let p = super::IccGray::from_profile(data, intent)?;
        let max = (1u32 << depth) - 1;
        Input::Gray(
            (0..=max)
                .map(|x| p.linear_bt2020(((x * 65535 + max / 2) / max) as u16))
                .collect(),
        )
    } else {
        let profile = Profile::parse(data).ok_or(Invalid("ICC RGB profile"))?;
        if super::has_input(&profile) {
            // A LUT describes the complete transform. Do not infer a set of
            // RGB primaries from its matrix fallback.
            if grid
                .color
                .is_some_and(|c| c.transfer != 2 || c.primaries != 2)
            {
                return Err(Unsupported("explicit NCLX with ICC LUT"));
            }
            Input::Lut(IccLut::from_profile_with_intent(data, intent)?)
        } else {
            if &data[12..16] != b"mntr" || &data[20..24] != b"XYZ " {
                return Err(Unsupported("ICC display matrix"));
            }
            let unspecified = grid.color.is_none_or(|c| c.primaries == 2);
            let named = crate::RgbPrimaries::from_grid(&grid);
            let matrix =
                if intent == IccIntent::AbsoluteColorimetric || (unspecified && named.is_err()) {
                    if !unspecified {
                        named?;
                    }
                    let m = super::device::to_bt2020(data, &profile, intent)?;
                    Some(Matrix(m.map(|row| row.map(|x| x as f32)), m))
                } else {
                    Matrix::between(named?, HdrPrimaries::Bt2020)
                };
            if grid
                .color
                .is_some_and(|c| c.transfer != 2 && c.transfer != base_transfer(&grid))
            {
                return Err(Invalid("conflicting ICC and NCLX transfer"));
            }
            let shapers = tables(data, depth)?;
            let black =
                super::device::black_point(&profile, shapers.each_ref().map(|c| c[0]), intent)?;
            Input::Matrix(shapers, matrix, black)
        }
    };
    let size = crate::hdr::display_size(&grid)?;
    let renderer = Renderer { input, size, depth };
    let out = grid::render(grid, threads, None, Target::Hdr(&renderer))?;
    Ok(HdrImage {
        width: out.width,
        height: out.height,
        headroom: 1.,
        rgb16_le: out.bytes,
    })
}

impl Compose for Renderer {
    fn base_depth(&self) -> u8 {
        self.depth
    }
    fn size(&self) -> (usize, usize) {
        self.size
    }
    fn row(&self, _: usize, _: usize, src: &[u8], dst: &mut [u8], flip: bool) {
        let step = if self.depth == 10 { 6 } else { 3 };
        let max = (1u32 << self.depth) - 1;
        for (i, pix) in dst.chunks_exact_mut(6).enumerate() {
            let offset = if flip {
                src.len() - step * (i + 1)
            } else {
                i * step
            };
            let rgb = [0, 1, 2].map(|c| {
                if step == 6 {
                    let pos = offset + 2 * c;
                    u16::from_le_bytes([src[pos], src[pos + 1]])
                } else {
                    u16::from(src[offset + c])
                }
            });
            let linear = match &self.input {
                Input::Gray(table) => table[rgb[0] as usize],
                Input::Lut(lut) => {
                    lut.linear_bt2020(rgb.map(|v| ((u32::from(v) * 65535 + max / 2) / max) as u16))
                }
                Input::Matrix(trc, matrix, black) => {
                    let values = [0, 1, 2].map(|c| trc[c][rgb[c] as usize]);
                    let rgb = match matrix {
                        None => values,
                        Some(m) => {
                            m.1.map(|[r, g, b]| r * values[0] + g * values[1] + b * values[2])
                        }
                    };
                    super::device::compensate(rgb, *black)
                }
            };
            for (word, x) in pix.chunks_exact_mut(2).zip(linear) {
                word.copy_from_slice(&((x * 65535. + 0.5) as u16).to_le_bytes());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::display_profile;

    #[test]
    fn legacy_display_white_requires_an_exact_record_and_adaptation() {
        let mut icc = vec![0u8; 132 + 12 * 5];
        icc[12..24].copy_from_slice(b"mntrRGB XYZ ");
        icc[36..40].copy_from_slice(b"acsp");
        icc[131] = 5;
        let fixed = |x: f64| ((x * 65536.).round() as i32).to_be_bytes();
        for (dst, v) in icc[68..80].chunks_exact_mut(4).zip([0.9642, 1., 0.8249]) {
            dst.copy_from_slice(&fixed(v));
        }
        let white = icc.len();
        icc.extend(b"XYZ \0\0\0\0");
        icc.extend([0.95046, 1., 1.08906].into_iter().flat_map(fixed));
        let chad = icc.len();
        icc.extend(b"sf32\0\0\0\0");
        icc.extend(
            [
                1.04788, 0.02292, -0.05020, 0.02959, 0.99048, -0.01706, -0.00923, 0.01508, 0.75168,
            ]
            .into_iter()
            .flat_map(fixed),
        );
        let curve = icc.len();
        icc.extend(b"curv\0\0\0\0\0\0\0\0");
        for (i, (name, pos, size)) in [
            (b"wtpt", white, 20u8),
            (b"chad", chad, 44),
            (b"rTRC", curve, 12),
            (b"gTRC", curve, 12),
            (b"bTRC", curve, 12),
        ]
        .into_iter()
        .enumerate()
        {
            let at = 132 + i * 12;
            icc[at..at + 4].copy_from_slice(name);
            icc[at + 4..at + 8].copy_from_slice(&(pos as u32).to_be_bytes());
            icc[at + 11] = size;
        }
        let len = icc.len();
        icc[..4].copy_from_slice(&(len as u32).to_be_bytes());
        assert!(matches!(
            display_profile(&icc),
            Some(std::borrow::Cow::Borrowed(_))
        ));
        icc.extend(b"FPXR\0\0\0\0");
        let normalized = display_profile(&icc).unwrap();
        assert_eq!(normalized.len(), len);
        assert_eq!(normalized[white + 8..white + 20], icc[68..80]);
        assert_ne!(icc[white + 8..white + 20], icc[68..80]);
        for at in [3, 69, chad + 9, white + 9, len, len + 7] {
            let mut damaged = icc.clone();
            damaged[at] ^= 1;
            assert!(display_profile(&damaged).is_none(), "offset {at}");
        }
        // No tag may point into the appended data, or share the white point.
        for (pos, size) in [(len, 8), (white, 20)] {
            let mut damaged = icc.clone();
            damaged[160..164].copy_from_slice(&(pos as u32).to_be_bytes());
            damaged[167] = size;
            assert!(display_profile(&damaged).is_none());
        }
    }
}
