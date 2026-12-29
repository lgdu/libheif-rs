// SPDX-License-Identifier: LGPL-3.0-or-later
//! A single colour image, an independently tiled alpha plane and a smaller
//! RGB gain map with different horizontal and vertical scale factors.
#![cfg(feature = "encode")]

use heif_avif::{
    DecodeError, EncodeMode::Lossless, Format, HdrTransfer, PlanarImage, decode_iso_hdr,
    decode_iso_hdr_rgba, decode_iso_hdr_rgba_with_threads, encode_lossless, encode_planar,
};
use heif_core::{IsoGainMapMetadata, Nclx, PrimaryItem};

#[path = "common/alpha.rs"]
mod alpha;
#[path = "alpha_gain/pq_tiles.rs"]
mod pq_tiles;
use alpha::{Item, assemble, atom, document, fixtures, fixtures_with_transfer, mask};

#[test]
fn premultiplied_grid_preserves_all_twelve_alpha_bits_in_wide_rgba() {
    use heif_avif::{
        AlphaPrecision::{Libheif, Preserve},
        WideFormat::{RgbaBe, RgbaLe},
        decode_item_rgba, decode_item_wide_rgba, decode_rgba_with_threads_and_precision,
        decode_wide_rgba_with_threads_and_precision,
    };

    // The two mask tiles form a horizontal ramp spanning all 4096 codes twice.
    // The base is constant 8-bit grey. Changing precision must not unpremultiply it.
    let [_, _, prem] = fixtures(false, 12);
    let image = decode_item_rgba(&prem, 1).unwrap();
    let rounded = decode_rgba_with_threads_and_precision(&prem, 4, Preserve).unwrap();
    let truncated = decode_rgba_with_threads_and_precision(&prem, 4, Libheif).unwrap();
    assert!(image.premultiplied && rounded.premultiplied && truncated.premultiplied);
    assert_eq!(image.rgba.len(), 128 * 64 * 4);
    assert_eq!(image.rgba, rounded.rgba);
    for (i, pixel) in image.rgba.chunks_exact(4).enumerate() {
        let a = i % 4096;
        assert_eq!(pixel[..3], [144; 3]);
        assert_eq!(pixel[3], ((a * 255 + 2047) / 4095) as u8);
        assert_eq!(
            truncated.rgba[i * 4..i * 4 + 4],
            [144, 144, 144, (a >> 4) as u8]
        );
    }

    for layout in [RgbaLe, RgbaBe] {
        let (wide, flag) = decode_item_wide_rgba(&prem, 1, layout).unwrap();
        let (parallel, parallel_flag) =
            decode_wide_rgba_with_threads_and_precision(&prem, layout, 4, Preserve).unwrap();
        let (compat, compat_flag) =
            decode_wide_rgba_with_threads_and_precision(&prem, layout, 4, Libheif).unwrap();
        assert!(flag && parallel_flag && compat_flag);
        assert_eq!(
            (wide.bit_depth, parallel.bit_depth, compat.bit_depth),
            (12, 12, 10)
        );
        assert_eq!(wide.bytes.len(), 128 * 64 * 8);
        assert_eq!(wide.bytes, parallel.bytes);
        let pack = if layout == RgbaLe {
            u16::to_le_bytes
        } else {
            u16::to_be_bytes
        };
        let grey10 = 144 * 4 + 144 / 64;
        let grey12 = (grey10 * 4095 + 511) / 1023;
        for (i, pixel) in wide.bytes.chunks_exact(8).enumerate() {
            let legacy = &compat.bytes[i * 8..i * 8 + 8];
            for offset in [0, 2, 4] {
                assert_eq!(pixel[offset..offset + 2], pack(grey12 as u16));
                assert_eq!(legacy[offset..offset + 2], pack(grey10 as u16));
            }
            let a = (i % 4096) as u16;
            assert_eq!(pixel[6..], pack(a));
            let a8 = a >> 4;
            assert_eq!(legacy[6..], pack(a8 * 4 + a8 / 64));
        }
    }
}

