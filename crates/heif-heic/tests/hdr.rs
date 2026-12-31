// SPDX-License-Identifier: LGPL-3.0-or-later
#![cfg(feature = "encode")]
use heif_core::{ImageIndex, PrimaryItem};
use heif_heic::{
    DecodeError, EncodeMode, Format, PlanarImage, decode, decode_gain_map,
    decode_gain_map_with_threads, decode_hdr, decode_hdr_with_threads, decode_iso_gain_map,
    decode_iso_gain_map_rgb, decode_iso_gain_map_rgb_with_threads,
    decode_iso_gain_map_with_threads, decode_iso_hdr, decode_iso_hdr_with_threads, encode,
    encode_planar,
};

#[path = "hdr/alpha.rs"]
mod alpha;

const XMP: &[u8] = br##"<x:xmpmeta xmlns:x="adobe:ns:meta/">
<rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
<rdf:Description xmlns:HDRGainMap="http://ns.apple.com/HDRGainMap/1.0/">
<HDRGainMap:HDRGainMapHeadroom>4</HDRGainMap:HDRGainMapHeadroom>
<HDRGainMap:HDRGainMapVersion>131072</HDRGainMap:HDRGainMapVersion>
</rdf:Description></rdf:RDF></x:xmpmeta>"##;

fn atom(kind: &[u8; 4], parts: &[&[u8]]) -> Vec<u8> {
    let len = parts.iter().map(|x| x.len()).sum::<usize>() + 8;
    let mut b = (len as u32).to_be_bytes().to_vec();
    b.extend(kind);
    for part in parts {
        b.extend_from_slice(part);
    }
    b
}

fn base() -> [Vec<u8>; 2] {
    std::array::from_fn(|i| {
        let mut rgb = Vec::new();
        for y in 0..96 {
            for x in 0..128 {
                rgb.extend([x * 2, y * 2, 48 + i as u8 * 130]);
            }
        }
        encode(&rgb, 128, 96, 90).unwrap()
    })
}

fn sample(x: usize, y: usize, tile: usize) -> u8 {
    (x * 7 + y * 23 + tile * 111) as u8
}

fn mono(width: u32, height: u32, tile: usize) -> Vec<u8> {
    let img = PlanarImage {
        width,
        height,
        format: Format::I400,
        source_color: heif_pixels::ENCODE_COLOR,
        bytes: (0..height)
            .flat_map(|y| (0..width).map(move |x| sample(x as usize, y as usize, tile)))
            .collect(),
    };
    encode_planar(&img, EncodeMode::Lossless).unwrap()
}

// A 224x160 primary grid with partial right and bottom tiles. Its gain map
// is either an 80x112 coded image or a 112x80 grid with a different rotation.
fn fixture(base: &[Vec<u8>; 2], maps: &[Vec<u8>], mirror: bool) -> Vec<u8> {
    assemble(base, maps, mirror, None)
}

#[derive(Clone, Copy)]
enum IsoLayout {
    Half,
    Full,
    Fractional { alternate: Option<u8> },
    Samsung { base_height: u8 },
}

const SAMSUNG: &[u8] = b"urn:com:samsung:photo:2024:aux:hdrgainmap";

// The ISO fixture derives the alternate image from [primary, gain] with
// a tmap item. Only the Samsung layout also attaches the map via auxl.
fn assemble(
    base: &[Vec<u8>; 2],
    maps: &[Vec<u8>],
    mirror: bool,
    iso: Option<(&[u8], IsoLayout)>,
) -> Vec<u8> {
    assemble_profile(base, maps, mirror, iso, None)
}

fn assemble_profile(
    base: &[Vec<u8>; 2],
    maps: &[Vec<u8>],
    mirror: bool,
    iso: Option<(&[u8], IsoLayout)>,
    icc: Option<&[u8]>,
) -> Vec<u8> {
    assemble_with_alpha(base, maps, mirror, iso, icc, None)
}

