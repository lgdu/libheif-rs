// SPDX-License-Identifier: LGPL-3.0-or-later
#![cfg(feature = "encode")]
use heif_core::PrimaryItem;
use heif_heic::{Image, decode, decode_item, decode_with_threads, encode};

// The hidden images have IDs 1..4, deliberately different from their dimg order.
const PRIMARY: u32 = 5;
const ORDER: [u8; 4] = [3, 1, 4, 2];

fn tiles() -> [Vec<u8>; 4] {
    std::array::from_fn(|i| {
        let mut rgb = Vec::new();
        for y in 0..64 {
            for x in 0..64 {
                rgb.extend([x * 3, y * 3, i as u8 * 72]);
            }
        }
        encode(&rgb, 64, 64, 90).unwrap()
    })
}

fn atom(kind: &[u8; 4], parts: &[&[u8]]) -> Vec<u8> {
    let len = parts.iter().map(|x| x.len()).sum::<usize>() + 8;
    let mut b = (len as u32).to_be_bytes().to_vec();
    b.extend(kind);
    for part in parts {
        b.extend_from_slice(part);
    }
    b
}

fn grid(tiles: &[Vec<u8>; 4], w: u8, h: u8, transforms: &[(&[u8; 4], u8)]) -> Vec<u8> {
    // iloc version 1, all offsets relative to idat. Place the grid descriptor
    // before the coded pictures, so the canvas requires no offset patching.
    let mut idat = vec![0, 0, 1, 1, 0, w, 0, h];
    let mut iloc = vec![1, 0, 0, 0, 0x44, 0, 0, 5];
    let mut iinf = vec![0, 0, 0, 0, 0, 5];
    let mut ipma = vec![0, 0, 0, 0, 0, 0, 0, 5];
    let ispe = |w, h| atom(b"ispe", &[&[0; 4], &[0, 0, 0, w, 0, 0, 0, h]]);
    let mut ipco = ispe(64, 64);
    for (i, file) in tiles.iter().enumerate() {
        let item = PrimaryItem::parse(file).unwrap();
        let id = i as u8 + 1;
        iinf.extend(atom(b"infe", &[&[2, 0, 0, 1, 0, id, 0, 0], b"hvc1\0"]));
        iloc.extend([0, id, 0, 1, 0, 0, 0, 1]);
        iloc.extend((idat.len() as u32).to_be_bytes());
        iloc.extend((item.data.len() as u32).to_be_bytes());
        idat.extend_from_slice(&item.data);
        ipco.extend(atom(b"hvcC", &[item.hevc_config.unwrap()]));
        ipma.extend([0, id, 2, 1, 0x80 | (id + 1)]);
    }
    iinf.extend(atom(b"infe", &[&[2, 0, 0, 0, 0, 5, 0, 0], b"grid\0"]));
    iloc.extend([0, 5, 0, 1, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 8]);
    ipco.extend(ispe(w, h));
    ipma.extend([0, 5, 1 + transforms.len() as u8, 6]);
    for (i, &(kind, value)) in transforms.iter().enumerate() {
        ipco.extend(atom(kind, &[&[value]]));
        ipma.push(0x80 | (7 + i as u8));
    }
    let mut refs = vec![0, 5, 0, 4];
    for id in ORDER {
        refs.extend([0, id]);
    }
    let meta = atom(
        b"meta",
        &[
            &[0; 4],
            &atom(b"hdlr", &[&[0; 8], b"pict", &[0; 13]]),
            &atom(b"pitm", &[&[0, 0, 0, 0, 0, 5]]),
            &atom(b"iloc", &[&iloc]),
            &atom(b"iinf", &[&iinf]),
            &atom(b"iref", &[&[0; 4], &atom(b"dimg", &[&refs])]),
            &atom(
                b"iprp",
                &[&atom(b"ipco", &[&ipco]), &atom(b"ipma", &[&ipma])],
            ),
            &atom(b"idat", &[&idat]),
        ],
    );
    [atom(b"ftyp", &[b"heic\0\0\0\0mif1heic"]), meta].concat()
}

// Use the decoded single images as the oracle for lossy pixel values. Map
// destination pixels back to their tile independently of the grid renderer.
fn check(
    image: Image,
    tiles: &[Image; 4],
    w: u32,
    h: u32,
    source: impl Fn(usize, usize) -> (usize, usize),
) {
    assert_eq!((image.width, image.height), (w, h));
    assert_eq!(image.rgb.len(), (3 * w * h) as usize);
    assert_eq!(image.source_color, tiles[0].source_color);
    for (i, pixel) in image.rgb.chunks_exact(3).enumerate() {
        let (x, y) = source(i % w as usize, i / w as usize);
        let id = ORDER[(y / 64) * 2 + x / 64];
        let offset = 3 * ((y % 64) * 64 + x % 64);
        assert_eq!(
            pixel,
            &tiles[id as usize - 1].rgb[offset..offset + 3],
            "at {x},{y}"
        );
    }
}