#[test]
fn straight_alpha_is_independent_of_gain_and_thread_budget() {
    for pq in [false, true] {
        let [plain, straight, _] = fixtures(pq, if pq { 10 } else { 8 });
        let rgb = decode_iso_hdr(&plain).unwrap();
        let opaque = decode_iso_hdr_rgba(&plain).unwrap();
        let serial = decode_iso_hdr_rgba(&straight).unwrap();
        let parallel = decode_iso_hdr_rgba_with_threads(&straight, 4).unwrap();
        for image in [&serial, &parallel, &opaque] {
            assert_eq!((image.width, image.height), (128, 64));
            assert_eq!(image.headroom, if pq { 1. } else { 4. });
            assert_eq!(image.rgba16_le.len(), 128 * 64 * 8);
        }
        assert_eq!(serial.rgba16_le, parallel.rgba16_le);
        // The first pixel is fully transparent yet has nonzero colour.
        assert_ne!(rgb.rgb16_le[..6], [0; 6]);
        let max = if pq { 1023 } else { 255 };
        for (i, p) in serial.rgba16_le.chunks_exact(8).enumerate() {
            let expected = &rgb.rgb16_le[6 * i..6 * i + 6];
            assert_eq!(&p[..6], expected);
            if !pq {
                // Bilinear interpolation of the two linear ramps equals the
                // ramp evaluated at the projected and clamped pixel centre.
                let x = ((i % 128) as f64 + 0.5) * 54. / 128. - 0.5;
                let y = ((i / 128) as f64 + 0.5) * 28. / 64. - 0.5;
                let light = ((144f64 / 255. + 0.055) / 1.055).powf(2.4);
                let gains = [4. * x.clamp(0., 53.), 8. * y.clamp(0., 27.), 128.];
                for (v, gain) in p.chunks_exact(2).zip(gains) {
                    let code = (light * (gain / 255.).exp2() * 65535. / 4.).round() as u16;
                    assert_eq!(u16::from_le_bytes([v[0], v[1]]), code);
                }
            }
            let alpha = ((i % (max + 1)) * 65535 + max / 2) / max;
            assert_eq!(u16::from_le_bytes([p[6], p[7]]) as usize, alpha);
            let solid = &opaque.rgba16_le[8 * i..8 * i + 8];
            assert_eq!(&solid[..6], expected);
            assert_eq!(&solid[6..], &[255; 2]);
        }
    }
}

// Each base is constant grey, so the HLG display OOTF reduces to a
// single power of the recovered scene value.
fn light(code: f64, transfer: Option<HdrTransfer>) -> f64 {
    match transfer {
        None => ((code + 0.055) / 1.055).powf(2.4),
        Some(HdrTransfer::Pq) => {
            let p = code.powf(1. / 78.84375);
            let v = (p - 0.8359375).max(0.) / (18.8515625 - 18.6875 * p);
            v.powf(16384. / 2610.) * 10000. / 203.
        }
        Some(HdrTransfer::Hlg) => {
            let scene = if code <= 0.5 {
                code.powi(2) / 3.
            } else {
                (((code - 0.55991073) / 0.17883277).exp() + 0.28466892) / 12.
            };
            scene.powf(1.2) * 1000. / 203.
        }
    }
}