fn assemble_with_alpha(
    base: &[Vec<u8>; 2],
    maps: &[Vec<u8>],
    mirror: bool,
    iso: Option<(&[u8], IsoLayout)>,
    icc: Option<&[u8]>,
    alpha: Option<(&[u8], bool)>,
) -> Vec<u8> {
    let (samsung, height, scale) = match iso {
        Some((_, IsoLayout::Samsung { base_height })) => (true, base_height, 1),
        Some((_, IsoLayout::Full)) => (false, 160, 2),
        _ => (false, 160, 1),
    };
    let grid = maps.len() == 2 || samsung;
    let fractional = matches!(iso, Some((_, IsoLayout::Fractional { .. })));
    let rotate_base = grid && !samsung;
    let count = if grid { 5 + maps.len() as u8 } else { 5 } + u8::from(alpha.is_some());
    let (gw, gh) = if samsung {
        (40, 56)
    } else {
        (112 * scale, 80 * scale)
    };
    let ispe = |w, h| atom(b"ispe", &[&[0; 4], &[0, 0, 0, w, 0, 0, 0, h]]);
    let mut ipco = [
        ispe(224, height),
        ispe(128, 96),
        if fractional {
            ispe(120, 168)
        } else {
            ispe(80 * scale, 112 * scale)
        },
        ispe(gw, gh),
        ispe(64 * scale, 64 * scale),
        atom(b"colr", &[b"nclx\0\x01\0\x0d\0\x06\x80"]),
        if iso.is_some() {
            if rotate_base {
                ispe(height, 224)
            } else {
                ispe(224, height)
            }
        } else {
            atom(
                b"auxC",
                &[&[0; 4], b"urn:com:apple:photo:2020:aux:hdrgainmap\0"],
            )
        },
        atom(b"irot", &[&[3]]),
        atom(b"imir", &[&[1]]),
        atom(b"irot", &[&[1]]),
    ]
    .concat();
    let mut config = 10;
    let mut tone_properties = vec![7];
    if let Some((
        _,
        IsoLayout::Fractional {
            alternate: Some(id),
        },
    )) = iso
    {
        ipco.extend(atom(b"colr", &[b"nclx", &[0, id, 0, 13, 0, 6, 128]]));
        config += 1;
        tone_properties.push(config);
    }
    if samsung {
        ipco.extend(atom(b"auxC", &[&[0; 4], SAMSUNG, &[0]]));
        ipco.extend(atom(b"pixi", &[&[0; 4], &[3, 8, 8, 8]]));
        config += 2;
    }
    let mut alpha_size = 1;
    let mut alpha_properties = Vec::new();
    if let Some((file, _)) = alpha {
        ipco.extend(atom(b"auxC", &[&[0; 4], b"urn:mpeg:hevc:2015:auxid:1\0"]));
        config += 1;
        alpha_properties.push(config);
        let mask = PrimaryItem::parse(file).unwrap();
        if (mask.width, mask.height) != (224, u32::from(height)) {
            // Crop this independently padded mask before rotation.
            let fields = [224u32, 1, u32::from(height), 1, 0, 1, 0, 1];
            ipco.extend(ispe(
                mask.width.try_into().unwrap(),
                mask.height.try_into().unwrap(),
            ));
            ipco.extend(atom(b"clap", &[&fields.map(u32::to_be_bytes).concat()]));
            alpha_size = config + 1;
            config += 2;
            alpha_properties.push(0x80 | config);
        }
        if rotate_base {
            // Counterclockwise, opposite to the primary.
            alpha_properties.push(0x8a);
        }
    }
    let mut iinf = vec![0, 0, 0, 0, 0, count];
    let mut ipma = vec![0, 0, 0, 0, 0, 0, 0, count - u8::from(iso.is_none())];
    let mut iloc = vec![1, 0, 0, 0, 0x44, 0, 0, count];
    let mut idat = Vec::new();
    let mut add = |id, kind: &[u8], data: &[u8], properties: &[u8]| {
        iinf.extend(atom(
            b"infe",
            &[&[2, 0, 0, u8::from(id != 1), 0, id, 0, 0], kind],
        ));
        iloc.extend([0, id, 0, 1, 0, 0, 0, 1]);
        iloc.extend((idat.len() as u32).to_be_bytes());
        iloc.extend((data.len() as u32).to_be_bytes());
        idat.extend(data);
        if !properties.is_empty() {
            ipma.extend([0, id, properties.len() as u8]);
            ipma.extend(properties);
        }
    };
    let mut coded = |file: &[u8], id, size, extra: &[u8]| {
        let item = PrimaryItem::parse(file).unwrap();
        ipco.extend(atom(b"hvcC", &[item.hevc_config.unwrap()]));
        config += 1;
        let props = [&[size, 0x80 | config][..], extra].concat();
        add(id, b"hvc1\0", &item.data, &props);
    };
    coded(&base[0], 2, 2, &[]);
    coded(&base[1], 3, 2, &[]);
    if grid {
        for (i, tile) in maps.iter().enumerate() {
            coded(tile, 6 + i as u8, 5, &[]);
        }
    } else {
        let mut props = if iso.is_some() {
            vec![0x88]
        } else {
            vec![7, 0x88]
        };
        if mirror {
            props.push(0x89);
        }
        coded(&maps[0], 4, 3, &props);
    }
    if let Some((file, _)) = alpha {
        coded(file, count, alpha_size, &alpha_properties);
    }
    let mut primary = vec![1, 6];
    if samsung {
        primary.push(0x89);
    } else if rotate_base {
        primary.push(0x88);
    }
    if let Some(data) = icc {
        let at = ipco.windows(4).position(|v| v == b"nclx").unwrap();
        ipco[at + 5] = 2;
        ipco[at + 7] = 2;
        ipco.extend(atom(b"colr", &[b"prof", data]));
        primary.push(config + 1);
    }
    add(1, b"grid\0", &[0, 0, 1, 1, 0, 224, 0, height], &primary);
    let mut refs = atom(b"dimg", &[&[0, 1, 0, 4, 0, 3, 0, 2, 0, 2, 0, 3]]);
    if samsung {
        // A clipped 64x64 I420 tile rotated counterclockwise. Its own
        // orientation is independent of the primary's horizontal mirror.
        add(
            4,
            b"grid\0",
            &[0, 0, 0, 0, 0, gw, 0, gh],
            &[4, 11, 12, 0x8a],
        );
        refs.extend(atom(b"dimg", &[&[0, 4, 0, 1, 0, 6]]));
        refs.extend(atom(b"auxl", &[&[0, 4, 0, 1, 0, 1]]));
    } else if grid {
        add(
            4,
            b"grid\0",
            &[0, 0, 1, 1, 0, gw, 0, gh],
            if iso.is_some() {
                &[4, 0x8a]
            } else {
                &[4, 7, 0x8a]
            },
        );
        refs.extend(atom(b"dimg", &[&[0, 4, 0, 4, 0, 7, 0, 6, 0, 6, 0, 7]]));
    }
    if let Some((fields, _)) = iso {
        add(5, b"tmap\0", fields, &tone_properties);
        refs.extend(atom(b"dimg", &[&[0, 5, 0, 2, 0, 1, 0, 4]]));
    } else {
        add(5, b"mime\0application/rdf+xml\0", XMP, &[]);
        refs.extend(atom(b"auxl", &[&[0, 4, 0, 1, 0, 1]]));
        refs.extend(atom(b"cdsc", &[&[0, 5, 0, 1, 0, 4]]));
    }
    if let Some((_, associated)) = alpha {
        refs.extend(atom(b"auxl", &[&[0, count, 0, 1, 0, 1]]));
        if associated {
            refs.extend(atom(b"prem", &[&[0, 1, 0, 1, 0, count]]));
        }
    }
    let meta = atom(
        b"meta",
        &[
            &[0; 4],
            &atom(b"hdlr", &[&[0; 8], b"pict", &[0; 13]]),
            &atom(b"pitm", &[&[0, 0, 0, 0, 0, 1]]),
            &atom(b"iinf", &[&iinf]),
            &atom(b"iloc", &[&iloc]),
            &atom(b"iref", &[&[0; 4], &refs]),
            &atom(
                b"iprp",
                &[&atom(b"ipco", &[&ipco]), &atom(b"ipma", &[&ipma])],
            ),
            &atom(b"idat", &[&idat]),
        ],
    );
    [atom(b"ftyp", &[b"heic\0\0\0\0mif1heic"]), meta].concat()
}

