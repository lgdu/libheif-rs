// SPDX-License-Identifier: LGPL-3.0-or-later
#![cfg(feature = "encode")]

use heif_core::{
    HuaweiGainMap, ImageIndex, IsoGainMapDiagnostics, ItemError, PrimaryItem, VividLayout,
};
use heif_heic::{
    DecodeError, EncodeMode, Format, HuaweiGainCurve, PlanarImage, decode, decode_huawei_gain_map,
    decode_huawei_hdr, decode_huawei_hdr_with_threads, decode_huawei_sdr_with_threads,
    decode_iso_gain_map, decode_iso_hdr, decode_iso_hdr_with_threads, encode, encode_planar,
};

fn atom(kind: &[u8; 4], parts: &[&[u8]]) -> Vec<u8> {
    let len = 8 + parts.iter().map(|p| p.len()).sum::<usize>();
    let mut b = (len as u32).to_be_bytes().to_vec();
    b.extend(kind);
    for p in parts {
        b.extend_from_slice(p);
    }
    b
}

fn luma(x: usize, y: usize) -> u8 {
    (x * 11 + y * 7) as u8
}

// The five denominator fields are deliberately zero. Only the two headroom
// fields are valid fractions. The caller supplies a separate curve below.
fn damaged_tmap() -> Vec<u8> {
    let mut data = vec![0, 0, 0, 0, 0, 0x40];
    for (n, d) in [(0u32, 1u32), (6, 3), (0, 0), (2, 0), (1, 0), (0, 0), (0, 0)] {
        data.extend(n.to_be_bytes());
        data.extend(d.to_be_bytes());
    }
    data
}

// All HEVC streams are generated here. The primary repeats a single
// 64x64 tile, and the gain image is an independent 64x64 lossless I420.
fn fixture(chroma: u8, auxiliaries: bool) -> (Vec<u8>, Vec<u8>) {
    build(chroma, auxiliaries, None, 128, false)
}

fn build(
    chroma: u8,
    auxiliaries: bool,
    layout: Option<VividLayout>,
    side: u8,
    shared: bool,
) -> (Vec<u8>, Vec<u8>) {
    build_oriented(chroma, auxiliaries, layout, side, shared, false)
}