#[test]
fn associated_rgb_is_undone_before_transfer_and_fractional_gain() {
    use heif_avif::{
        AlphaPrecision::Libheif, WideFormat::RgbaLe, decode_rgba_with_precision, decode_wide_rgba,
        decode_wide_rgba_with_precision,
    };
    for transfer in [None, Some(HdrTransfer::Pq), Some(HdrTransfer::Hlg)] {
        for depth in [8, 10, 12] {
            let [_, straight, prem] = fixtures_with_transfer(transfer, depth);
            // Keep the colour code at 10 bits for the independent HDR formula.
            let (wide, associated) =
                decode_wide_rgba_with_precision(&prem, RgbaLe, Libheif).unwrap();
            let (native, native_associated) = decode_wide_rgba(&prem, RgbaLe).unwrap();
            assert!(associated && native_associated);
            assert_eq!(native.bit_depth, depth.max(10));
            assert!(decode_iso_hdr(&prem).is_err());
            let rgb8 = transfer
                .is_none()
                .then(|| decode_rgba_with_precision(&prem, Libheif).unwrap());
            let direct = decode_iso_hdr_rgba(&straight).unwrap();
            let serial = decode_iso_hdr_rgba(&prem).unwrap();
            let parallel = decode_iso_hdr_rgba_with_threads(&prem, 4).unwrap();
            assert_eq!(serial.rgba16_le, parallel.rgba16_le);
            let cm = if transfer.is_none() { 255. } else { 1023. };
            let am = (1usize << depth) - 1;
            let wm = (1usize << native.bit_depth) - 1;
            let sign = if transfer.is_none() { 1. } else { -1. };
            assert_ne!(&direct.rgba16_le[..6], &[0; 6]);
            for (i, rgba) in serial.rgba16_le.chunks_exact(8).enumerate() {
                let a = i & am;
                let a16 = ((a * 65535 + am / 2) / am) as u16;
                assert_eq!(rgba[6..], a16.to_le_bytes());
                assert_eq!(direct.rgba16_le[8 * i + 6..8 * i + 8], a16.to_le_bytes());
                let coverage = ((a * wm + am / 2) / am) as u16;
                assert_eq!(native.bytes[8 * i + 6..8 * i + 8], coverage.to_le_bytes());
                // Compatibility mode matches the mask to the base depth first.
                let w = &wide.bytes[i * 8..i * 8 + 8];
                let a8 = a >> (depth - 8);
                let a10 = if transfer.is_none() || depth == 8 {
                    (a8 << 2) | (a8 >> 6)
                } else {
                    a >> (depth - 10)
                };
                assert_eq!(w[6..], (a10 as u16).to_le_bytes());
                let coded = if let Some(image) = &rgb8 {
                    assert!(image.premultiplied);
                    assert_eq!(image.rgba[i * 4 + 3], a8 as u8);
                    f64::from(image.rgba[i * 4])
                } else {
                    assert_eq!(w[..2], w[2..4]);
                    assert_eq!(w[..2], w[4..6]);
                    f64::from(u16::from_le_bytes([w[0], w[1]]))
                };
                if a == 0 {
                    assert_eq!(rgba, &[0; 8]);
                    continue;
                }
                let straight_code = (coded * am as f64 / a as f64).round().min(cm);
                let linear = light(straight_code / cm, transfer);
                let x = ((i % 128) as f64 + 0.5) * 54. / 128. - 0.5;
                let y = ((i / 128) as f64 + 0.5) * 28. / 64. - 0.5;
                let gains = [4. * x.clamp(0., 53.), 8. * y.clamp(0., 27.), 128.];
                for (v, gain) in rgba.chunks_exact(2).zip(gains) {
                    let hdr = linear * (sign * gain / 255.).exp2() / f64::from(serial.headroom);
                    let code = (hdr * 65535.).round() as u16;
                    assert_eq!(
                        u16::from_le_bytes([v[0], v[1]]),
                        code,
                        "{transfer:?} {depth} at {i}"
                    );
                }
            }
        }
    }
}

