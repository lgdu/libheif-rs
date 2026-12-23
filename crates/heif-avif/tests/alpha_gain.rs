// SPDX-License-Identifier: LGPL-3.0-or-later
//! A single colour image, an independently tiled alpha plane and a smaller
//! RGB gain map with different horizontal and vertical scale factors.
#![cfg(feature = "encode")]

use heif_avif::{
    DecodeError, EncodeMode::Lossless, Format, HdrImage, HdrPrimaries, HdrTransfer, PlanarImage,
    decode_iso_hdr, decode_iso_hdr_rgba, decode_iso_hdr_rgba_with_threads, encode_hdr_with_threads,
    encode_lossless, encode_planar,
};
use heif_core::{IsoGainMapMetadata, Nclx, PrimaryItem};

fn atom(kind: &[u8; 4], parts: &[&[u8]]) -> Vec<u8> {
    let payload = parts.concat();
    let size = (payload.len() + 8) as u32;
    [&size.to_be_bytes()[..], kind, &payload].concat()
}

// Item 1 is the primary. Item 3 applies item 2 to it. If present, alpha
// grid 4 takes its left and right tiles from items 5 and 6, respectively.
type Item<'a> = (&'a [u8; 4], &'a [u8], &'a [u8]);

fn document(items: &[Item<'_>], ipco: &[u8], prem: bool) -> Vec<u8> {
    let mut refs = atom(b"dimg", &[&[0, 3, 0, 2, 0, 1, 0, 2]]);
    if items.len() == 6 {
        refs.extend(atom(b"dimg", &[&[0, 4, 0, 2, 0, 5, 0, 6]]));
        refs.extend(atom(b"auxl", &[&[0, 4, 0, 1, 0, 1]]));
        if prem {
            refs.extend(atom(b"prem", &[&[0, 1, 0, 1, 0, 4]]));
        }
    }
    assemble(items, ipco, &refs)
}

fn assemble(items: &[Item<'_>], ipco: &[u8], refs: &[u8]) -> Vec<u8> {
    let count = items.len() as u8;
    let mut iinf = vec![0, 0, 0, 0, 0, count];
    let mut iloc = vec![1, 0, 0, 0, 0x44, 0, 0, count];
    let mut ipma = vec![0, 0, 0, 0, 0, 0, 0, count];
    let mut idat = Vec::new();
    for (id, &(kind, data, props)) in (1u8..).zip(items) {
        let hidden = !matches!(id, 1 | 3);
        iinf.extend(atom(
            b"infe",
            &[&[2, 0, 0, hidden as u8, 0, id, 0, 0], kind, &[0]],
        ));
        iloc.extend([0, id, 0, 1, 0, 0, 0, 1]);
        iloc.extend((idat.len() as u32).to_be_bytes());
        iloc.extend((data.len() as u32).to_be_bytes());
        idat.extend_from_slice(data);
        ipma.extend([0, id, props.len() as u8]);
        ipma.extend_from_slice(props);
    }
    let meta = atom(
        b"meta",
        &[
            &[0; 4],
            &atom(b"hdlr", &[&[0; 8], b"pict", &[0; 13]]),
            &atom(b"pitm", &[&[0, 0, 0, 0, 0, 1]]),
            &atom(b"iinf", &[&iinf]),
            &atom(b"iloc", &[&iloc]),
            &atom(b"iref", &[&[0; 4], refs]),
            &atom(b"iprp", &[ipco, &atom(b"ipma", &[&ipma])]),
            &atom(b"idat", &[&idat]),
        ],
    );
    [atom(b"ftyp", &[b"avif\0\0\0\0mif1aviftmap"]), meta].concat()
}

fn mask(right: bool, pq: bool) -> Vec<u8> {
    let mut bytes = Vec::new();
    for y in 0..64u16 {
        for x in 0..64u16 {
            let code = y * 128 + u16::from(right) * 64 + x;
            if pq {
                bytes.extend((code % 1024).to_le_bytes());
            } else {
                bytes.push(code as u8);
            }
        }
    }
    let image = PlanarImage {
        width: 64,
        height: 64,
        bytes,
        format: if pq { Format::I400p10 } else { Format::I400 },
        source_color: Nclx {
            primaries: 1,
            transfer: 13,
            matrix: 6,
            full_range: true,
        },
    };
    encode_planar(&image, Lossless).unwrap()
}

// The public encoder requires matching aspect ratios and opaque inputs.
// Reuse its lossless AV1 packets and assemble the extra associations here.
fn fixtures(pq: bool) -> [Vec<u8>; 3] {
    let depth = if pq { 10 } else { 8 };
    let base = if pq {
        let image = HdrImage {
            width: 128,
            height: 64,
            headroom: 4.,
            rgb16_le: 8192u16.to_le_bytes().repeat(128 * 64 * 3),
        };
        encode_hdr_with_threads(&image, HdrPrimaries::Bt2020, HdrTransfer::Pq, Lossless, 1).unwrap()
    } else {
        encode_lossless(&[144; 128 * 64 * 3], 128, 64).unwrap()
    };
    let samples: Vec<_> = (0..54 * 28)
        .flat_map(|i| [(i % 54 * 4) as u8, (i / 54 * 8) as u8, 128])
        .collect();
    let gain = encode_lossless(&samples, 54, 28).unwrap();
    let files = [base, gain, mask(false, pq), mask(true, pq)];
    let [base, gain, left, right] = files.each_ref().map(|v| PrimaryItem::parse(v).unwrap());
    assert_eq!(left.av1_config, right.av1_config);
    let tmap = IsoGainMapMetadata {
        channels: 3,
        use_base_colour_space: true,
        base_hdr_headroom: if pq { 2. } else { 0. },
        alternate_hdr_headroom: if pq { 0. } else { 2. },
        gain_map_min: [0.; 3],
        gain_map_max: [1.; 3],
        gamma: [1.; 3],
        base_offset: [0.; 3],
        alternate_offset: [0.; 3],
    }
    .to_tmap()
    .unwrap();
    let ispe = |w, h| atom(b"ispe", &[&[0; 4], &[0, 0, 0, w, 0, 0, 0, h]]);
    let config = |item: &PrimaryItem<'_>| atom(b"av1C", &[item.av1_config.unwrap()]);
    let rgb = b"nclx\0\x01\0\x0d\0\0\x80";
    let bt2020 = b"nclx\0\x09\0\x10\0\x09\0";
    let ipco = atom(
        b"ipco",
        &[
            &ispe(128, 64),
            &ispe(54, 28),
            &ispe(64, 64),
            &config(&base),
            &config(&gain),
            &config(&left),
            &atom(b"colr", &[if pq { bt2020 } else { rgb }]),
            &atom(b"colr", &[rgb]),
            &atom(b"pixi", &[&[0; 4], &[3, depth, depth, depth]]),
            &atom(b"pixi", &[&[0; 4], &[3, 8, 8, 8]]),
            &atom(b"pixi", &[&[0; 4], &[1, depth]]),
            &atom(
                b"auxC",
                &[b"\0\0\0\0urn:mpeg:mpegB:cicp:systems:auxiliary:alpha\0"],
            ),
        ],
    );
    let items: [Item; 6] = [
        (b"av01", &base.data, &[1, 0x84, 7, 9]),
        (b"av01", &gain.data, &[2, 0x85, 8, 10]),
        (b"tmap", &tmap, &[1, 8, 10]),
        (b"grid", &[0, 0, 0, 1, 0, 128, 0, 64], &[1, 11, 0x8c]),
        (b"av01", &left.data, &[3, 0x86, 11]),
        (b"av01", &right.data, &[3, 0x86, 11]),
    ];
    [
        document(&items[..3], &ipco, false),
        document(&items, &ipco, false),
        document(&items, &ipco, true),
    ]
}

#[test]
fn straight_alpha_is_independent_of_gain_and_thread_budget() {
    for pq in [false, true] {
        let [plain, straight, prem] = fixtures(pq);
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
        assert_eq!(
            decode_iso_hdr_rgba(&prem).unwrap_err(),
            DecodeError::Unsupported("premultiplied ISO HDR base")
        );
    }
}

#[test]
fn tile_masks_can_be_shared_but_must_cover_every_tile_once() {
    let rgb = encode_lossless(&[42; 64 * 64 * 3], 64, 64).unwrap();
    let mask = mask(false, false);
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
    let files = [base, gain, mask(false, true), mask(true, true)];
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
        let a = (((i % 1024) * 65535 + 511) / 1023) as u16;
        assert_eq!(&rgba[6..], &a.to_le_bytes());
        assert_eq!(&rgba[6..], &alternate[6..]);
    }
    assert!(render(&data, 0, 1.).is_err());
    assert!(render(&document(&items, &ipco, true), 1, 1.).is_err());
    items[2].2 = &[1, 7, 9, 12];
    assert!(matches!(
        render(&document(&items, &ipco, false), 1, 1.),
        Err(DecodeError::Unsupported("libavif PQ gain map layout"))
    ));
}