fn build_oriented(
    chroma: u8,
    auxiliaries: bool,
    layout: Option<VividLayout>,
    side: u8,
    shared: bool,
    oriented: bool,
) -> (Vec<u8>, Vec<u8>) {
    let pura = layout == Some(VividLayout::MetadataOnly);
    let mate = layout == Some(VividLayout::MatchingCurve);
    let mut rgb = Vec::new();
    for y in 0..64 {
        for x in 0..64 {
            rgb.extend([4 * x, 4 * y, 100]);
        }
    }
    let encoded = encode(&rgb, 64, 64, 90).unwrap();
    let tile = PrimaryItem::parse(&encoded).unwrap();
    let mut bytes: Vec<_> = (0..4096).map(|i| luma(i % 64, i / 64)).collect();
    bytes.extend([128; 2048]);
    *bytes.last_mut().unwrap() = chroma;
    let coded_gain = encode_planar(
        &PlanarImage {
            width: 64,
            height: 64,
            format: Format::I420,
            source_color: heif_pixels::ENCODE_COLOR,
            bytes,
        },
        EncodeMode::Lossless,
    )
    .unwrap();
    let gain = PrimaryItem::parse(&coded_gain).unwrap();
    let mut tmap = damaged_tmap();
    let mut vivid = vec![0x26, 0, 4, 0, 7, 2, 2, 1, u8::from(!pura), 0, 0, 33, 0, 28];
    vivid.extend([0; 28]);
    vivid.extend([0, 1, 42]);
    if layout.is_some() {
        for d in (29..62).step_by(8) {
            tmap[d] = 1
        }
    }
    if !pura {
        // A damaged record declares 63 bytes with 61 available and
        // repeats the missing denominators in the HDR Vivid extension.
        vivid.extend(if mate { [0, 61, 1] } else { [0, 63, 0] });
        vivid.extend(&tmap[22..]);
        vivid.extend([0; 20]);
    }
    let ispe = |side: u32| {
        atom(
            b"ispe",
            &[&[0; 4], &side.to_be_bytes(), &side.to_be_bytes()],
        )
    };
    let aux = |label: &[u8]| {
        atom(
            b"auxC",
            &[&[0; 4], b"urn:com:huawei:photo:5:0:0:aux:", label, &[0]],
        )
    };
    let mut ipco = [
        ispe(u32::from(side)),
        ispe(64),
        atom(b"hvcC", &[tile.hevc_config.unwrap()]),
        atom(b"hvcC", &[gain.hevc_config.unwrap()]),
        atom(b"colr", &[b"nclx\0\x01\0\x0d\0\x06\x80"]),
        atom(b"colr", &[b"nclx\0\x02\0\x02\0\x05\x80"]),
        atom(b"colr", &[b"nclx\0\x09\0\x12\0\x09\0"]),
        atom(b"pixi", &[&[0; 4], &[3, 8, 8, 8]]),
        atom(b"pixi", &[&[0; 4], &[3, 10, 10, 10]]),
        aux(b"linearhmap"),
        aux(b"depthmap"),
        aux(b"unrefocusmap"),
        aux(b"fragmentmap"),
        atom(b"rloc", &[&[0; 12]]),
        atom(b"clli", &[&[0; 4]]),
        atom(b"mdcv", &[&[0; 24]]),
        atom(b"colr", &[b"nclx\0\x02\0\x02\0\x06\x80"]),
    ]
    .concat();
    if oriented {
        assert!(mate);
        ipco.extend(atom(b"irot", &[&[1]]));
        ipco.extend(atom(b"imir", &[&[1]]));
    }
    let mut info = vec![0, 0, 0, 0, 0, 9];
    let mut loc = vec![1, 0, 0, 0, 0x44, 0, 0, 9];
    let mut assoc = vec![0, 0, 0, 0, 0, 0, 0, 8];
    let mut idat = Vec::new();
    let n = side / 64;
    let mut inputs = vec![0, 1, 0, n * n];
    inputs.extend([0, 2].repeat(usize::from(n * n)));
    let mut refs = [
        vec![0; 4],
        atom(b"dimg", &[&inputs]),
        atom(b"dimg", &[&[0, 4, 0, 2, 0, 1, 0, 3]]),
        atom(b"cdsc", &[&[0, 5, 0, 1, 0, 4]]),
    ]
    .concat();
    if shared {
        refs.extend(atom(b"cdsc", &[&[0, 5, 0, 1, 0, 1]]));
    }
    if mate {
        refs.extend(atom(b"dimg", &[&[0, 3, 0, 1, 0, 10]]));
        info[5] += 1;
        loc[7] += 1;
        assoc[7] += 1;
    }
    let mut item = |id: u8, kind: &[u8; 4], name: &[u8], data: &[u8], props: &[u8]| {
        info.extend(atom(
            b"infe",
            &[&[2, 0, 0, u8::from(id != 1), 0, id, 0, 0], kind, name],
        ));
        loc.extend([0, id, 0, 1, 0, 0, 0, 1]);
        loc.extend((idat.len() as u32).to_be_bytes());
        loc.extend((data.len() as u32).to_be_bytes());
        idat.extend(data);
        if !props.is_empty() {
            assoc.extend([0, id, props.len() as u8]);
            assoc.extend(props);
        }
        if auxiliaries && id >= 6 {
            refs.extend(atom(b"auxl", &[&[0, id, 0, 1, 0, 1]]));
        }
    };
    item(
        1,
        b"grid",
        b"\0",
        &[0, 0, n - 1, n - 1, 0, side, 0, side],
        &[1, 5, 8, 0x8f],
    );
    item(2, b"hvc1", b"\0", &tile.data, &[2, 0x83]);
    if oriented {
        item(
            3,
            b"grid",
            b"\0",
            &[0, 0, 0, 0, 0, 64, 0, 64],
            &[2, 6, 8, 0x93],
        );
        item(10, b"hvc1", b"\0", &gain.data, &[2, 0x84, 0x92]);
    } else if mate {
        item(3, b"grid", b"\0", &[0, 0, 0, 0, 0, 64, 0, 64], &[2, 6, 8]);
        item(10, b"hvc1", b"\0", &gain.data, &[2, 0x84]);
    } else {
        item(
            3,
            b"hvc1",
            b"\0",
            &gain.data,
            &[2, 0x84, if pura { 17 } else { 6 }, 8],
        );
    }
    item(4, b"tmap", b"\0", &tmap, &[1, 7, 9, 0x8f, 0x90]);
    item(5, b"it35", b"\0", &vivid, &[]);
    item(6, b"mime", b"HighBit\0image/vnd.huawei\0\0", &[1], &[10]);
    item(7, b"mime", b"DepthP\0image/vnd.huawei\0\0", &[2], &[11]);
    item(8, b"hvc1", b"\0", &tile.data, &[2, 0x83, 12]);
    item(9, b"hvc1", b"\0", &tile.data, &[2, 0x83, 13, 0x8e]);
    let meta = atom(
        b"meta",
        &[
            &[0; 4],
            &atom(b"hdlr", &[&[0; 8], b"pict", &[0; 13]]),
            &atom(b"pitm", &[&[0, 0, 0, 0, 0, 1]]),
            &atom(b"iinf", &[&info]),
            &atom(b"iloc", &[&loc]),
            &atom(b"iref", &[&refs]),
            &atom(
                b"iprp",
                &[&atom(b"ipco", &[&ipco]), &atom(b"ipma", &[&assoc])],
            ),
            &atom(b"idat", &[&idat]),
        ],
    );
    let file = [
        atom(b"ftyp", &[b"heic\0\0\0\0mif1heictmap"]),
        meta,
        atom(b"mdat", &[&[0; 8]]),
        if layout.is_some() {
            vec![]
        } else {
            vec![0xff; 12]
        },
    ]
    .concat();
    (file, decode(&encoded).unwrap().rgb)
}