#[test]
fn tile_masks_can_be_shared_but_must_cover_every_tile_once() {
    let rgb = encode_lossless(&[42; 64 * 64 * 3], 64, 64).unwrap();
    let mask = mask(false, 8);
    let a = PrimaryItem::parse(&mask).unwrap();
    let c = PrimaryItem::parse(&rgb).unwrap();
    let ipco = atom(
        b"ipco",
        &[
            &atom(
                b"ispe",
                &[&[0; 4], &128u32.to_be_bytes(), &64u32.to_be_bytes()],
            ),
            &atom(
                b"ispe",
                &[&[0; 4], &64u32.to_be_bytes(), &64u32.to_be_bytes()],
            ),
            &atom(b"av1C", &[c.av1_config.unwrap()]),
            &atom(b"av1C", &[a.av1_config.unwrap()]),
            &atom(
                b"auxC",
                &[b"\0\0\0\0urn:mpeg:mpegB:cicp:systems:auxiliary:alpha\0"],
            ),
            &atom(b"colr", &[b"nclx\0\x01\0\x0d\0\0\x80"]),
        ],
    );
    let items: [Item; 4] = [
        (b"grid", &[0, 0, 0, 1, 0, 128, 0, 64], &[1, 6]),
        (b"av01", &c.data, &[2, 3, 6]),
        (b"av01", &c.data, &[2, 3, 6]),
        (b"av01", &a.data, &[2, 4, 5]),
    ];
    let grid = atom(b"dimg", &[&[0, 1, 0, 2, 0, 2, 0, 3]]);
    let first = atom(b"auxl", &[&[0, 4, 0, 1, 0, 2]]);
    let both = atom(b"auxl", &[&[0, 4, 0, 2, 0, 2, 0, 3]]);
    let make = |aux: &[u8]| assemble(&items, &ipco, &[&grid[..], aux].concat());
    let data = make(&both);
    let image = heif_avif::decode_rgba_with_threads(&data, 4).unwrap();
    for (i, p) in image.rgba.chunks_exact(4).enumerate() {
        assert_eq!(p, &[42, 42, 42, (i / 128 * 128 + i % 64) as u8]);
    }
    assert!(heif_avif::decode(&data).is_err());
    for refs in [&first[..], &[&both[..], &first].concat()] {
        assert!(heif_avif::decode_rgba(&make(refs)).is_err());
    }

    // A single canvas has only one association flag. Every colour tile
    // must signal the same mode, with its own reverse link to its mask.
    let left = atom(b"prem", &[&[0, 2, 0, 1, 0, 4]]);
    let right = atom(b"prem", &[&[0, 3, 0, 1, 0, 4]]);
    let wrong = atom(b"prem", &[&[0, 3, 0, 1, 0, 2]]);
    let prem = make(&[&left[..], &both, &right].concat());
    let associated = heif_avif::decode_rgba(&prem).unwrap();
    assert!(!image.premultiplied);
    assert!(associated.premultiplied);
    assert_eq!(associated.rgba, image.rgba);
    let wide = |data| heif_avif::decode_wide_rgba(data, heif_avif::WideFormat::RgbaLe).unwrap();
    let (output, flag) = wide(&prem);
    assert!(flag);
    assert_eq!(output.bytes, wide(&data).0.bytes);
    for refs in [
        [&both[..], &left].concat(),
        [&both[..], &right].concat(),
        [&left[..], &both, &wrong].concat(),
        [&both[..], &left, &right, &left].concat(),
        [&left[..], &right].concat(),
    ] {
        assert!(heif_avif::decode_rgba(&make(&refs)).is_err());
    }

    // Legacy alpha without ispe is accepted only for an unambiguous
    // single coded parent. A second Exif target still preserves the mask
    // when its own dimensions are explicit.
    let mut single: [Item; 3] = [
        items[1],
        (b"av01", &a.data, &[4, 5]),
        (b"Exif", &[0; 10], &[]),
    ];
    let aux = atom(b"auxl", &[&[0, 2, 0, 1, 0, 1]]);
    let shared = atom(b"auxl", &[&[0, 2, 0, 2, 0, 1, 0, 3]]);
    let expected = heif_avif::decode_rgba(&assemble(&single, &ipco, &aux)).unwrap();
    assert!(heif_avif::decode_rgba(&assemble(&single, &ipco, &shared)).is_err());
    single[1].2 = &[3, 5];
    assert!(heif_avif::decode_rgba(&assemble(&single, &ipco, &aux)).is_err());
    single[1].2 = &[2, 4, 5];
    let explicit = heif_avif::decode_rgba(&assemble(&single, &ipco, &shared)).unwrap();
    assert_eq!(expected.rgba, explicit.rgba);
    assert_eq!(expected.rgba[7], 1);
}

