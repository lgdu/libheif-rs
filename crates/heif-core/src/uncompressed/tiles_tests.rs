// SPDX-License-Identifier: LGPL-3.0-or-later
// Cases from libheif v1.23.7 tests/uncompressed_{idat_tiled,block_pixel_overpacked,
// tile_range_overflow,tile_data_fetch,generic_compression_tiles}.cc.
use super::*;

fn box_start(data: &[u8], name: &[u8; 4]) -> usize {
    data.windows(4).position(|v| v == name).unwrap() - 4
}

fn box_size(data: &[u8], start: usize) -> usize {
    u32::from_be_bytes(data[start..start + 4].try_into().unwrap()) as usize
}

// Use construction_method=1, like the upstream inputs. Keep the item at
// offset zero relative to idat when expanding iloc to version 1.
fn idat(mut data: Vec<u8>) -> Vec<u8> {
    let m = box_start(&data, b"mdat");
    data[m + 4..m + 8].copy_from_slice(b"idat");
    let i = box_start(&data, b"iloc");
    let mut w = Writer(Vec::new());
    let pos = w.start(b"iloc");
    w.u32(1 << 24);
    w.u16(0x4400);
    for n in [1, 1, 1, 0, 1] {
        w.u16(n);
    }
    w.u32(0);
    w.u32((data.len() - m - 8) as u32);
    w.end(pos);
    data.splice(i..i + box_size(&data, i), w.0);
    let m = box_start(&data, b"meta");
    let len = (data.len() - m) as u32;
    data[m..m + 4].copy_from_slice(&len.to_be_bytes());
    data
}

fn check_idat(data: &[u8]) {
    let item = PrimaryItem::parse(data).unwrap();
    assert_eq!(item.uncompressed_tiling(), Ok((2, 1)));
    let img = Image::decode(data).unwrap();
    assert_eq!((img.width, img.height), (4, 2));
    assert_eq!(img.planes, [[10, 11, 12, 13, 20, 21, 22, 23]]);
    assert_eq!(
        item.decode_uncompressed_tile(1, 0).unwrap().planes,
        [[12, 13, 22, 23]]
    );
}

#[test]
fn idat_tiled() {
    let mut layout = Layout::mono(8);
    layout.columns = 2;
    let img = layout.blank(4, 2).unwrap();
    check_idat(&idat(
        img.file(&[10, 11, 20, 21, 12, 13, 22, 23], &[], 0, None)
            .unwrap(),
    ));
}

fn check_overpacked(data: &[u8]) {
    let item = PrimaryItem::parse(data).unwrap();
    assert_eq!(item.uncompressed_tiling(), Ok((1, 1)));
    assert!(matches!(item.decode_uncompressed(), Err(Error::Invalid(_))));
    assert!(matches!(
        item.decode_uncompressed_tile(0, 0),
        Err(Error::Invalid(_))
    ));
}

#[test]
fn block_pixel_overpacked() {
    let mut layout = Layout::new(
        vec![Component::unsigned(kind::MONO, 16); 5],
        Interleave::Pixel,
    );
    layout.block_size = 8;
    layout.pixel_size = 8;
    let img = Image {
        width: 2,
        height: 2,
        layout,
        planes: vec![],
        color: None,
    };
    check_overpacked(&idat(img.file(&[0; 32], &[], 0, None).unwrap()));
}

const INDEX: Error = Error::Invalid("uncompressed tile index");

fn check_overflow(data: &[u8], compressed: bool) {
    let item = PrimaryItem::parse(data).unwrap();
    assert_eq!(
        item.uncompressed_tiling(),
        Ok(if compressed { (1, 1) } else { (4096, 4096) })
    );
    for view in [&item, &item.coded_view()] {
        let (channels, sampling) = view.uncompressed_channels().unwrap();
        assert_eq!((channels.len(), sampling), (256, Sampling::Full));
        assert_eq!(view.uncompressed_layout().unwrap_err(), BAD);
        assert_eq!(
            view.decode_uncompressed_tile(4095, 4095).unwrap_err(),
            if compressed { INDEX } else { BAD }
        );
        assert_eq!(view.decode_uncompressed_tile(0, 0).unwrap_err(), BAD);
        assert_eq!(view.decode_uncompressed().unwrap_err(), BAD);
    }
}