#[test]
fn vivid_profile_retains_raw_luma_through_independent_tile_and_grid_transforms() {
    let profile = Some(VividLayout::MatchingCurve);
    let (file, _) = build_oriented(129, false, profile, 128, false, true);
    assert_eq!(
        ImageIndex::parse(&file).unwrap().vivid_layout().unwrap(),
        profile
    );
    let gain = decode_iso_gain_map(&file).unwrap();
    assert_eq!((gain.width, gain.height), (64, 64));
    for (i, &code) in gain.samples.iter().enumerate() {
        assert_eq!(code, luma(63 - i / 64, 63 - i % 64));
    }
    let hdr = decode_iso_hdr(&file).unwrap();
    assert_eq!(
        hdr.rgb16_le,
        decode_iso_hdr_with_threads(&file, 4).unwrap().rgb16_le
    );
    let (invalid, _) = build_oriented(130, false, profile, 128, false, true);
    assert!(decode_iso_gain_map(&invalid).is_err());
    assert!(decode_iso_hdr(&invalid).is_err());
}

const CURVE: HuaweiGainCurve = HuaweiGainCurve {
    minimum: -0.5,
    maximum: 2.5,
    gamma: 1.5,
    base_offset: 0.015625,
    alternate_offset: 0.03125,
};

fn factor(x: usize, y: usize) -> f64 {
    sample_gain(x, y, 2., CURVE)
}

fn sample_gain(x: usize, y: usize, scale: f64, curve: HuaweiGainCurve) -> f64 {
    let axis = |i: usize| {
        let v = ((i as f64 + 0.5) / scale - 0.5).clamp(0.0, 63.0);
        [
            (v.floor() as usize, 1.0 - v.fract()),
            (v.ceil() as usize, v.fract()),
        ]
    };
    let mut sample = 0.0;
    for (i, wx) in axis(x) {
        for (j, wy) in axis(y) {
            sample += wx * wy * f64::from(luma(i, j));
        }
    }
    (curve.minimum + (curve.maximum - curve.minimum) * (sample / 255.0).powf(1.0 / curve.gamma))
        .exp2()
}