// Independent double-precision oracle, sampling across all tile and strip
// boundaries. Pixel centres are half a pixel from their outer edges.
fn interpolate(samples: &[u8], w: usize, h: usize, x: usize, y: usize, dst: (usize, usize)) -> f64 {
    let axis = |p: usize, n: usize, size: usize| {
        let q = ((p as f64 + 0.5) * n as f64 / size as f64 - 0.5).clamp(0., (n - 1) as f64);
        [
            (q.floor() as usize, 1. - q.fract()),
            (q.ceil() as usize, q.fract()),
        ]
    };
    let mut encoded = 0.;
    for (i, wx) in axis(x, w, dst.0) {
        for (j, wy) in axis(y, h, dst.1) {
            encoded += f64::from(samples[j * w + i]) * wx * wy;
        }
    }
    encoded / 255.
}

fn gain_factor(samples: &[u8], w: usize, h: usize, x: usize, y: usize) -> f64 {
    let g = interpolate(samples, w, h, x, y, (2 * w, 2 * h));
    let linear = if g < 0.081 {
        g / 4.5
    } else {
        ((g + 0.099) / 1.099).powf(1. / 0.45)
    };
    1. + 3. * linear
}

fn expected_samples(grid: bool, mirror: bool, scale: usize) -> (usize, usize, Vec<u8>) {
    let (w, h) = if grid {
        (80 * scale, 112 * scale)
    } else {
        (112 * scale, 80 * scale)
    };
    let expected = (0..w * h)
        .map(|i| {
            let (x, y) = (i % w, i / w);
            if grid {
                // The map rotates counterclockwise, the base clockwise.
                let (sx, sy) = (h - 1 - y, x);
                let tile = 64 * scale;
                sample(sx % tile, sy % tile, usize::from(sx / tile == sy / tile))
            } else {
                // The optional horizontal mirror follows clockwise rotation.
                sample(y, if mirror { x } else { w - 1 - x }, 0)
            }
        })
        .collect();
    (w, h, expected)
}

fn check(file: &[u8], base: &[Vec<u8>; 2], grid: bool, mirror: bool) {
    let (w, h, expected) = expected_samples(grid, mirror, 1);
    for map in [decode_gain_map(file), decode_gain_map_with_threads(file, 4)] {
        let map = map.unwrap();
        assert_eq!((map.width, map.height), (w as u32, h as u32));
        assert_eq!(map.headroom, Some(4.));
        assert_eq!(map.samples, expected);
    }
    let result = decode_hdr(file).unwrap();
    assert_eq!(
        result.rgb16_le,
        decode_hdr_with_threads(file, 4).unwrap().rgb16_le
    );
    assert_eq!((result.width, result.height), (2 * w as u32, 2 * h as u32));
    assert_eq!(result.headroom, 4.);
    assert_eq!(result.rgb16_le.len(), 24 * w * h);
    let tiles = base.each_ref().map(|f| decode(f).unwrap());
    for (p, pixel) in result.rgb16_le.chunks_exact(6).enumerate() {
        let (x, y) = (p % (2 * w), p / (2 * w));
        let (sx, sy) = if grid { (y, 159 - x) } else { (x, y) };
        let src = &tiles[usize::from(sx / 128 == sy / 96)].rgb;
        let gain = gain_factor(&expected, w, h, x, y);
        for (c, word) in pixel.chunks_exact(2).enumerate() {
            let code = f64::from(src[3 * (sy % 96 * 128 + sx % 128) + c]) / 255.;
            let linear = if code <= 0.04045 {
                code / 12.92
            } else {
                ((code + 0.055) / 1.055).powf(2.4)
            };
            let want = (linear * gain * 65535. / 4.).round() as u16;
            let got = u16::from_le_bytes([word[0], word[1]]);
            assert!(
                got.abs_diff(want) <= 1,
                "at {x},{y} channel {c}: {got} vs {want}"
            );
        }
    }
}

#[test]
fn coded_gain_rotation_then_mirror_and_composition() {
    let tiles = base();
    let maps = [mono(80, 112, 0)];
    for mirror in [false, true] {
        check(&fixture(&tiles, &maps, mirror), &tiles, false, mirror);
    }
}

#[test]
fn independently_oriented_grids_compose_across_tile_edges() {
    let tiles = base();
    let maps = [mono(64, 64, 0), mono(64, 64, 1)];
    check(&fixture(&tiles, &maps, false), &tiles, true, false);
}

#[test]
fn rejects_missing_headroom_invalid_scale_color_and_threads() {
    let file = fixture(&base(), &[mono(80, 112, 0)], false);
    for n in [0, 65] {
        assert!(decode_gain_map_with_threads(&file, n).is_err());
        assert!(decode_hdr_with_threads(&file, n).is_err());
    }
    let at = |key: &[u8; 4]| file.windows(4).position(|v| v == key).unwrap();
    let mut missing = file.clone();
    missing[at(b"cdsc")..at(b"cdsc") + 4].copy_from_slice(b"free");
    assert_eq!(decode_gain_map(&missing).unwrap().headroom, None);
    assert_eq!(
        decode_hdr(&missing).unwrap_err(),
        DecodeError::Unsupported("missing Apple HDR headroom")
    );
    let mut scale = file.clone();
    scale[at(b"irot") + 4] = 0;
    assert_eq!(
        decode_hdr(&scale).unwrap_err(),
        DecodeError::Unsupported("HDR gain map scale")
    );
    let mut color = file.clone();
    color[at(b"nclx") + 7] = 16;
    assert_eq!(
        decode_hdr(&color).unwrap_err(),
        DecodeError::Unsupported("HDR base transfer function")
    );
}

fn iso_metadata() -> Vec<u8> {
    // SDR base, 1.5 stops of alternate headroom, signed minimum,
    // distinct offsets, and a non-unit gamma. Exercise both clip limits.
    let mut fields = vec![0, 0, 0, 0, 0, 0x40];
    for (n, d) in [
        (0i32, 1u32),
        (3, 2),
        (-1, 1),
        (4, 1),
        (3, 2),
        (1, 512),
        (3, 128),
    ] {
        fields.extend(n.to_be_bytes());
        fields.extend(d.to_be_bytes());
    }
    fields
}

