// SPDX-License-Identifier: LGPL-3.0-or-later
#![cfg(feature = "encode")]
use heif_core::{FileType, Nclx, PrimaryItem};
use heif_heic::{
    EncodeError, EncodeMode, Format, HdrImage, HdrPrimaries, HdrTransfer, WideFormat,
    decode_planar, decode_wide, encode_hdr_with_threads,
};

fn image(width: u32, height: u32) -> HdrImage {
    HdrImage {
        width,
        height,
        headroom: 4.,
        rgb16_le: (0..width * height * 3)
            .flat_map(|i| ((i * 11939 + i / 13) as u16).to_le_bytes())
            .collect(),
    }
}

fn word(data: &[u8], i: usize) -> f64 {
    f64::from(u16::from_le_bytes([data[2 * i], data[2 * i + 1]]))
}

// A float64 oracle working in normalized BT.2020 R'G'B'. Compare with
// unquantized values to handle exact half-code ties independently.
fn check_yuv(rgb: &[u8], yuv: &[u8], w: usize, h: usize) {
    let cw = w.div_ceil(2);
    let cells = cw * h.div_ceil(2);
    assert_eq!(yuv.len(), 2 * (w * h + 2 * cells));
    let pixel = |x: usize, y: usize| {
        let p = y.min(h - 1) * w + x.min(w - 1);
        let [r, g, b] = std::array::from_fn(|i| word(rgb, 3 * p + i) / 1023.);
        let l = 0.2627 * r + 0.678 * g + 0.0593 * b;
        (
            l,
            (b - l) / (2. * (1. - 0.0593)),
            (r - l) / (2. * (1. - 0.2627)),
        )
    };
    let check = |i, expected: f64| {
        let got = word(yuv, i);
        assert!(
            (got - expected).abs() <= 0.50000001,
            "sample {i}: {got} vs {expected}"
        );
    };
    for y in 0..h {
        for x in 0..w {
            check(y * w + x, 64. + 876. * pixel(x, y).0);
        }
    }
    for y in 0..h.div_ceil(2) {
        for x in 0..cw {
            let mut cb = 512.;
            let mut cr = 512.;
            for dy in 0..2 {
                for dx in 0..2 {
                    let (_, u, v) = pixel(2 * x + dx, 2 * y + dy);
                    cb += 224. * u;
                    cr += 224. * v;
                }
            }
            check(w * h + y * cw + x, cb);
            check(w * h + cells + y * cw + x, cr);
        }
    }
}

fn check_vui(hvcc: &[u8], transfer: u16) {
    // libde265's public accessor reports HLG as unspecified. Check the
    // generated SPS itself for the complete x265 video signal record.
    let vps_len = u16::from_be_bytes([hvcc[26], hvcc[27]]) as usize;
    let sps = &hvcc[28 + vps_len..];
    assert_eq!(sps[0] & 63, 33);
    let n = u16::from_be_bytes([sps[3], sps[4]]) as usize;
    let mut bits = String::new();
    let mut zeros = 0;
    for &byte in &sps[7..5 + n] {
        if zeros == 2 && byte == 3 {
            zeros = 0;
            continue;
        }
        zeros = if byte == 0 { zeros + 1 } else { 0 };
        use std::fmt::Write;
        write!(bits, "{byte:08b}").unwrap();
    }
    // signal present, video_format=5, limited range, colour present,
    // BT.2020 primaries, transfer, BT.2020 NCL, chroma_loc=1 both fields.
    let tag = format!("110101{:08b}{transfer:08b}{:08b}1010010", 9, 9);
    assert_eq!(bits.matches(&tag).count(), 1);
}

#[test]
fn hdr10_lossless_round_trip_matches_bt2020_samples_and_vui() {
    for (transfer, code) in [(HdrTransfer::Pq, 16), (HdrTransfer::Hlg, 18)] {
        let profile = Nclx {
            primaries: 9,
            transfer: code,
            matrix: 9,
            full_range: false,
        };
        for (w, h, space) in [
            (1, 1, HdrPrimaries::Bt2020),
            (5, 4, HdrPrimaries::Srgb),
            (65, 67, HdrPrimaries::DisplayP3),
            (96, 64, HdrPrimaries::Bt2020),
        ] {
            let src = image(w, h);
            let rgb = src.to_bt2020_10bit(space, transfer).unwrap();
            let file =
                encode_hdr_with_threads(&src, space, transfer, EncodeMode::Lossless, 1).unwrap();
            assert_eq!(FileType::parse(&file).unwrap().major_brand, *b"heix");
            let item = PrimaryItem::parse(&file).unwrap();
            check_vui(item.hevc_config.unwrap(), code);
            assert_eq!(item.color, Some(profile));
            assert_eq!(item.pixel_depths, Some([10, 10, 10].as_slice()));
            let decoded = decode_planar(&file).unwrap();
            assert_eq!(
                (decoded.width, decoded.height, decoded.format),
                (w, h, Format::I420p10)
            );
            assert_eq!(decoded.source_color, profile);
            check_yuv(&rgb.bytes, &decoded.bytes, w as usize, h as usize);
        }
    }
}

#[test]
fn hdr10_lossy_preserves_neutral_ramp_and_odd_geometry() {
    let mut src = image(127, 71);
    for (p, rgb) in src.rgb16_le.chunks_exact_mut(6).enumerate() {
        let value = ((p % 127) * 65535 / 126) as u16;
        for channel in rgb.chunks_exact_mut(2) {
            channel.copy_from_slice(&value.to_le_bytes());
        }
    }
    for transfer in [HdrTransfer::Pq, HdrTransfer::Hlg] {
        let target = src.to_bt2020_10bit(HdrPrimaries::Bt2020, transfer).unwrap();
        let file = encode_hdr_with_threads(
            &src,
            HdrPrimaries::Bt2020,
            transfer,
            EncodeMode::Lossy(95),
            2,
        )
        .unwrap();
        let decoded = decode_wide(&file, WideFormat::RgbLe).unwrap();
        assert_eq!(
            (decoded.width, decoded.height, decoded.bit_depth),
            (127, 71, 10)
        );
        let samples = 127 * 71 * 3;
        let mean = (0..samples)
            .map(|i| (word(&decoded.bytes, i) - word(&target.bytes, i)).abs())
            .sum::<f64>()
            / samples as f64;
        assert!(mean < 5., "mean absolute RGB10 error {mean}");
    }
}

#[test]
fn hdr10_rejects_invalid_input_and_options() {
    let encode = |src: &HdrImage, q, n| {
        encode_hdr_with_threads(
            src,
            HdrPrimaries::Srgb,
            HdrTransfer::Pq,
            EncodeMode::Lossy(q),
            n,
        )
    };
    let mut src = image(3, 5);
    for n in [0, 65] {
        assert_eq!(
            encode(&src, 90, n),
            Err(EncodeError::Invalid("thread count"))
        );
    }
    assert_eq!(encode(&src, 101, 1), Err(EncodeError::Invalid("quality")));
    src.headroom = f32::NAN;
    assert!(matches!(encode(&src, 90, 1), Err(EncodeError::Invalid(_))));
    src.headroom = 4.;
    src.rgb16_le.pop();
    assert!(matches!(encode(&src, 90, 1), Err(EncodeError::Invalid(_))));
    src.width = 0;
    assert_eq!(encode(&src, 90, 1), Err(EncodeError::Invalid("dimensions")));
    src.width = u32::MAX;
    assert_eq!(encode(&src, 90, 1), Err(EncodeError::Limit));
}