#[test]
fn tile_range_overflow() {
    let mut layout = Layout::new(
        vec![Component::unsigned(kind::MONO, 8); 256],
        Interleave::Component,
    );
    layout.row_align = u32::MAX;
    layout.tile_align = 0x8000_0000;
    let img = Image {
        width: 4096,
        height: 4096,
        layout,
        planes: vec![],
        color: None,
    };
    for compressed in [false, true] {
        let mut props = Writer(Vec::new());
        if compressed {
            props.leaf(b"cmpC", b"\0\0\0\0zlib\0");
        }
        let mut data = img
            .file(
                &[0x78, 0x9c, 0x73, 0x04, 0, 0, 0x42, 0, 0x42],
                &props.0,
                u8::from(compressed),
                None,
            )
            .unwrap();
        // The encoder rejects this grid, so patch uncC after writing.
        let i = box_start(&data, b"uncC");
        let end = i + box_size(&data, i);
        for v in data[end - 8..end].chunks_exact_mut(4) {
            v.copy_from_slice(&4095u32.to_be_bytes());
        }
        check_overflow(&idat(data), compressed);
    }
}

fn check_budget(data: &[u8]) {
    let exact = (3 << 20) + 768;
    assert_eq!(
        Image::decode_with_byte_budget(data, exact).unwrap(),
        Image::decode(data).unwrap()
    );
    for budget in [2 << 20, exact - 1] {
        assert_eq!(
            Image::decode_with_byte_budget(data, budget).unwrap_err(),
            Error::Limit
        );
    }
}

#[test]
fn tile_data_fetch_budget() {
    for interleave in [Interleave::Component, Interleave::TileComponent] {
        let mut l = Layout::rgb(8, false);
        l.interleave = interleave;
        l.row_align = 65536;
        check_budget(&idat(l.blank(16, 16).unwrap().encode().unwrap()));
    }
}

#[cfg(feature = "compression")]
const TOO_LONG: Error = Error::Invalid("compressed unit length");

#[test]
#[ignore = "requires libheif test inputs captured by capture-uncompressed.sh"]
fn upstream_unc_tiles() {
    let root = std::path::PathBuf::from(std::env::var_os("UNC_FIXTURES").unwrap());
    let read =
        |suite: &str, id: usize| std::fs::read(root.join(format!("{suite}/{id:03}.heif"))).unwrap();
    check_idat(&read("idat_tiled", 0));
    check_overpacked(&read("block_pixel_overpacked", 0));
    for i in 0..2 {
        check_overflow(&read("tile_range_overflow", i), i == 1);
    }
    for i in 2..6 {
        check_budget(&read("tile_data_fetch", i));
    }
    #[cfg(feature = "compression")]
    for (i, err) in [TOO_LONG, Error::Truncated].into_iter().enumerate() {
        assert_eq!(Image::decode(&read("tile_data_fetch", i)).unwrap_err(), err);
    }
}

#[cfg(feature = "compression")]
mod compressed {
    use super::*;
    use Interleave::{Component, Pixel, TileComponent};
    use std::ops::Range;

    // Make independent uncompressed DEFLATE blocks without using the encoder.
    // Compute expected byte ranges as we write, independently of the parser.
    fn streams(
        img: &Image,
        kind: u8,
        indexed: bool,
        units: &[Vec<u8>],
    ) -> (Vec<u8>, Vec<Range<usize>>) {
        let mut data = Vec::new();
        let mut ranges = Vec::new();
        for unit in units {
            let start = data.len();
            let len = u16::try_from(unit.len()).unwrap();
            data.push(1);
            data.extend_from_slice(&len.to_le_bytes());
            data.extend_from_slice(&(!len).to_le_bytes());
            data.extend_from_slice(unit);
            ranges.push(start..data.len());
        }
        let mut w = Writer(Vec::new());
        let p = w.start(b"cmpC");
        w.u32(0);
        w.0.extend_from_slice(b"defl");
        w.0.push(kind);
        w.end(p);
        if indexed {
            let p = w.start(b"icef");
            w.u32(0);
            w.0.push(3 << 2);
            w.u32(ranges.len() as u32);
            for r in &ranges {
                w.u32(r.len() as u32);
            }
            w.end(p);
        }
        (
            idat(img.file(&data, &w.0, 1 + u8::from(indexed), None).unwrap()),
            ranges,
        )
    }