fn check_iso(base: &[Vec<u8>; 2], grid: bool, full: bool) {
    let scale = if full { 2 } else { 1 };
    let maps = if grid {
        vec![
            mono(64 * scale, 64 * scale, 0),
            mono(64 * scale, 64 * scale, 1),
        ]
    } else {
        vec![mono(80 * scale, 112 * scale, 0)]
    };
    let mirror = !grid;
    let layout = if full {
        IsoLayout::Full
    } else {
        IsoLayout::Half
    };
    let file = assemble(base, &maps, mirror, Some((&iso_metadata(), layout)));
    let index = ImageIndex::parse(&file).unwrap();
    assert!(!index.items().iter().any(|item| &item.kind == b"mime"));
    assert!(index.auxiliary_images(index.primary_id()).next().is_none());
    assert_iso(
        &file,
        base,
        expected_samples(grid, mirror, scale as usize),
        if grid { (160, 224) } else { (224, 160) },
        |x, y| if grid { (y, 159 - x) } else { (x, y) },
        1.5,
    );
}

fn assert_iso(
    file: &[u8],
    base: &[Vec<u8>; 2],
    (w, h, samples): (usize, usize, Vec<u8>),
    (width, height): (usize, usize),
    source: impl Fn(usize, usize) -> (usize, usize),
    gamma: f64,
) {
    assert!(decode_hdr(file).is_err());
    let headroom = 2f64.powf(1.5);
    for gain in [
        decode_iso_gain_map(file),
        decode_iso_gain_map_with_threads(file, 4),
    ] {
        let map = gain.unwrap();
        assert_eq!((map.width, map.height), (w as u32, h as u32));
        assert_eq!(map.headroom, Some(headroom as f32));
        assert_eq!(map.samples, samples);
    }
    let hdr = decode_iso_hdr(file).unwrap();
    let other = decode_iso_hdr_with_threads(file, 4).unwrap();
    for img in [&hdr, &other] {
        assert_eq!((img.width, img.height), (width as u32, height as u32));
        assert_eq!(img.headroom, headroom as f32);
        assert_eq!(img.rgb16_le.len(), width * height * 6);
    }
    assert_eq!(hdr.rgb16_le, other.rgb16_le);

    let tiles = base.each_ref().map(|f| decode(f).unwrap());
    let (mut low, mut high) = (false, false);
    for (i, pixel) in hdr.rgb16_le.chunks_exact(6).enumerate() {
        let (x, y) = (i % width, i / width);
        let (sx, sy) = source(x, y);
        let src = &tiles[usize::from(sx / 128 == sy / 96)].rgb;
        let g = interpolate(&samples, w, h, x, y, (width, height));
        let multiplier = 2f64.powf(-1. + 5. * g.powf(1. / gamma));
        for (c, word) in pixel.chunks_exact(2).enumerate() {
            let code = f64::from(src[3 * (sy % 96 * 128 + sx % 128) + c]) / 255.;
            let linear = if code <= 0.04045 {
                code / 12.92
            } else {
                ((code + 0.055) / 1.055).powf(2.4)
            };
            let value = (linear + 1. / 512.) * multiplier - 3. / 128.;
            let expected = (value / headroom * 65535.).round().clamp(0., 65535.) as u16;
            let got = u16::from_le_bytes([word[0], word[1]]);
            assert!(
                got.abs_diff(expected) <= 1,
                "at {x},{y} channel {c}: {got} vs {expected}"
            );
            if value < 0. {
                low = true;
                assert_eq!(got, 0);
            }
            if value > headroom {
                high = true;
                assert_eq!(got, 65535);
            }
        }
    }
    assert!(low && high);
}

#[test]
fn iso_only_rotated_coded_and_tiled_maps_at_both_scales() {
    let tiles = base();
    for full in [false, true] {
        for grid in [false, true] {
            check_iso(&tiles, grid, full);
        }
    }
}

#[test]
fn samsung_i420_grid_uses_only_y_at_quarter_size_and_even_aligned_height() {
    let tiles = base();
    let mut bytes: Vec<_> = (0..64 * 64).map(|i| sample(i % 64, i / 64, 0)).collect();
    // Non-neutral chroma would change RGB, but must not affect the gain.
    bytes.extend([32; 32 * 32]);
    bytes.extend([208; 32 * 32]);
    let map = PlanarImage {
        width: 64,
        height: 64,
        format: Format::I420,
        source_color: heif_pixels::ENCODE_COLOR,
        bytes,
    };
    let maps = [encode_planar(&map, EncodeMode::Lossless).unwrap()];
    let build = |base_height, fields: &[u8]| {
        assemble(
            &tiles,
            &maps,
            false,
            Some((fields, IsoLayout::Samsung { base_height })),
        )
    };
    let mut fields = iso_metadata();
    fields[41] = 2; // gamma 2/2
    for height in [160, 156] {
        let file = build(height, &fields);
        let samples = (0..56 * 40)
            .map(|i| sample(39 - i / 56, i % 56, 0))
            .collect();
        assert_iso(
            &file,
            &tiles,
            (56, 40, samples),
            (224, height as usize),
            |x, y| (223 - x, y),
            1.,
        );
    }
    let mut unrecognized = build(160, &fields);
    let at = unrecognized
        .windows(SAMSUNG.len())
        .position(|w| w == SAMSUNG)
        .unwrap();
    unrecognized[at] = b'x';
    assert!(matches!(
        decode_iso_gain_map(&unrecognized),
        Err(DecodeError::Unsupported(
            "gain map must be monochrome 8-bit"
        ))
    ));
    assert!(decode_iso_hdr(&unrecognized).is_err());
    assert!(matches!(
        decode_iso_hdr(&build(156, &iso_metadata())),
        Err(DecodeError::Unsupported("HDR gain map scale"))
    ));
}

