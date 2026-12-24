// SPDX-License-Identifier: LGPL-3.0-or-later
use super::*;
use heif_heic::{
    WideFormat, decode_hdr_rgba, decode_hdr_rgba_with_threads, decode_rgba, decode_wide_rgba,
};

fn word(bytes: &[u8]) -> u16 {
    u16::from_le_bytes([bytes[0], bytes[1]])
}

fn mask() -> Vec<u8> {
    let image = PlanarImage {
        width: 224,
        height: 160,
        format: Format::I400p12,
        source_color: heif_pixels::ENCODE_COLOR,
        bytes: (0..224 * 160)
            .flat_map(|i| ((i & 4095) as u16).to_le_bytes())
            .collect(),
    };
    encode_planar(&image, EncodeMode::Lossless).unwrap()
}

#[test]
fn apple_rotates_12bit_coverage_independently_and_unassociates_before_gain() {
    let tiles = base();
    let maps = [mono(64, 64, 0), mono(64, 64, 1)];
    let mask = mask();
    let opaque = fixture(&tiles, &maps, false);
    let plain = decode_hdr(&opaque).unwrap();
    let rgb8 = decode(&opaque).unwrap();
    let (w, h, samples) = expected_samples(true, false, 1);
    let opaque_rgba = decode_hdr_rgba(&opaque).unwrap();
    for (pixel, rgb) in opaque_rgba
        .rgba16_le
        .chunks_exact(8)
        .zip(plain.rgb16_le.chunks_exact(6))
    {
        assert_eq!(&pixel[..6], rgb);
        assert_eq!(word(&pixel[6..]), u16::MAX);
    }

    for associated in [false, true] {
        let file = assemble_with_alpha(&tiles, &maps, false, None, None, Some((&mask, associated)));
        let index = ImageIndex::parse(&file).unwrap();
        assert!(index.avif_alpha_grid().is_err());
        assert_eq!(index.heic_alpha_grid().unwrap().unwrap().tiles.len(), 1);
        assert!(decode_hdr(&file).is_err());
        let hdr = decode_hdr_rgba(&file).unwrap();
        assert_eq!((hdr.width, hdr.height), (160, 224));
        assert_eq!(hdr.headroom, 4.);
        assert_eq!(
            hdr.rgba16_le,
            decode_hdr_rgba_with_threads(&file, 4).unwrap().rgba16_le
        );

        let rgba = decode_rgba(&file).unwrap();
        let (wide, prem) = decode_wide_rgba(&file, WideFormat::RgbaLe).unwrap();
        assert_eq!(rgba.premultiplied, associated);
        assert_eq!(prem, associated);
        assert_eq!(wide.bit_depth, 12);
        for (i, pixel) in hdr.rgba16_le.chunks_exact(8).enumerate() {
            let (x, y) = (i % 160, i / 160);
            // The mask is rotated CCW, the colour grid CW.
            let a = ((x * 224 + 223 - y) & 4095) as u32;
            assert_eq!(word(&pixel[6..]), ((a * 65535 + 2047) / 4095) as u16);
            assert_eq!(word(&wide.bytes[8 * i + 6..]), a as u16);
            assert_eq!(rgba.rgba[4 * i + 3], ((a * 255 + 2047) / 4095) as u8);
            if !associated {
                // Straight colour survives even at zero coverage.
                assert_eq!(&pixel[..6], &plain.rgb16_le[6 * i..6 * i + 6]);
                continue;
            }
            let gain = gain_factor(&samples, w, h, x, y);
            for c in 0..3 {
                let stored = u32::from(rgb8.rgb[3 * i + c]);
                let code = (stored * 4095 + a / 2).checked_div(a).unwrap_or(0).min(255);
                let s = f64::from(code) / 255.;
                let linear = if s <= 0.04045 {
                    s / 12.92
                } else {
                    ((s + 0.055) / 1.055).powf(2.4)
                };
                let want = (linear * gain * 65535. / 4.).round() as u16;
                let got = word(&pixel[c * 2..]);
                assert!(
                    got.abs_diff(want) <= 1,
                    "at {x},{y} channel {c}: {got} vs {want}"
                );
            }
        }
    }
}

#[test]
fn apple_rejects_misplaced_coverage_colour_masks_and_invalid_association() {
    let tiles = base();
    let maps = [mono(64, 64, 0), mono(64, 64, 1)];
    let file = assemble_with_alpha(&tiles, &maps, false, None, None, Some((&mask(), true)));
    for threads in [0, 65] {
        assert!(decode_hdr_rgba_with_threads(&file, threads).is_err());
    }
    let mut broken = file.clone();
    let prem = file.windows(4).position(|v| v == b"prem").unwrap();
    broken[prem + 9] = 4; // the gain, not the coverage
    assert!(decode_hdr_rgba(&broken).is_err());

    // Remove just the alpha rotation, leaving the gain and base aligned.
    let mut broken = file;
    let ipma = broken.windows(4).position(|v| v == b"ipma").unwrap();
    let alpha = broken[ipma..]
        .windows(4)
        .position(|v| v == [0, 8, 4, 1])
        .unwrap()
        + ipma;
    assert_eq!(broken[alpha + 6], 0x8a);
    broken[alpha + 6] = 0;
    assert_eq!(
        decode_hdr_rgba(&broken).unwrap_err(),
        DecodeError::Unsupported("alpha dimensions or sampling")
    );
    assert!(decode_rgba(&broken).is_err());
    assert!(decode_wide_rgba(&broken, WideFormat::RgbaLe).is_err());

    let color = encode(&vec![100; 224 * 160 * 3], 224, 160, 90).unwrap();
    let file = assemble_with_alpha(&tiles, &maps, false, None, None, Some((&color, false)));
    assert_eq!(
        decode_hdr_rgba(&file).unwrap_err(),
        DecodeError::Unsupported("alpha dimensions or sampling")
    );
}