#[test]
fn recovers_only_the_inputs_until_a_curve_is_supplied() {
    let (file, tile) = fixture(128, true);
    let diag = IsoGainMapDiagnostics::inspect(&file).unwrap().unwrap();
    assert_eq!(
        (
            diag.zero_denominators,
            diag.mime_auxiliary_references,
            diag.trailing_bytes
        ),
        (5, 2, 12)
    );
    assert_eq!(
        diag.metadata_error,
        Some(ItemError::Invalid("tmap denominator"))
    );
    assert_eq!(ImageIndex::parse(&file).unwrap_err(), ItemError::Truncated);
    assert!(decode_iso_hdr(&file).is_err());
    assert!(decode_iso_gain_map(&file).is_err());
    let prefix = &file[..file.len() - 12];
    assert_eq!(
        ImageIndex::parse(prefix).unwrap_err(),
        ItemError::Invalid("image reference")
    );
    // Isolate the denominator failure from both earlier container errors.
    let (plain, _) = fixture(128, false);
    let plain = &plain[..plain.len() - 12];
    let bad_fraction = DecodeError::Container(ItemError::Invalid("tmap denominator"));
    assert_eq!(decode_iso_hdr(plain).unwrap_err(), bad_fraction);
    assert_eq!(decode_iso_gain_map(plain).unwrap_err(), bad_fraction);
    assert!(HuaweiGainMap::parse(plain).is_err());

    let input = HuaweiGainMap::parse(prefix).unwrap();
    assert_eq!(
        (input.tmap_id, input.image.id, input.base.tiles.len()),
        (4, 3, 4)
    );
    assert!(input.base.has_auxiliary);
    let gain = decode_huawei_gain_map(&file).unwrap();
    assert_eq!(
        (gain.width, gain.height, gain.headroom),
        (64, 64, Some(4.0))
    );
    let expected: Vec<_> = (0..4096).map(|i| luma(i % 64, i / 64)).collect();
    assert_eq!(gain.samples, expected);
    let sdr = decode_huawei_sdr_with_threads(&file, 1).unwrap();
    assert_eq!((sdr.width, sdr.height), (128, 128));
    assert_eq!(
        sdr.rgb,
        decode_huawei_sdr_with_threads(&file, 4).unwrap().rgb
    );
    let hdr = decode_huawei_hdr(&file, CURVE).unwrap();
    assert_eq!((hdr.width, hdr.height, hdr.headroom), (128, 128, 4.0));
    assert_eq!(
        hdr.rgb16_le,
        decode_huawei_hdr_with_threads(&file, CURVE, 4)
            .unwrap()
            .rgb16_le
    );
    assert_eq!(hdr.rgb16_le.len(), 128 * 128 * 6);
    for y in 0..128 {
        for x in 0..128 {
            let k = factor(x, y);
            for c in 0..3 {
                let i = (y * 128 + x) * 3 + c;
                let base = tile[((y % 64) * 64 + x % 64) * 3 + c];
                assert_eq!(sdr.rgb[i], base);
                let v = f64::from(base) / 255.0;
                let linear = if v <= 0.04045 {
                    v / 12.92
                } else {
                    ((v + 0.055) / 1.055).powf(2.4)
                };
                let value = (linear + CURVE.base_offset) * k - CURVE.alternate_offset;
                let expected = (value * 65535.0 / 4.0).round() as u16;
                let actual = u16::from_le_bytes([hdr.rgb16_le[2 * i], hdr.rgb16_le[2 * i + 1]]);
                assert!(
                    actual.abs_diff(expected) <= 1,
                    "channel {i}: {actual} vs {expected}"
                );
            }
        }
    }
}

#[test]
fn rejects_invalid_curves_worker_counts_and_non_neutral_chroma() {
    let (file, _) = fixture(128, true);
    for curve in [
        HuaweiGainCurve {
            gamma: 0.0,
            ..CURVE
        },
        HuaweiGainCurve {
            minimum: f64::NAN,
            ..CURVE
        },
        HuaweiGainCurve {
            maximum: -1.0,
            ..CURVE
        },
        HuaweiGainCurve {
            base_offset: f64::INFINITY,
            ..CURVE
        },
        HuaweiGainCurve {
            alternate_offset: f64::NAN,
            ..CURVE
        },
    ] {
        assert_eq!(
            decode_huawei_hdr(&file, curve).unwrap_err(),
            DecodeError::Invalid("Huawei gain curve")
        );
    }
    for n in [0, 65] {
        assert!(decode_huawei_hdr_with_threads(&file, CURVE, n).is_err());
        assert!(decode_huawei_sdr_with_threads(&file, n).is_err());
    }
    let (coloured, _) = fixture(129, true);
    assert_eq!(
        decode_huawei_gain_map(&coloured).unwrap_err(),
        DecodeError::Unsupported("non-neutral gain chroma")
    );
    assert!(decode_huawei_hdr(&coloured, CURVE).is_err());
}