#[test]
fn iso_never_uses_apple_xmp_and_rejects_unsupported_parameters() {
    let tiles = base();
    let maps = [mono(80, 112, 0)];
    let apple = fixture(&tiles, &maps, false);
    assert!(decode_iso_gain_map(&apple).is_err());
    assert!(decode_iso_hdr(&apple).is_err());
    let build = |params: &[u8]| assemble(&tiles, &maps, false, Some((params, IsoLayout::Half)));
    let fields = iso_metadata();
    let valid = build(&fields);
    for n in [0, 65] {
        assert!(decode_iso_gain_map_with_threads(&valid, n).is_err());
        assert!(decode_iso_hdr_with_threads(&valid, n).is_err());
    }
    // Alternate colour space, non-SDR base, zero or excessive alternate
    // headroom, gains outside the supported range and zero gamma.
    for (index, value) in [
        (5, 0),
        (9, 1),
        (17, 0),
        (17, 15),
        (25, 0xdf),
        (33, 33),
        (41, 0),
    ] {
        let mut unsupported = fields.clone();
        unsupported[index] = value;
        assert!(
            decode_iso_hdr(&build(&unsupported)).is_err(),
            "field {index}"
        );
    }
    let mut rgb = fields.clone();
    rgb[5] |= 0x80;
    rgb.extend_from_slice(&fields[22..]);
    rgb.extend_from_slice(&fields[22..]);
    let file = build(&rgb);
    let samples = decode_iso_gain_map(&file).unwrap().samples;
    assert!(decode_iso_gain_map_rgb(&valid).is_err());
    assert_eq!(
        decode_iso_gain_map_rgb(&file).unwrap().rgb,
        samples.iter().flat_map(|&s| [s; 3]).collect::<Vec<_>>()
    );
    assert_eq!(
        decode_iso_hdr(&file).unwrap().rgb16_le,
        decode_iso_hdr(&valid).unwrap().rgb16_le
    );
    for n in [0, 65] {
        assert!(decode_iso_gain_map_rgb_with_threads(&file, n).is_err());
    }
    for (at, value) in [(113, 33), (121, 0), (125, 0)] {
        let mut bad = rgb.clone();
        bad[at] = value;
        assert!(decode_iso_hdr(&build(&bad)).is_err());
    }
}

fn colour_metadata() -> Vec<u8> {
    let mut data = iso_metadata();
    data[5] |= 0x80;
    for (n, d) in [
        (-2i32, 1u32),
        (1, 1),
        (1, 1),
        (-1, 64),
        (1, 256),
        (1, 4),
        (9, 4),
        (1, 2),
        (1, 32),
        (-1, 128),
    ] {
        data.extend(n.to_be_bytes());
        data.extend(d.to_be_bytes());
    }
    data
}

fn colour_map(width: u32, height: u32, format: Format, id: usize) -> Vec<u8> {
    let n = (width * height) as usize;
    let chroma = if format == Format::I420 { n / 4 } else { n };
    let mut bytes: Vec<_> = (0..n)
        .map(|p| sample(p % width as usize, p / width as usize, id))
        .collect();
    for plane in 1..=2 {
        bytes.extend((0..chroma).map(|p| 64 + sample(plane, p, id) / 2));
    }
    let image = PlanarImage {
        width,
        height,
        format,
        source_color: heif_pixels::ENCODE_COLOR,
        bytes,
    };
    encode_planar(&image, EncodeMode::Lossless).unwrap()
}

fn assert_colour(file: &[u8], w: usize, h: usize, expected: Vec<u8>) {
    assert!(decode_iso_gain_map(file).is_err());
    let headroom = 2f64.powf(1.5);
    for map in [
        decode_iso_gain_map_rgb(file),
        decode_iso_gain_map_rgb_with_threads(file, 4),
    ] {
        let map = map.unwrap();
        assert_eq!((map.width, map.height), (w as u32, h as u32));
        assert_eq!(map.headroom, headroom as f32);
        let diff = map.rgb.iter().zip(&expected).position(|(a, b)| a != b);
        assert_eq!(map.rgb.len(), expected.len());
        if let Some(pos) = diff {
            panic!("gain at byte {pos}: {} vs {}", map.rgb[pos], expected[pos]);
        }
    }
    let base = decode(file).unwrap();
    let hdr = decode_iso_hdr(file).unwrap();
    assert_eq!((hdr.width, hdr.height), (base.width, base.height));
    assert_eq!(hdr.headroom, headroom as f32);
    let size = (base.width as usize, base.height as usize);
    assert_eq!(hdr.rgb16_le.len(), size.0 * size.1 * 6);
    assert_eq!(
        decode_iso_hdr_with_threads(file, 4).unwrap().rgb16_le,
        hdr.rgb16_le
    );
    let planes: [Vec<_>; 3] =
        std::array::from_fn(|c| expected.iter().copied().skip(c).step_by(3).collect());
    assert_ne!(planes[0], planes[1]);
    assert_ne!(planes[1], planes[2]);
    for (i, word) in hdr.rgb16_le.chunks_exact(2).enumerate() {
        let (x, y, c) = (i / 3 % size.0, i / 3 / size.0, i % 3);
        let g = interpolate(&planes[c], w, h, x, y, size);
        let s = f64::from(base.rgb[i]) / 255.;
        let v = if s <= 0.04045 {
            s / 12.92
        } else {
            ((s + 0.055) / 1.055).powf(2.4)
        };
        // A direct calculation, independent of metadata parsing and lookup tables.
        let linear = match c {
            0 => (v + 1. / 512.) * 2f64.powf(-1. + 5. * g.powf(2. / 3.)) - 3. / 128.,
            1 => (v - 1. / 64.) * 2f64.powf(-2. + 3. * g) - 1. / 256.,
            _ => (v + 1. / 32.) * 2f64.powf(0.25 + 2. * g * g) + 1. / 128.,
        };
        let want = (linear * 65535. / headroom).round().clamp(0., 65535.) as u16;
        let got = u16::from_le_bytes([word[0], word[1]]);
        assert!(
            got.abs_diff(want) <= 1,
            "at {x},{y}, channel {c}: {got} vs {want}"
        );
    }
}

#[test]
fn iso_three_curves_on_rotated_colour_maps() {
    let tiles = base();
    let fields = colour_metadata();
    let maps = [colour_map(80, 112, Format::I444, 0)];
    let file = assemble(&tiles, &maps, true, Some((&fields, IsoLayout::Half)));
    let src = decode(&maps[0]).unwrap().rgb;
    let mut expected = Vec::new();
    for y in 0..80 {
        for x in 0..112 {
            let p = 3 * (x * 80 + y);
            expected.extend_from_slice(&src[p..p + 3]);
        }
    }
    assert_colour(&file, 112, 80, expected);

    for (side, layout, w, h) in [
        (128, IsoLayout::Full, 160, 224),
        (64, IsoLayout::Half, 80, 112),
        (64, IsoLayout::Samsung { base_height: 160 }, 56, 40),
    ] {
        let quarter = h == 40;
        let maps: Vec<_> = (0..if quarter { 1 } else { 2 })
            .map(|i| colour_map(side as u32, side as u32, Format::I420, i))
            .collect();
        let file = assemble(&tiles, &maps, false, Some((&fields, layout)));
        let sources: Vec<_> = maps.iter().map(|m| decode(m).unwrap().rgb).collect();
        let mut expected = Vec::new();
        for y in 0..h {
            for x in 0..w {
                let sx = h - 1 - y;
                let tile = usize::from(!quarter && sx / side == x / side);
                let p = 3 * (x % side * side + sx % side);
                expected.extend_from_slice(&sources[tile][p..p + 3]);
            }
        }
        assert_colour(&file, w, h, expected);
    }
}