    fn observed(
        item: &PrimaryItem<'_>,
        tile: Option<(u32, u32)>,
        expected: &[Range<usize>],
    ) -> Image {
        let mut reads = Vec::new();
        let img = item
            .decode_unc(tile, usize::MAX, |r| {
                let data = item.data.get(r.clone()).ok_or(Error::Truncated)?;
                reads.push(r);
                Ok(data)
            })
            .unwrap();
        assert_eq!(reads, expected);
        img
    }

    const TILE: [u8; 12] = [10, 11, 12, 13, 20, 21, 22, 23, 30, 31, 32, 33];

    fn rgb(layout: Interleave, tiles: u32) -> Image {
        let mut l = Layout::rgb(8, false);
        l.interleave = layout;
        l.columns = tiles;
        l.rows = tiles;
        l.blank(tiles * 2, tiles * 2).unwrap()
    }

    #[test]
    fn tile_data_fetch_once() {
        let (data, ranges) = streams(&rgb(TileComponent, 1), 2, true, &[TILE.to_vec()]);
        let item = PrimaryItem::parse(&data).unwrap();
        assert_eq!(item.data.len(), 17);
        let img = observed(&item, None, &ranges);
        assert_eq!((img.width, img.height), (2, 2));
        assert_eq!(img.planes, TILE.chunks_exact(4).collect::<Vec<_>>());
    }

    #[test]
    fn tile_data_fetch_exact_length() {
        for (len, error) in [(13, TOO_LONG), (11, Error::Truncated)] {
            let mut unit = TILE.to_vec();
            unit.resize(len, 0);
            let (data, _) = streams(&rgb(TileComponent, 1), 2, true, &[unit]);
            assert_eq!(Image::decode(&data).unwrap_err(), error);
        }
    }

    // Distinguishable RGB channel and pixel values for the 4x4 fixtures.
    fn raw(layout: Interleave, size: usize) -> Vec<Vec<u8>> {
        let mut values = Vec::new();
        for c in 0..3 {
            for y in 0..4 {
                for x in 0..4 {
                    let tile = 2 * (y / 2) + x / 2;
                    let pixel = 2 * (y % 2) + x % 2;
                    let key = match layout {
                        Component => (tile, c, pixel),
                        Pixel => (tile, pixel, c),
                        TileComponent => (c, tile, pixel),
                        _ => unreachable!(),
                    };
                    values.push((key, 50 * (c + 1) + y * 4 + x));
                }
            }
        }
        values.sort_unstable();
        let data: Vec<_> = values.into_iter().map(|(_, v)| v).collect();
        data.chunks(size).map(<[u8]>::to_vec).collect()
    }

    fn pixels(img: &Image, x: u32, y: u32, width: u32) {
        assert_eq!((img.width, img.height, img.planes.len()), (width, width, 3));
        for (c, plane) in img.planes.iter().enumerate() {
            let expected: Vec<_> = (0..width * width)
                .map(|i| 50 * (1 + c as u8) + (x + i % width + 4 * (y + i / width)) as u8)
                .collect();
            assert_eq!(plane, &expected);
        }
    }