#[test]
fn other_damaged_profiles_never_enter_recovery() {
    let (file, _) = fixture(128, true);
    let (shared, _) = build(128, true, None, 128, true);
    assert_eq!(
        HuaweiGainMap::parse(&shared).unwrap_err(),
        ItemError::Invalid("shared Vivid record")
    );
    let tmap = damaged_tmap();
    let mut truncated = file.clone();
    let start = file.len() - 12;
    truncated[start + 4..start + 8].copy_from_slice(b"free");
    assert_eq!(
        HuaweiGainMap::parse(&truncated).unwrap_err(),
        ItemError::Truncated
    );
    for (needle, offset) in [
        (tmap.as_slice(), 16), // headroom numerator
        (&tmap, 29),           // one missing denominator restored
        (b"HighBit", 0),
        (b"depthmap", 0),
        (b"rloc", 0),
        (b"auxl", 9), // wrong master
        (b"nclx\0\x02\0\x02", 9),
        (b"nclx\0\x09\0\x12", 7),
        (&[0x26, 0, 4, 0, 7, 2, 2, 1, 1, 0], 13), // static length
        (&[0x26, 0, 4, 0, 7, 2, 2, 1, 1, 0], 43), // dynamic length
        (&[0x26, 0, 4, 0, 7, 2, 2, 1, 1, 0], 46), // extension length
        (&[0x26, 0, 4, 0, 7, 2, 2, 1, 1, 0], 47), // component count
        (&[0x26, 0, 4, 0, 7, 2, 2, 1, 1, 0], 51), // disagreeing Vivid copy
    ] {
        let at = file
            .windows(needle.len())
            .position(|x| x == needle)
            .unwrap();
        let mut bad = file.clone();
        bad[at + offset] ^= 1;
        assert!(HuaweiGainMap::parse(&bad).is_err(), "{needle:?} + {offset}");
        assert!(decode_huawei_gain_map(&bad).is_err());
        assert!(decode_huawei_hdr(&bad, CURVE).is_err());
    }
}

#[test]
fn valid_vivid_takes_the_iso_path_and_checks_chroma() {
    let curve = HuaweiGainCurve {
        minimum: 0.,
        maximum: 2.,
        gamma: 1.,
        base_offset: 0.,
        alternate_offset: 0.,
    };
    for (profile, scale, chroma) in [
        (VividLayout::MetadataOnly, 1, 128),
        (VividLayout::MetadataOnly, 3, 128),
        (VividLayout::MatchingCurve, 2, 127),
    ] {
        let (file, tile) = build(chroma, false, Some(profile), (scale * 64) as u8, false);
        assert_eq!(
            ImageIndex::parse(&file).unwrap().vivid_layout().unwrap(),
            Some(profile)
        );
        assert!(HuaweiGainMap::parse(&file).is_err());
        let map = decode_iso_gain_map(&file).unwrap();
        let expected: Vec<_> = (0..4096).map(|i| luma(i % 64, i / 64)).collect();
        assert_eq!(map.samples, expected);
        let hdr = decode_iso_hdr(&file).unwrap();
        assert_eq!(
            hdr.rgb16_le,
            decode_iso_hdr_with_threads(&file, 4).unwrap().rgb16_le
        );
        let width = scale * 64;
        assert_eq!(hdr.rgb16_le.len(), width * width * 6);
        for (i, px) in hdr.rgb16_le.chunks_exact(6).enumerate() {
            let (x, y) = (i % width, i / width);
            let multiplier = sample_gain(x, y, scale as f64, curve);
            let start = 3 * (x % 64 + y % 64 * 64);
            for c in 0..3 {
                let v = f64::from(tile[start + c]) / 255.;
                let linear = if v <= 0.04045 {
                    v / 12.92
                } else {
                    ((v + 0.055) / 1.055).powf(2.4)
                };
                let target = (linear * multiplier * 65535. / 4.).round() as u16;
                let actual = u16::from_le_bytes([px[2 * c], px[2 * c + 1]]);
                assert!(
                    target.abs_diff(actual) <= 1,
                    "{profile:?} ({x},{y}) {actual} vs {target}"
                );
            }
        }
        let (bad, _) = build(chroma - 1, false, Some(profile), (scale * 64) as u8, false);
        assert!(decode_iso_gain_map(&bad).is_err());
        assert!(decode_iso_hdr(&bad).is_err());
    }
}