#[test]
fn fractional_colour_grid_samples_encoded_pixel_centres() {
    let tiles = base();
    let fields = colour_metadata();
    let maps = [colour_map(120, 168, Format::I444, 0)];
    let layout = IsoLayout::Fractional { alternate: None };
    let file = assemble(&tiles, &maps, true, Some((&fields, layout)));
    let src = decode(&maps[0]).unwrap().rgb;
    let mut expected = Vec::new();
    for y in 0..120 {
        for x in 0..168 {
            let p = 3 * (x * 120 + y);
            expected.extend_from_slice(&src[p..p + 3]);
        }
    }
    assert_colour(&file, 168, 120, expected);
    // Forgetting the rotation makes the map non-proportional.
    let mut bad = file;
    let rotation = bad.windows(4).position(|w| w == b"irot").unwrap();
    bad[rotation + 4] = 0;
    assert!(decode_iso_hdr(&bad).is_err());
}

#[test]
fn reverse_pq_in_alternate_primaries_preserves_signed_intermediates() {
    check_reverse_pq(false);
}

#[test]
fn reverse_pq_fractional_unit_gamma_matches_direct_formula() {
    // This layout also exercises SIMD on supported hosts. The direct
    // computation below does not use factor tables or integer weights.
    check_reverse_pq(true);
}

fn check_reverse_pq(unit_gamma: bool) {
    use heif_heic::{HdrPrimaries, IsoHdrOptions, decode_iso_hdr_with_options};
    let tiles = base();
    let maps = [colour_map(120, 168, Format::I444, 0)];
    let mut fields = colour_metadata();
    fields[5] = 0x80; // Three curves in the alternate rendition's colour space.
    fields[9] = 2;
    fields[17] = 0;
    if unit_gamma {
        for c in 0..3 {
            let start = 22 + c * 40 + 16;
            fields[start..start + 8].copy_from_slice(&[0, 0, 0, 1, 0, 0, 0, 1]);
        }
    }
    let build = |alternate| {
        let layout = IsoLayout::Fractional { alternate };
        let mut file = assemble(&tiles, &maps, true, Some((&fields, layout)));
        let base = file.windows(4).position(|s| s == b"nclx").unwrap();
        file[base + 5] = 9; // BT.2020
        file[base + 7] = 16; // PQ
        file
    };
    let cinema = build(Some(11));
    let alt = ImageIndex::parse(&cinema)
        .unwrap()
        .iso_gain_map()
        .unwrap()
        .unwrap();
    assert!(HdrPrimaries::from_tmap(&alt).is_err());
    assert_eq!(
        heif_heic::RgbPrimaries::from_tmap(&alt).unwrap(),
        heif_heic::RgbPrimaries::DCI_P3
    );
    let rendered = decode_iso_hdr(&cinema).unwrap();
    let p3 = decode_iso_hdr(&build(Some(12))).unwrap();
    assert!(rendered.rgb16_le != p3.rgb16_le);
    for missing in [None, Some(2), Some(10)] {
        let file = build(missing);
        assert!(decode_iso_gain_map_rgb(&file).is_ok());
        assert!(decode_iso_hdr(&file).is_err());
    }
    let file = build(Some(1));
    let index = ImageIndex::parse(&file).unwrap();
    let item = index.iso_gain_map().unwrap().unwrap();
    assert_eq!(HdrPrimaries::from_tmap(&item).unwrap(), HdrPrimaries::Srgb);
    let map = decode_iso_gain_map_rgb(&file).unwrap();
    assert_eq!((map.width, map.height, map.headroom), (168, 120, 1.));
    let planes: [Vec<_>; 3] =
        std::array::from_fn(|i| map.rgb.iter().skip(i).step_by(3).copied().collect());
    let decoded = tiles.each_ref().map(|tile| decode(tile).unwrap());
    let pq = |code: u8| {
        let p = (f64::from(code) / 255.).powf(1. / 78.84375);
        let t = (p - 0.8359375).max(0.) / (18.8515625 - 18.6875 * p);
        t.powf(1. / 0.1593017578125) * 10000. / 203.
    };
    // D65 BT.2020 -> linear sRGB, gain in sRGB, then back to BT.2020.
    let mut negative = false;
    for (stops, weight, headroom) in [(None, -1., 1.), (Some(1.), -0.5, 2.), (Some(3.), 0., 4.)] {
        let render = |threads| {
            decode_iso_hdr_with_options(
                &file,
                IsoHdrOptions {
                    display_headroom_stops: stops,
                    threads,
                    ..Default::default()
                },
            )
            .unwrap()
        };
        let out = render(1);
        assert_eq!(out.rgb16_le, render(4).rgb16_le);
        assert_eq!(
            (out.width, out.height, out.headroom),
            (224, 160, headroom as f32)
        );
        for (p, pixel) in out.rgb16_le.chunks_exact(6).enumerate() {
            let (x, y) = (p % 224, p / 224);
            let src = &decoded[usize::from(x / 128 == y / 96)].rgb;
            let offset = 3 * (y % 96 * 128 + x % 128);
            let [r, g, b] = std::array::from_fn(|i| pq(src[offset + i]));
            let expected = if weight == 0. {
                // Do not retain the difference of the asymmetric offsets.
                [r, g, b]
            } else {
                let red = 1.6604910021 * r - 0.5876411388 * g - 0.0728498633 * b;
                let green = -0.1245504745 * r + 1.1328998971 * g - 0.0083494226 * b;
                let blue = -0.0181507634 * r - 0.1005788980 * g + 1.1187296614 * b;
                negative |= red.min(green).min(blue) < 0.;
                let [u, v, w] =
                    std::array::from_fn(|c| interpolate(&planes[c], 168, 120, x, y, (224, 160)));
                let u = if unit_gamma { u } else { u.powf(2. / 3.) };
                let w = if unit_gamma { w } else { w * w };
                let r = (red + 1. / 512.) * 2f64.powf(weight * (-1. + 5. * u)) - 3. / 128.;
                let g = (green - 1. / 64.) * 2f64.powf(weight * (-2. + 3. * v)) - 1. / 256.;
                let b = (blue + 1. / 32.) * 2f64.powf(weight * (0.25 + 2. * w)) + 1. / 128.;
                [
                    0.6274038959 * r + 0.3292830384 * g + 0.0433130657 * b,
                    0.0690972894 * r + 0.9195403951 * g + 0.0113623156 * b,
                    0.0163914389 * r + 0.0880133079 * g + 0.8955952532 * b,
                ]
            };
            for (word, value) in pixel.chunks_exact(2).zip(expected) {
                let want = (value * 65535. / headroom).round() as u16;
                let got = u16::from_le_bytes([word[0], word[1]]);
                assert!(
                    got.abs_diff(want) <= 1,
                    "{x},{y} weight {weight}: {got} vs {want}"
                );
            }
        }
    }
    assert!(negative);
}