#[test]
fn grid_crops_partial_edges_in_reference_order() {
    let files = tiles();
    let images = files.each_ref().map(|f| decode(f).unwrap());
    let file = grid(&files, 113, 95, &[]);
    for image in [
        decode(&file),
        decode_with_threads(&file, 4),
        decode_item(&file, PRIMARY),
    ] {
        check(image.unwrap(), &images, 113, 95, |x, y| (x, y));
    }
    assert!(decode_item(&file, 999).is_err());
    assert!(decode_with_threads(&file, 0).is_err());
    assert!(decode_with_threads(&file, 65).is_err());
}

#[test]
fn grid_applies_transforms_to_the_visible_canvas_in_association_order() {
    let files = tiles();
    let images = files.each_ref().map(|f| decode(f).unwrap());
    let render = |ops: &[(&[u8; 4], u8)]| {
        let file = grid(&files, 114, 94, ops);
        let parallel = decode_with_threads(&file, 3).unwrap();
        assert_eq!(decode(&file).unwrap().rgb, parallel.rgb);
        parallel
    };
    let clockwise = (b"irot", 3);
    // The second tile row ends after a 16-row RGB strip. The first
    // exercises full 32-row strips, and the cases below cover a short tail.
    let cropped = grid(&files, 114, 80, &[clockwise]);
    let rotated = decode_with_threads(&cropped, 4).unwrap();
    check(rotated, &images, 80, 114, |x, y| (y, 79 - x));
    let horizontal = (b"imir", 1);
    check(render(&[clockwise]), &images, 94, 114, |x, y| (y, 93 - x));
    check(render(&[(b"irot", 1)]), &images, 94, 114, |x, y| {
        (113 - y, x)
    });
    check(render(&[(b"irot", 2)]), &images, 114, 94, |x, y| {
        (113 - x, 93 - y)
    });
    check(render(&[(b"imir", 0)]), &images, 114, 94, |x, y| {
        (x, 93 - y)
    });
    check(render(&[horizontal]), &images, 114, 94, |x, y| (113 - x, y));
    check(
        render(&[clockwise, horizontal]),
        &images,
        94,
        114,
        |x, y| (y, x),
    );
    check(
        render(&[horizontal, clockwise]),
        &images,
        94,
        114,
        |x, y| (113 - y, 93 - x),
    );
}

#[test]
fn grid_rejects_a_broken_last_tile_even_with_parallel_workers() {
    let files = tiles();
    let mut file = grid(&files, 113, 95, &[]);
    let last = PrimaryItem::parse(&files[ORDER[3] as usize - 1]).unwrap();
    let offset = file
        .windows(last.data.len())
        .position(|s| s == last.data.as_ref())
        .unwrap();
    file[offset..offset + 4].fill(0xff); // impossible length-prefixed NAL
    assert!(decode(&file).is_err());
    assert!(decode_with_threads(&file, 4).is_err());
    assert!(decode_item(&file, PRIMARY).is_err());
}

#[test]
fn grid_preserves_ten_bit_conversion_and_rejects_mixed_sampling() {
    use heif_heic::{EncodeMode, Format, PlanarImage, encode_planar};
    let mut previous = None;
    for (format, rows) in [(Format::I420p10, 96), (Format::I422p10, 128)] {
        let image = PlanarImage {
            width: 64,
            height: 64,
            format,
            source_color: heif_pixels::ENCODE_COLOR,
            bytes: (0u32..64 * rows)
                .flat_map(|n| ((n * 71 % 1024) as u16).to_le_bytes())
                .collect(),
        };
        let coded = encode_planar(&image, EncodeMode::Lossless).unwrap();
        let mut files = std::array::from_fn(|_| coded.clone());
        let images = files.each_ref().map(|f| decode(f).unwrap());
        let file = grid(&files, 113, 95, &[]);
        for image in [decode(&file), decode_with_threads(&file, 4)] {
            check(image.unwrap(), &images, 113, 95, |x, y| (x, y));
        }
        if let Some(other) = previous.replace(coded) {
            files[1] = other;
            let mixed = grid(&files, 113, 95, &[]);
            assert!(decode(&mixed).is_err());
            assert!(decode_with_threads(&mixed, 4).is_err());
        }
    }
}

#[test]
fn wide_grid_preserves_words_across_orientation_and_clipped_edges() {
    use heif_heic::{WideFormat, decode_wide, decode_wide_with_threads};
    let files = tiles();
    let file = grid(&files, 113, 95, &[(b"imir", 1), (b"irot", 3)]);
    for layout in [
        WideFormat::RgbLe,
        WideFormat::RgbBe,
        WideFormat::RgbaLe,
        WideFormat::RgbaBe,
    ] {
        let sources = files
            .each_ref()
            .map(|tile| decode_wide(tile, layout).unwrap());
        let out = decode_wide_with_threads(&file, layout, 4).unwrap();
        assert_eq!((out.width, out.height, out.bit_depth), (95, 113, 10));
        assert_eq!(out.bytes, decode_wide(&file, layout).unwrap().bytes);
        let step = layout.bytes_per_pixel();
        assert_eq!(out.bytes.len(), 95 * 113 * step);
        for (p, pixel) in out.bytes.chunks_exact(step).enumerate() {
            let (x, y) = (112 - p / 95, 94 - p % 95);
            let tile = ORDER[2 * (y / 64) + x / 64] as usize - 1;
            let start = step * (y % 64 * 64 + x % 64);
            assert_eq!(pixel, &sources[tile].bytes[start..start + step]);
        }
    }
}
