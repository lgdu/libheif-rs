// SPDX-License-Identifier: LGPL-3.0-or-later
use super::*;
use crate::decode::{Output, Plane};

fn rgb(chroma: i32, alpha: bool, depth: i32, sample: u16, whole: bool) -> Image {
    let packed = chroma != 3;
    let channels = if packed {
        vec![10]
    } else {
        (3..=if alpha { 6 } else { 5 }).collect()
    };
    let count = if packed { 3 + usize::from(alpha) } else { 1 };
    let unit = if depth > 8 { 2 } else { 1 };
    let planes = channels
        .into_iter()
        .map(|channel| {
            let mut pixels = vec![0; 64 * 64 * count * unit];
            for (i, word) in pixels.chunks_exact_mut(unit).enumerate() {
                if whole || (i + 1 == 64 * 64 * count && matches!(channel, 5 | 10)) {
                    let bytes = match chroma {
                        12 | 13 => sample.to_be_bytes(),
                        14 | 15 => sample.to_le_bytes(),
                        _ => sample.to_ne_bytes(),
                    };
                    word.copy_from_slice(&bytes[..unit]);
                }
            }
            Plane {
                channel,
                width: 64,
                height: 64,
                bits: (8 * unit * count) as i32,
                range: depth,
                pixels,
            }
        })
        .collect();
    Image::new(Output {
        colorspace: 1,
        chroma,
        nclx: None,
        premultiplied: false,
        planes,
    })
    .unwrap()
}

#[test]
fn sharp_yuv_formats_and_policy() {
    let mut enc = Encoder::new(1);
    let mut opt = EncodingOptions::default();
    opt.color_conversion_options.down = 3;
    opt.color_conversion_options.up = 2;
    opt.color_conversion_options.only_preferred = 1;
    for (ch, alpha, bits) in [
        (11, true, 8),
        (10, false, 8),
        (13, true, 12),
        (15, true, 12),
        (3, false, 8),
        (3, true, 8),
        (3, false, 10),
        (3, true, 10),
        (3, true, 16),
        (13, true, 16),
        (15, true, 16),
    ] {
        let mid = 1 << (bits - 1);
        let img = rgb(ch, alpha, bits, mid, true);
        enc.chroma = "422";
        assert!(prepare(&img, &enc, &opt, None).is_err());
        enc.chroma = "420";
        let result = prepare(&img, &enc, &opt, None);
        #[cfg(not(heif_sharpyuv))]
        assert!(result.is_err());
        #[cfg(heif_sharpyuv)]
        {
            let (color, mask) = result.ok().unwrap();
            color.validate().unwrap();
            assert_eq!(color.format.chroma_id(), 1);
            let output_bits = bits.min(12);
            assert_eq!(i32::from(color.format.bit_depth()), output_bits);
            assert_eq!(mask.is_some(), alpha);
            for plane in std::iter::once(color).chain(mask) {
                assert_eq!(i32::from(plane.format.bit_depth()), output_bits);
                for p in plane.bytes.chunks_exact(plane.format.bytes_per_sample()) {
                    let code = if bits == 8 {
                        u16::from(p[0])
                    } else {
                        u16::from_le_bytes([p[0], p[1]])
                    };
                    assert!(
                        code.abs_diff(1 << (output_bits - 1)) <= 2,
                        "{ch} {bits} {code}"
                    );
                }
            }
        }
    }
}

#[cfg(heif_sharpyuv)]
#[test]
fn sharp_reduces_original_alpha_without_treating_it_as_color() {
    let mut enc = Encoder::new(1);
    enc.chroma = "420";
    let mut opt = EncodingOptions::default();
    opt.color_conversion_options.down = 3;
    opt.color_conversion_options.only_preferred = 1;
    for chroma in [3, 13, 15] {
        let image = rgb(chroma, true, 16, 0xabcd, true);
        let (_, mask) = prepare(&image, &enc, &opt, None).ok().unwrap();
        let mask = mask.unwrap();
        assert_eq!(mask.format.bit_depth(), 12);
        assert!(
            mask.bytes
                .chunks_exact(2)
                .all(|p| p == 0xabcu16.to_le_bytes())
        );
    }
}

#[cfg(heif_sharpyuv)]
#[test]
fn sharp_yuv_rejects_out_of_range_samples() {
    for ch in [
        3,
        if cfg!(target_endian = "little") {
            14
        } else {
            12
        },
    ] {
        for depth in [10, 12, 16] {
            let max = ((1u32 << depth) - 1) as u16;
            for sample in [max, max.wrapping_add(1), 0x5a5a] {
                for whole in [false, true] {
                    let img = rgb(ch, false, depth, sample, whole);
                    let out = sharp::convert(&img, ENCODE_COLOR, 8);
                    if sample <= max {
                        assert_eq!(out.ok().unwrap().format.chroma_id(), 1);
                    } else {
                        assert_eq!(out.err().unwrap().code, 2);
                    }
                }
            }
        }
    }
}