// Non-neutral chroma makes the HLG OOTF sensitive to all three channels.
// The grid declares the transfer and primaries. Its YCbCr matrix and
// range are the same as in the independently decoded coded tiles.
fn ten_bit_base(format: Format) -> [Vec<u8>; 2] {
    std::array::from_fn(|i| {
        let n = 128 * 96;
        let chroma = if format == Format::I420p10 { n / 4 } else { n };
        let luma = (0..n).map(|p| (p * 37 + i * 161) % 1024);
        let uv = (0..2 * chroma).map(|p| 416 + (p * 19 + i * 53) % 193);
        let input = PlanarImage {
            width: 128,
            height: 96,
            format,
            source_color: heif_pixels::ENCODE_COLOR,
            bytes: luma
                .chain(uv)
                .flat_map(|v| (v as u16).to_le_bytes())
                .collect(),
        };
        encode_planar(&input, EncodeMode::Lossless).unwrap()
    })
}

fn linear_ten_bit(pixel: &[u8], transfer: u8) -> [f64; 3] {
    let code = std::array::from_fn(|c| {
        let n = u16::from_le_bytes([pixel[2 * c], pixel[2 * c + 1]]);
        assert!(n < 1024);
        f64::from(n) / 1023.
    });
    if transfer == 16 {
        return code.map(|v| {
            let p = v.powf(1. / 78.84375);
            let t = (p - 0.8359375).max(0.) / (18.8515625 - 18.6875 * p);
            t.powf(1. / 0.1593017578125) * 10000. / 203.
        });
    }
    assert_eq!(transfer, 18);
    // BT.2100 HLG inverse OETF followed by the 1000-nit display OOTF.
    let scene = code.map(|v| {
        if v <= 0.5 {
            v * v / 3.
        } else {
            (((v - 0.55991073) / 0.17883277).exp() + 0.28466892) / 12.
        }
    });
    let [r, g, b] = scene;
    let y = 0.2627 * r + 0.6780 * g + 0.0593 * b;
    scene.map(|v| v * y.powf(0.2) * 1000. / 203.)
}

fn check_reverse_ten_bit(transfer: u8, rotate: bool) {
    use heif_heic::{
        IsoHdrOptions, WideFormat, decode_iso_hdr_with_options, decode_wide,
        decode_wide_with_threads,
    };
    let (tiles, maps, width, height) = if rotate {
        (
            ten_bit_base(Format::I420p10),
            vec![
                colour_map(64, 64, Format::I420, 0),
                colour_map(64, 64, Format::I420, 1),
            ],
            160,
            224,
        )
    } else {
        (
            ten_bit_base(Format::I444p10),
            vec![colour_map(80, 112, Format::I444, 0)],
            224,
            160,
        )
    };
    let mut fields = colour_metadata();
    fields[9] = 2;
    fields[17] = 0;
    let mut file = assemble(&tiles, &maps, false, Some((&fields, IsoLayout::Half)));
    let nclx = file.windows(4).position(|w| w == b"nclx").unwrap();
    file[nclx + 5] = 9;
    file[nclx + 7] = transfer;
    let layout = WideFormat::RgbLe;
    let wide = decode_wide_with_threads(&file, layout, 4).unwrap();
    assert_eq!(
        (wide.width, wide.height, wide.bit_depth),
        (width as u32, height as u32, 10)
    );
    assert_eq!(wide.bytes, decode_wide(&file, layout).unwrap().bytes);
    assert_eq!(wide.bytes.len(), 6 * width * height);
    assert_eq!(wide.source_color.transfer, u16::from(transfer));
    let sources = tiles.each_ref().map(|t| decode_wide(t, layout).unwrap());
    let mut linear = Vec::with_capacity(width * height);
    for (p, pixel) in wide.bytes.chunks_exact(6).enumerate() {
        let (x, y) = (p % width, p / width);
        let (sx, sy) = if rotate { (y, 159 - x) } else { (x, y) };
        let src = &sources[usize::from(sx / 128 == sy / 96)].bytes;
        let off = 6 * (sy % 96 * 128 + sx % 128);
        assert_eq!(pixel, &src[off..off + 6], "wide pixel {x},{y}");
        linear.push(linear_ten_bit(pixel, transfer));
    }
    let map = decode_iso_gain_map_rgb(&file).unwrap();
    assert_eq!(
        (map.width, map.height, map.headroom),
        (width as u32 / 2, height as u32 / 2, 1.)
    );
    let planes: [Vec<_>; 3] =
        std::array::from_fn(|c| map.rgb.iter().skip(c).step_by(3).copied().collect());
    for (stops, weight, headroom) in [(None, -1., 1.), (Some(1.), -0.5, 2.), (Some(2.), 0., 4.)] {
        let render = |threads| {
            decode_iso_hdr_with_options(
                &file,
                IsoHdrOptions {
                    threads,
                    display_headroom_stops: stops,
                    ..Default::default()
                },
            )
            .unwrap()
        };
        let out = render(1);
        assert_eq!(out.rgb16_le, render(4).rgb16_le);
        assert_eq!(
            (out.width, out.height, out.headroom),
            (wide.width, wide.height, headroom as f32)
        );
        assert_eq!(out.rgb16_le.len(), wide.bytes.len());
        for (p, pixel) in out.rgb16_le.chunks_exact(6).enumerate() {
            let (x, y) = (p % width, p / width);
            for (c, word) in pixel.chunks_exact(2).enumerate() {
                let g = interpolate(&planes[c], width / 2, height / 2, x, y, (width, height));
                let (gain, before, after) = match c {
                    0 => (-1. + 5. * g.powf(2. / 3.), 1. / 512., 3. / 128.),
                    1 => (-2. + 3. * g, -1. / 64., 1. / 256.),
                    _ => (0.25 + 2. * g * g, 1. / 32., -1. / 128.),
                };
                let value = if weight == 0. {
                    linear[p][c]
                } else {
                    (linear[p][c] + before) * 2f64.powf(gain * weight) - after
                };
                let want = (value * 65535. / headroom).round() as u16;
                let got = u16::from_le_bytes([word[0], word[1]]);
                assert!(
                    got.abs_diff(want) <= 1,
                    "{x},{y} channel {c} weight {weight}: {got} vs {want}"
                );
            }
        }
    }
}