    #[test]
    fn generic_compression_spanning_tiles() {
        for (layout, kind, size, indexed) in [
            (Component, 0, 48, false),
            (Component, 0, 48, true),
            (TileComponent, 1, 16, true),
            (TileComponent, 3, 2, true),
            (Pixel, 3, 16, true),
        ] {
            let (data, ranges) = streams(&rgb(layout, 2), kind, indexed, &raw(layout, size));
            let item = PrimaryItem::parse(&data).unwrap();
            assert_eq!(item.uncompressed_tiling(), Ok((1, 1)));
            pixels(&observed(&item, None, &ranges), 0, 0, 4);
            for view in [&item, &item.coded_view()] {
                assert_eq!(
                    view.uncompressed_tile_ranges(0, 0).unwrap().as_deref(),
                    Some(&ranges[..])
                );
                pixels(&observed(view, Some((0, 0)), &ranges), 0, 0, 4);
                for (x, y) in [(1, 0), (0, 1)] {
                    assert_eq!(view.uncompressed_tile_ranges(x, y).unwrap_err(), INDEX);
                    assert_eq!(view.decode_uncompressed_tile(x, y).unwrap_err(), INDEX);
                }
            }
        }
    }

    #[test]
    fn generic_compression_independent_tiles() {
        for (layout, kind, size) in [(Pixel, 3, 6), (Component, 3, 2), (Pixel, 4, 3)] {
            let (data, ranges) = streams(&rgb(layout, 2), kind, true, &raw(layout, size));
            let item = PrimaryItem::parse(&data).unwrap();
            assert_eq!(item.uncompressed_tiling(), Ok((2, 2)));
            for (i, expected) in ranges.chunks_exact(ranges.len() / 4).enumerate() {
                let (x, y) = ((i % 2) as u32, (i / 2) as u32);
                assert_eq!(
                    item.uncompressed_tile_ranges(x, y).unwrap().as_deref(),
                    Some(expected)
                );
                pixels(&observed(&item, Some((x, y)), expected), x * 2, y * 2, 2);
            }
            assert_eq!(
                item.coded_view()
                    .decode_uncompressed_tile(2, 0)
                    .unwrap_err(),
                INDEX
            );
            pixels(&observed(&item, None, &ranges), 0, 0, 4);
        }
    }

    #[test]
    fn generic_compression_full_size() {
        for indexed in [false, true] {
            for (len, err) in [(49, TOO_LONG), (47, Error::Truncated)] {
                let mut units = raw(Component, 48);
                units[0].resize(len, 0);
                let (data, _) = streams(&rgb(Component, 2), 0, indexed, &units);
                assert_eq!(Image::decode(&data).unwrap_err(), err);
            }
        }
    }

    #[test]
    fn generic_compression_tile_size() {
        for (len, err) in [(7, TOO_LONG), (5, Error::Truncated)] {
            let mut units = raw(Pixel, 6);
            units[1].resize(len, 0);
            let (data, _) = streams(&rgb(Pixel, 2), 3, true, &units);
            let item = PrimaryItem::parse(&data).unwrap();
            assert_eq!(item.decode_uncompressed_tile(0, 0).unwrap_err(), err);
            pixels(&item.decode_uncompressed_tile(1, 0).unwrap(), 2, 0, 2);
            assert_eq!(item.decode_uncompressed().unwrap_err(), err);
        }
    }

    #[test]
    fn compressed_pixel_and_tile_component_roundtrip() {
        for (layout, mode) in [(Pixel, Units::Pixel), (TileComponent, Units::Tile)] {
            let mut img = rgb(layout, 2);
            if layout == TileComponent {
                img.layout.tile_align = 8;
            }
            for (c, plane) in img.planes.iter_mut().enumerate() {
                for (i, p) in plane.iter_mut().enumerate() {
                    *p = 50 * (1 + c as u8) + i as u8;
                }
            }
            let data = img.encode_compressed(Compression::Deflate, mode).unwrap();
            let item = PrimaryItem::parse(&data).unwrap();
            assert_eq!(item.decode_uncompressed().unwrap(), img);
            for (x, y) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                pixels(
                    &item.decode_uncompressed_tile(x, y).unwrap(),
                    x * 2,
                    y * 2,
                    2,
                );
            }
        }
    }
}