#[test]
fn iso_crops_a_coded_alpha_plane_before_or_after_its_own_rotation() {
    use heif_heic::{decode_iso_hdr_rgba, decode_iso_hdr_rgba_with_threads};
    let tiles = base();
    let maps = [mono(64, 64, 0), mono(64, 64, 1)];
    let fields = iso_metadata();
    let iso = Some((fields.as_slice(), IsoLayout::Half));
    let mut file = assemble_with_alpha(
        &tiles,
        &maps,
        false,
        iso,
        None,
        Some((&mono(232, 168, 1), false)),
    );
    let opaque = decode_iso_hdr(&assemble(&tiles, &maps, false, iso)).unwrap();
    let hdr = decode_iso_hdr_rgba(&file).unwrap();
    assert_eq!((hdr.width, hdr.height), (160, 224));
    assert_eq!(
        hdr.rgba16_le,
        decode_iso_hdr_rgba_with_threads(&file, 4)
            .unwrap()
            .rgba16_le
    );
    for (i, pixel) in hdr.rgba16_le.chunks_exact(8).enumerate() {
        let (x, y) = (i % 160, i / 160);
        let a = sample(4 + 223 - y, 4 + x, 1);
        assert_eq!(word(&pixel[6..]), u16::from(a) * 257);
        assert_eq!(&pixel[..6], &opaque.rgb16_le[6 * i..6 * i + 6]);
    }
    let ipma = file.windows(4).position(|v| v == b"ipma").unwrap();
    let crop = file[ipma..]
        .windows(2)
        .position(|v| v == [0x8d, 0x8a])
        .unwrap()
        + ipma;
    file.swap(crop, crop + 1);
    // The old 224×160 aperture cannot produce a matching mask once the
    // input axes have swapped. Validate the resulting display dimensions.
    assert_eq!(
        decode_iso_hdr_rgba(&file).unwrap_err(),
        DecodeError::Unsupported("alpha dimensions or sampling")
    );
    // A centred 160×224 crop after rotation selects exactly the same samples.
    let clap = file.windows(4).position(|v| v == b"clap").unwrap() + 4;
    file[clap..clap + 4].copy_from_slice(&160u32.to_be_bytes());
    file[clap + 8..clap + 12].copy_from_slice(&224u32.to_be_bytes());
    for threads in [1, 4] {
        let after = decode_iso_hdr_rgba_with_threads(&file, threads).unwrap();
        assert_eq!((after.width, after.height), (160, 224));
        assert_eq!(after.rgba16_le, hdr.rgba16_le);
    }
}

/// Export only synthetic pictures for the external C API comparison. For a
/// fixed colour grid, exercise both association flags against the same
/// alpha ramp. This also covers clipping when RGB exceeds the alpha code.
#[test]
#[ignore = "invoked by benchmarks/alpha/apple.py with a temporary output directory"]
fn export_apple_fixtures() {
    use heif_heic::{AlphaPrecision, decode_rgba_with_precision, decode_wide_rgba_with_precision};
    use std::fs::{create_dir, write};
    use std::path::PathBuf;

    let root = PathBuf::from(std::env::var_os("HEIF_APPLE_FIXTURE_DIR").unwrap());
    let tiles = base();
    let masks = [(8, mono(224, 160, 0)), (12, mask())];
    for (layout, maps) in [
        ("grid", vec![mono(64, 64, 0), mono(64, 64, 1)]),
        ("coded", vec![mono(80, 112, 0)]),
    ] {
        for (depth, mask) in &masks {
            for prem in [false, true] {
                let folder = root.join(format!("{layout}-{depth}-{}", u8::from(prem)));
                create_dir(&folder).unwrap();
                let file =
                    assemble_with_alpha(&tiles, &maps, false, None, None, Some((mask, prem)));
                let gain = decode_gain_map(&file).unwrap();
                let hdr = decode_hdr_rgba(&file).unwrap();
                assert_eq!((hdr.width, hdr.height), (2 * gain.width, 2 * gain.height));
                assert_eq!(hdr.headroom, 4.);
                assert_eq!(
                    hdr.rgba16_le,
                    decode_hdr_rgba_with_threads(&file, 4).unwrap().rgba16_le
                );
                let rgba = decode_rgba_with_precision(&file, AlphaPrecision::Libheif).unwrap();
                let (wide, flag) = decode_wide_rgba_with_precision(
                    &file,
                    WideFormat::RgbaLe,
                    AlphaPrecision::Libheif,
                )
                .unwrap();
                assert_eq!((rgba.premultiplied, flag, wide.bit_depth), (prem, prem, 10));
                write(folder.join("input.heic"), file).unwrap();
                write(folder.join("gain.rust"), gain.samples).unwrap();
                write(folder.join("rgba8.rust"), rgba.rgba).unwrap();
                write(folder.join("rgba10.rust"), wide.bytes).unwrap();
                write(folder.join("hdr.rust"), hdr.rgba16_le).unwrap();
            }
        }
    }
}