#[test]
fn reverse_ten_bit_pq_preserves_precision_and_rotation() {
    for rotate in [false, true] {
        check_reverse_ten_bit(16, rotate);
    }
}

#[test]
fn reverse_ten_bit_hlg_uses_scene_luminance_before_gain() {
    for rotate in [false, true] {
        check_reverse_ten_bit(18, rotate);
    }
}

#[test]
fn reverse_ten_bit_rejects_unsupported_transfers_and_hlg_primaries() {
    let tiles = ten_bit_base(Format::I420p10);
    let maps = [colour_map(80, 112, Format::I444, 0)];
    let mut fields = colour_metadata();
    fields[9] = 2;
    fields[17] = 0;
    let mut file = assemble(&tiles, &maps, false, Some((&fields, IsoLayout::Half)));
    let nclx = file.windows(4).position(|w| w == b"nclx").unwrap();
    for (primaries, transfer) in [(1, 13), (1, 18), (12, 18), (9, 2), (9, 99)] {
        file[nclx + 5] = primaries;
        file[nclx + 7] = transfer;
        assert!(
            matches!(decode_iso_hdr(&file), Err(DecodeError::Unsupported(_))),
            "primaries {primaries}, transfer {transfer}"
        );
    }
}

// Shared transfer tables do not imply a scalar map. Force the same three
// curves on non-neutral chroma and check pair boundaries (including the
// first and last pixel of every strip) against a direct f64 calculation.
#[test]
fn paired_half_scale_preserves_colour_and_saturation() {
    let tiles = base();
    let maps = [
        colour_map(64, 64, Format::I420, 0),
        colour_map(64, 64, Format::I420, 1),
    ];
    for max in [2i32, 4] {
        let mut fields = vec![0, 0, 0, 0, 0, 0xc0];
        let mut fraction = |n: i32| {
            fields.extend(n.to_be_bytes());
            fields.extend(1u32.to_be_bytes());
        };
        fraction(0);
        fraction(2);
        for _ in 0..3 {
            for n in [0, max, 1, 0, 0] {
                fraction(n);
            }
        }
        let file = assemble(&tiles, &maps, false, Some((&fields, IsoLayout::Half)));
        let map = decode_iso_gain_map_rgb(&file).unwrap();
        let base = decode(&file).unwrap();
        let hdr = decode_iso_hdr_with_threads(&file, 4).unwrap();
        let mut clipped = false;
        let size = (base.width as usize, base.height as usize);
        for channel in 0..3 {
            let plane: Vec<_> = map.rgb.iter().copied().skip(channel).step_by(3).collect();
            for (p, rgb) in base.rgb.chunks_exact(3).enumerate() {
                let g = interpolate(
                    &plane,
                    map.width as usize,
                    map.height as usize,
                    p % size.0,
                    p / size.0,
                    size,
                );
                let s = f64::from(rgb[channel]) / 255.;
                let linear = if s <= 0.04045 {
                    s / 12.92
                } else {
                    ((s + 0.055) / 1.055).powf(2.4)
                };
                let value = linear * 2f64.powf(g * f64::from(max));
                clipped |= value > 4.;
                let expected = (value * (65535. / 4.)).round() as u16;
                let offset = 6 * p + 2 * channel;
                let result =
                    u16::from_le_bytes(hdr.rgb16_le[offset..offset + 2].try_into().unwrap());
                assert!(
                    result.abs_diff(expected) <= 1,
                    "pixel {p}, channel {channel}, max {max}"
                );
            }
        }
        assert_eq!(clipped, max > 2);
    }
}

#[path = "hdr/display.rs"]
mod display;

#[test]
fn reverse_ten_bit_applies_one_curve_to_all_base_channels() {
    use heif_heic::{WideFormat, decode_wide};
    let tiles = ten_bit_base(Format::I420p10);
    let maps = [mono(80, 112, 0)];
    let mut fields = iso_metadata();
    fields[9] = 2;
    fields[17] = 0;
    let mut file = assemble(&tiles, &maps, true, Some((&fields, IsoLayout::Half)));
    let nclx = file.windows(4).position(|v| v == b"nclx").unwrap();
    file[nclx + 5] = 9;
    for transfer in [16, 18] {
        file[nclx + 7] = transfer;
        let base = decode_wide(&file, WideFormat::RgbLe).unwrap();
        let map = decode_iso_gain_map(&file).unwrap();
        let out = decode_iso_hdr_with_threads(&file, 4).unwrap();
        assert_eq!((map.width, map.height), (112, 80));
        assert_eq!((out.width, out.height, out.headroom), (224, 160, 1.));
        assert_eq!(out.rgb16_le, decode_iso_hdr(&file).unwrap().rgb16_le);
        for (p, pixel) in out.rgb16_le.chunks_exact(6).enumerate() {
            let rgb = linear_ten_bit(&base.bytes[p * 6..][..6], transfer);
            let g = interpolate(&map.samples, 112, 80, p % 224, p / 224, (224, 160));
            let factor = 2f64.powf(1. - 5. * g.powf(2. / 3.));
            for (v, word) in rgb.into_iter().zip(pixel.chunks_exact(2)) {
                let expect = (((v + 1. / 512.) * factor - 3. / 128.) * 65535.).round() as u16;
                assert!(u16::from_le_bytes([word[0], word[1]]).abs_diff(expect) <= 1);
            }
        }
    }
}