#[test]
fn libavif_profile_preserves_straight_coverage_and_clips_at_sdr_white() {
    use heif_avif::decode_iso_hdr_rgba_libavif as render;
    let source_color = Nclx {
        primaries: 1,
        transfer: 13,
        matrix: 6,
        full_range: true,
    };
    let mut bytes: Vec<_> = (0..128 * 64)
        .flat_map(|i| if i % 2 == 0 { 0u16 } else { 1023u16 }.to_le_bytes())
        .collect();
    bytes.extend(512u16.to_le_bytes().repeat(128 * 64 * 2));
    let base = encode_planar(
        &PlanarImage {
            width: 128,
            height: 64,
            format: Format::I444p10,
            source_color,
            bytes,
        },
        Lossless,
    )
    .unwrap();
    let gain = encode_planar(
        &PlanarImage {
            width: 64,
            height: 64,
            format: Format::I420,
            source_color,
            bytes: vec![128; 64 * 64 * 3 / 2],
        },
        Lossless,
    )
    .unwrap();
    let files = [base, gain, mask(false, 10), mask(true, 10)];
    let [base, gain, left, right] = files.each_ref().map(|v| PrimaryItem::parse(v).unwrap());
    let tmap = IsoGainMapMetadata {
        channels: 3,
        use_base_colour_space: true,
        base_hdr_headroom: 1.,
        alternate_hdr_headroom: 0.,
        gain_map_min: [0.; 3],
        gain_map_max: [0.; 3],
        gamma: [1.; 3],
        base_offset: [0.125; 3],
        alternate_offset: [0.; 3],
    }
    .to_tmap()
    .unwrap();
    let ispe = |w| atom(b"ispe", &[&[0; 4], &[0, 0, 0, w, 0, 0, 0, 64]]);
    let config = |i: &PrimaryItem<'_>| atom(b"av1C", &[i.av1_config.unwrap()]);
    let ipco = atom(
        b"ipco",
        &[
            &ispe(128),
            &ispe(64),
            &config(&base),
            &config(&gain),
            &config(&left),
            &atom(b"colr", &[b"nclx\0\x02\0\x10\0\x02\x80"]),
            &atom(b"colr", &[b"nclx\0\x02\0\x02\0\x02\x80"]),
            &atom(b"pixi", &[&[0; 4], &[3, 10, 10, 10]]),
            &atom(b"pixi", &[&[0; 4], &[3, 8, 8, 8]]),
            &atom(b"pixi", &[&[0; 4], &[1, 10]]),
            &atom(
                b"auxC",
                &[b"\0\0\0\0urn:mpeg:mpegB:cicp:systems:auxiliary:alpha\0"],
            ),
            &atom(b"colr", &[b"profabc"]),
        ],
    );
    let mut items: [Item; 6] = [
        (b"av01", &base.data, &[1, 0x83, 6, 8]),
        (b"av01", &gain.data, &[2, 0x84, 7, 9]),
        (b"tmap", &tmap, &[1, 7, 9]),
        (b"grid", &[0, 0, 0, 1, 0, 128, 0, 64], &[1, 10, 0x8b]),
        (b"av01", &left.data, &[2, 0x85, 10]),
        (b"av01", &right.data, &[2, 0x85, 10]),
    ];
    let data = document(&items, &ipco, false);
    let image = render(&data, 1, 0.99999999).unwrap();
    assert_eq!((image.width, image.height, image.headroom), (128, 64, 1.));
    assert_eq!(image.rgba16_le, render(&data, 4, 1.).unwrap().rgba16_le);
    let alt = render(&data, 2, 0.).unwrap();
    for (i, (rgba, alternate)) in image
        .rgba16_le
        .chunks_exact(8)
        .zip(alt.rgba16_le.chunks_exact(8))
        .enumerate()
    {
        assert_eq!(&rgba[..6], &[if i % 2 == 0 { 0 } else { 255 }; 6]);
        if i % 2 == 0 {
            assert_eq!(&alternate[..6], &8192u16.to_le_bytes().repeat(3));
        }
        let a = if i % 1024 == 820 {
            52531 // Native libavif uses a floating-point intermediate.
        } else {
            (((i % 1024) * 65535 + 511) / 1023) as u16
        };
        assert_eq!(&rgba[6..], &a.to_le_bytes());
        assert_eq!(&rgba[6..], &alternate[6..]);
    }
    assert!(render(&data, 0, 1.).is_err());
    let prem = document(&items, &ipco, true);
    let prem_alt = render(&prem, 1, 0.).unwrap();
    assert_eq!(prem_alt.rgba16_le, render(&prem, 4, 0.).unwrap().rgba16_le);
    // libavif applies the offset even after clearing the colour at zero
    // coverage. Only the default renderer guarantees black in this case.
    assert_eq!(&prem_alt.rgba16_le[..6], &8192u16.to_le_bytes().repeat(3));
    assert_eq!(prem_alt.rgba16_le, alt.rgba16_le);
    items[2].2 = &[1, 7, 9, 12];
    assert!(matches!(
        render(&document(&items, &ipco, false), 1, 1.),
        Err(DecodeError::Unsupported("libavif PQ gain map layout"))
    ));
}

