// SPDX-License-Identifier: LGPL-3.0-or-later
//! Compare cropped, independently rotated PQ and gain tiles to lossless
//! encodes of the same display rasters. No Rust transform generates the oracle.
use super::*;
use heif_avif::{
    AvifTileTransforms::Stored, decode_iso_hdr_rgba_libavif as render,
    decode_iso_hdr_rgba_libavif_with_tiles as render_tiles,
};

fn encode(w: usize, h: usize, format: Format, bytes: Vec<u8>) -> Vec<u8> {
    encode_planar(
        &PlanarImage {
            width: w as u32,
            height: h as u32,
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
}

fn base(stored: bool) -> Vec<u8> {
    let (w, h) = if stored { (70, 66) } else { (128, 128) };
    let mut bytes = Vec::new();
    for c in 0..3 {
        for i in 0..w * h {
            let (x, y) = (i % w, i / w);
            // Rotate counter-clockwise, crop to a centred 64x64, then mirror X.
            let (x, y) = if stored {
                (x, y)
            } else {
                (66 - y % 64, 64 - x % 64)
            };
            let v = match c {
                0 => 111 + (x * 19 + y * 37) % 450,
                1 => 431 + (x * 11 + y * 5) % 163,
                _ => 454 + (x * 3 + y * 13) % 115,
            };
            bytes.extend((v as u16).to_le_bytes());
        }
    }
    encode(w, h, Format::I444p10, bytes)
}

fn gain(stored: bool) -> Vec<u8> {
    let (w, h) = if stored { (68, 68) } else { (96, 64) };
    let mut bytes = Vec::new();
    for c in 0..3 {
        let d = if c == 0 { 1 } else { 2 };
        for i in 0..(w / d) * (h / d) {
            let (x, y) = (i % (w / d), i / (w / d));
            // Centred crop then a clockwise rotation, on each native plane.
            let (x, y) = if stored {
                (x, y)
            } else {
                (2 / d + y, 66 / d - 1 - x % (64 / d))
            };
            bytes.push(((c * 59 + 19 * x + 31 * y) % 256) as u8);
        }
    }
    encode(w, h, Format::I420, bytes)
}

#[derive(Clone, Copy, PartialEq)]
enum Properties {
    Display,
    Unaligned,
    Stored,
}

fn coverage(stored: bool) -> Vec<u8> {
    let n = if stored { 68 } else { 128 };
    let mask = (0..n * n)
        .flat_map(|i| {
            let (x, y) = (i % n, i / n);
            let (x, y) = if stored {
                (x, y)
            } else {
                (65 - x % 64, 2 + y % 64)
            };
            (((x * 31 + y * 47) % 1024) as u16).to_le_bytes()
        })
        .collect();
    encode(n, n, Format::I400p10, mask)
}

fn fixture(files: &[Vec<u8>; 6], layout: u8, prem: bool, props: Properties) -> Vec<u8> {
    let [raw, flat, raw_map, flat_map, alpha, alpha_tile] =
        files.each_ref().map(|v| PrimaryItem::parse(v).unwrap());
    let meta = IsoGainMapMetadata {
        channels: 3,
        use_base_colour_space: true,
        base_hdr_headroom: 3.,
        alternate_hdr_headroom: 0.,
        gain_map_min: [-0.25, 0., 0.25],
        gain_map_max: [1., 1.5, 2.],
        gamma: [0.5, 1., 2.],
        base_offset: [0.; 3],
        alternate_offset: [0.; 3],
    }
    .to_tmap()
    .unwrap();
    let ispe = |w, h| atom(b"ispe", &[&[0; 4], &[0, 0, 0, w, 0, 0, 0, h]]);
    let config = |i: &PrimaryItem<'_>| atom(b"av1C", &[i.av1_config.unwrap()]);
    let crop = |dx: i32| {
        atom(
            b"clap",
            &[&[64i32, 1, 64, 1, dx, 1, 0, 1]
                .into_iter()
                .flat_map(i32::to_be_bytes)
                .collect::<Vec<_>>()],
        )
    };
    let ipco = atom(
        b"ipco",
        &[
            &ispe(128, 128),
            &ispe(96, 64),
            &ispe(70, 66),
            &ispe(68, 68),
            &config(&raw),
            &config(&flat),
            &config(&raw_map),
            &config(&flat_map),
            &config(&alpha),
            &atom(b"colr", &[b"nclx\0\x02\0\x10\0\x02\x80"]),
            &atom(b"colr", &[b"nclx\0\x02\0\x02\0\x02\x80"]),
            &atom(b"pixi", &[&[0; 4], &[3, 10, 10, 10]]),
            &atom(b"pixi", &[&[0; 4], &[3, 8, 8, 8]]),
            &atom(b"pixi", &[&[0; 4], &[1, 10]]),
            &atom(
                b"auxC",
                &[b"\0\0\0\0urn:mpeg:mpegB:cicp:systems:auxiliary:alpha\0"],
            ),
            &atom(b"irot", &[&[1]]),
            &crop(0),
            &atom(b"imir", &[&[1]]),
            &atom(b"irot", &[&[3]]),
            &crop(-1),
            &config(&alpha_tile),
        ],
    );
    let mut items: Vec<Item> = vec![
        (b"av01", &flat.data, &[1, 0x86, 10, 12]),
        (b"av01", &flat_map.data, &[2, 0x88, 11, 13]),
        (b"tmap", &meta, &[1, 11, 13]),
        (b"av01", &alpha.data, &[1, 0x89, 14, 0x8f]),
    ];
    let mut refs = atom(b"dimg", &[&[0, 3, 0, 2, 0, 1, 0, 2]]);
    refs.extend(atom(b"auxl", &[&[0, 4, 0, 1, 0, 1]]));
    if prem {
        refs.extend(atom(b"prem", &[&[0, 1, 0, 1, 0, 4]]));
    }
    if layout & 1 != 0 {
        items[0] = (b"grid", &[0, 0, 1, 1, 0, 128, 0, 128], &[1, 10, 12]);
        for _ in 0..4 {
            let fields: &[u8] = if props == Properties::Stored {
                &[3, 0x85, 12]
            } else {
                &[3, 0x85, 12, 0x90, 0x91, 0x92]
            };
            items.push((b"av01", &raw.data, fields));
        }
        refs.extend(atom(b"dimg", &[&[0, 1, 0, 4, 0, 5, 0, 6, 0, 7, 0, 8]]));
    }
    let gain_props: &[u8] = match props {
        Properties::Stored => &[4, 0x87, 13],
        Properties::Display => &[4, 0x87, 13, 0x91, 0x93],
        Properties::Unaligned => &[4, 0x87, 13, 0x94, 0x93],
    };
    if layout & 2 != 0 {
        let id = items.len() as u8 + 1;
        items[1] = (b"grid", &[0, 0, 0, 1, 0, 96, 0, 64], &[2, 11, 13]);
        for _ in 0..2 {
            items.push((b"av01", &raw_map.data, gain_props));
        }
        refs.extend(atom(b"dimg", &[&[0, 2, 0, 2, 0, id, 0, id + 1]]));
    }
    if layout & 4 != 0 {
        let id = items.len() as u8 + 1;
        items[3] = (b"grid", &[0, 0, 1, 1, 0, 128, 0, 128], &[1, 14, 0x8f]);
        let fields: &[u8] = if props == Properties::Stored {
            &[4, 0x95, 14]
        } else {
            &[4, 0x95, 14, 0x91, 0x92]
        };
        for _ in 0..4 {
            items.push((b"av01", &alpha_tile.data, fields));
        }
        refs.extend(atom(
            b"dimg",
            &[&[0, 4, 0, 4, 0, id, 0, id + 1, 0, id + 2, 0, id + 3]],
        ));
    }
    let order: Vec<_> = [0, items.len() as u32 + 1, 2, 3, 1]
        .into_iter()
        .flat_map(u32::to_be_bytes)
        .collect();
    let groups = atom(b"grpl", &[&atom(b"altr", &[&order])]);
    alpha::assemble_with_groups(&items, &ipco, &refs, &groups)
}

#[test]
fn libavif_profile_transforms_before_yuv_scaling_and_pq_composition() {
    let files = [
        base(true),
        base(false),
        gain(true),
        gain(false),
        coverage(false),
        coverage(true),
    ];
    let output = std::env::var_os("HEIF_P20_PQ_OUTPUT").map(std::path::PathBuf::from);
    for prem in [false, true] {
        let flat = fixture(&files, 0, prem, Properties::Display);
        let tag = if prem { "prem" } else { "straight" };
        for stops in [0., 1., 3.] {
            let expected = render(&flat, 1, stops).unwrap();
            assert_eq!((expected.width, expected.height), (128, 128));
            if let Some(dir) = &output {
                std::fs::write(
                    dir.join(format!("{tag}-{stops}.rgba16")),
                    &expected.rgba16_le,
                )
                .unwrap();
                if stops == 0. {
                    std::fs::write(dir.join(format!("{tag}-0.avif")), &flat).unwrap();
                }
            }
            for layout in 1..=7 {
                let grid = fixture(&files, layout, prem, Properties::Display);
                let control = fixture(&files, layout, prem, Properties::Stored);
                let stored = render(&control, 1, stops).unwrap();
                for threads in [1, 4] {
                    let out = render(&grid, threads, stops).unwrap();
                    assert!(
                        out.rgba16_le == expected.rgba16_le,
                        "layout={layout} prem={prem} stops={stops} threads={threads}"
                    );
                    let raw = render_tiles(&grid, threads, stops, Stored).unwrap();
                    assert!(
                        raw.rgba16_le == stored.rgba16_le,
                        "stored {layout} {prem} {stops} {threads}"
                    );
                }
                if let Some(dir) = &output {
                    let name = format!("{tag}-{layout}");
                    std::fs::write(dir.join(format!("{name}-{stops}.rgba16")), stored.rgba16_le)
                        .unwrap();
                    if stops == 0. {
                        std::fs::write(dir.join(format!("{name}.avif")), grid).unwrap();
                        std::fs::write(dir.join(format!("{name}-stored.avif")), control).unwrap();
                    }
                }
            }
        }
        // A non-aligned aperture would promote the gain tile to 444.
        assert!(matches!(
            render(&fixture(&files, 2, prem, Properties::Unaligned), 4, 1.),
            Err(DecodeError::Unsupported(_))
        ));
    }
}