#[test]
fn mirrored_grid_unassociates_in_display_coordinates_even_across_blocks() {
    use heif_avif::{WideFormat::RgbaLe, decode_wide_rgba_with_threads};
    // The 320-pixel tile crosses a working block boundary. Only the base
    // is mirrored. Its alpha and scalar gain are each one coded image.
    let color = |x: usize| [32 + (x % 64) as u8, 77, 102];
    let tile =
        encode_lossless(&(0..320 * 64).flat_map(color).collect::<Vec<_>>(), 320, 64).unwrap();
    let plane = |width, height, format, bytes| {
        encode_planar(
            &PlanarImage {
                width,
                height,
                format,
                bytes,
                source_color: Nclx {
                    primaries: 1,
                    transfer: 13,
                    matrix: 6,
                    full_range: true,
                },
            },
            Lossless,
        )
        .unwrap()
    };
    let gain = plane(320, 32, Format::I400, vec![0; 320 * 32]);
    let alpha = plane(
        640,
        64,
        Format::I400p12,
        (0..640 * 64)
            .flat_map(|i| ((i % 4096) as u16).to_le_bytes())
            .collect(),
    );
    let files = [tile, gain, alpha];
    let [tile, gain, alpha] = files.each_ref().map(|v| PrimaryItem::parse(v).unwrap());
    let tmap = IsoGainMapMetadata {
        channels: 1,
        use_base_colour_space: true,
        base_hdr_headroom: 0.,
        alternate_hdr_headroom: 1.,
        gain_map_min: [0.; 3],
        gain_map_max: [1.; 3],
        gamma: [1.; 3],
        base_offset: [0.125; 3],
        alternate_offset: [0.; 3],
    }
    .to_tmap()
    .unwrap();
    let ispe = |w: u32, h: u32| atom(b"ispe", &[&[0; 4], &w.to_be_bytes(), &h.to_be_bytes()]);
    let config = |i: &PrimaryItem<'_>| atom(b"av1C", &[i.av1_config.unwrap()]);
    let ipco = atom(
        b"ipco",
        &[
            &ispe(640, 64),
            &ispe(320, 64),
            &ispe(320, 32),
            &config(&tile),
            &config(&gain),
            &config(&alpha),
            &atom(b"colr", &[b"nclx\0\x01\0\x0d\0\0\x80"]),
            &atom(
                b"auxC",
                &[b"\0\0\0\0urn:mpeg:mpegB:cicp:systems:auxiliary:alpha\0"],
            ),
            &atom(b"imir", &[&[1]]),
        ],
    );
    let items: [Item; 5] = [
        (b"grid", &[0, 0, 0, 1, 2, 128, 0, 64], &[1, 7, 0x89]),
        (b"av01", &gain.data, &[3, 0x85]),
        (b"tmap", &tmap, &[1, 7]),
        (b"av01", &alpha.data, &[1, 0x86, 0x88]),
        (b"av01", &tile.data, &[2, 0x84, 7]),
    ];
    let refs = [
        atom(b"dimg", &[&[0, 1, 0, 2, 0, 5, 0, 5]]),
        atom(b"dimg", &[&[0, 3, 0, 2, 0, 1, 0, 2]]),
        atom(b"auxl", &[&[0, 4, 0, 1, 0, 1]]),
        atom(b"prem", &[&[0, 1, 0, 1, 0, 4]]),
    ]
    .concat();
    let data = assemble(&items, &ipco, &refs);
    let (wide, prem) = decode_wide_rgba_with_threads(&data, RgbaLe, 1).unwrap();
    assert!(prem);
    assert_eq!(wide.bit_depth, 12);
    let image = decode_iso_hdr_rgba_with_threads(&data, 4).unwrap();
    assert_eq!(
        image.rgba16_le,
        decode_iso_hdr_rgba(&data).unwrap().rgba16_le
    );
    for (i, pixel) in image.rgba16_le.chunks_exact(8).enumerate() {
        let a = i % 4096;
        let expected = color(319 - i % 320);
        let packed = &wide.bytes[i * 8..i * 8 + 8];
        assert_eq!(packed[6..], (a as u16).to_le_bytes());
        for (c, word) in expected.into_iter().zip(packed.chunks_exact(2)) {
            let rgb10 = usize::from(c) * 4 + usize::from(c) / 64;
            let rgb12 = (rgb10 * 4095 + 511) / 1023;
            assert_eq!(word, (rgb12 as u16).to_le_bytes());
        }
        if a == 0 {
            assert_eq!(pixel, &[0; 8]);
            continue;
        }
        for (c, word) in expected.into_iter().zip(pixel.chunks_exact(2)) {
            let code = (f64::from(c) * 4095. / a as f64).round().min(255.);
            let linear = light(code / 255., None);
            let expected = ((linear + 0.125) * 65535. / 2.).round() as u16;
            assert!(u16::from_le_bytes([word[0], word[1]]).abs_diff(expected) <= 1);
        }
    }

    // Equivalent per-tile prem references. The masks now follow the
    // colour grid's mirror, unlike the separate canvas above.
    let masks = [0usize, 320].map(|start| {
        plane(
            320,
            64,
            Format::I400p12,
            (0..320 * 64)
                .flat_map(|i| {
                    let x = start + i % 320;
                    let y = i / 320;
                    (((640 * y + 639 - x) % 4096) as u16).to_le_bytes()
                })
                .collect(),
        )
    });
    let [left, right] = masks.each_ref().map(|v| PrimaryItem::parse(v).unwrap());
    assert_eq!(alpha.av1_config, left.av1_config);
    assert_eq!(alpha.av1_config, right.av1_config);
    let paired: [Item; 7] = [
        items[0],
        items[1],
        items[2],
        (b"av01", &left.data, &[2, 0x86, 0x88]),
        items[4],
        (b"av01", &right.data, &[2, 0x86, 0x88]),
        items[4],
    ];
    let refs = [
        atom(b"dimg", &[&[0, 1, 0, 2, 0, 5, 0, 7]]),
        atom(b"dimg", &[&[0, 3, 0, 2, 0, 1, 0, 2]]),
        atom(b"auxl", &[&[0, 4, 0, 1, 0, 5]]),
        atom(b"prem", &[&[0, 5, 0, 1, 0, 4]]),
        atom(b"auxl", &[&[0, 6, 0, 1, 0, 7]]),
        atom(b"prem", &[&[0, 7, 0, 1, 0, 6]]),
    ]
    .concat();
    let data = assemble(&paired, &ipco, &refs);
    let (packed, prem) = decode_wide_rgba_with_threads(&data, RgbaLe, 4).unwrap();
    assert!(prem);
    assert_eq!(packed.bytes, wide.bytes);
    for threads in [1, 4] {
        let tiled = decode_iso_hdr_rgba_with_threads(&data, threads).unwrap();
        assert_eq!(tiled.headroom, image.headroom);
        assert_eq!(tiled.rgba16_le, image.rgba16_le);
    }
}
