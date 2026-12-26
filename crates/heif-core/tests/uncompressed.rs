// SPDX-License-Identifier: LGPL-3.0-or-later
use heif_core::{
    Nclx, PrimaryItem, SequenceConfig, SequencePlays, SequenceWriter, UncompressedTrack,
    uncompressed::{
        BayerPattern, ChromaEdge, Component, Compression, Image, Interleave, Layout, SampleFormat,
        Sampling, SequenceEncoder, Site, Units, kind,
    },
};

fn check(img: &Image) {
    let wire = img.encode_packet().unwrap();
    assert_eq!(
        wire.len(),
        img.layout.packet_size(img.width, img.height).unwrap()
    );
    assert!(
        img.layout
            .decode_packet(img.width, img.height, &wire[1..])
            .is_err()
    );
    let file = img.encode().unwrap();
    assert_eq!(Image::decode(&file).unwrap(), *img);
}

#[test]
fn dense_padded_and_tiled_rows_keep_every_low_bit() {
    for depth in [1, 7, 8, 10, 12, 16] {
        for mode in [
            Interleave::Component,
            Interleave::Pixel,
            Interleave::Row,
            Interleave::TileComponent,
            Interleave::Mixed,
        ] {
            let mut l = if mode == Interleave::Mixed {
                Layout::yuv(depth, Sampling::Yuv420)
            } else {
                Layout::rgb(depth, true)
            };
            l.interleave = mode;
            l.columns = 3;
            l.rows = 2;
            for padding in [0, 7] {
                l.row_align = padding;
                l.tile_align = padding * 3;
                let mut img = l.blank(18, 12).unwrap();
                for (i, plane) in img.planes.iter_mut().enumerate() {
                    let bytes = l.components[i].bytes();
                    for (n, s) in plane.chunks_mut(bytes).enumerate() {
                        let v = ((133 * n + i * 17) % (1 << depth)) as u16;
                        s.copy_from_slice(&v.to_le_bytes()[..bytes])
                    }
                }
                check(&img);
                let wire = img.encode_packet().unwrap();
                let last = l.decode_tile(18, 12, &wire, 2, 1).unwrap();
                for (src, dst) in img.planes.iter().zip(&last.planes) {
                    assert_eq!(src.last(), dst.last());
                }
            }
        }
    }
}

#[test]
fn tiles_use_distinct_bytes_in_each_interleave() {
    let mut l = Layout::rgb(8, false);
    l.rows = 2;
    l.columns = 2;
    for mode in [
        Interleave::Component,
        Interleave::TileComponent,
        Interleave::Row,
        Interleave::Pixel,
    ] {
        l.interleave = mode;
        let mut img = l.blank(4, 4).unwrap();
        for (i, channel) in img.planes.iter_mut().enumerate() {
            for (n, p) in channel.iter_mut().enumerate() {
                *p = ((i + 1) * 50 + n) as u8;
            }
        }
        let data = img.encode_packet().unwrap();
        let prefix = match mode {
            Interleave::Component => [50, 51, 54, 55, 100, 101],
            Interleave::TileComponent => [50, 51, 54, 55, 52, 53],
            Interleave::Row => [50, 51, 100, 101, 150, 151],
            _ => [50, 100, 150, 51, 101, 151],
        };
        assert_eq!(data[..6], prefix);
        assert_eq!(data.len(), 48);
        assert_eq!(l.decode_packet(4, 4, &data).unwrap(), img);
        assert_eq!(
            l.decode_tile(4, 4, &data, 1, 1).unwrap().planes[0],
            [60, 61, 64, 65]
        );
        assert!(l.decode_tile(4, 4, &data, 2, 0).is_err());
        assert!(l.decode_tile(4, 4, &data[..47], 0, 0).is_err());
    }
}

#[test]
fn exact_odd_chroma_contract() {
    let l = Layout::yuv(8, Sampling::Yuv420);
    let data = vec![128; 128 * 129 + 64 * 64 * 2];
    assert!(l.decode_packet(128, 129, &data).is_err());
    let img = l
        .decode_with_edges(128, 129, &data, ChromaEdge::FloorRows)
        .unwrap();
    for p in &img.planes[1..] {
        assert_eq!(p.len(), 64 * 65);
        assert!(p[..4096].iter().all(|&v| v == 128));
        assert_eq!(p[4096..], [0; 64]);
    }
    check(&img);
    assert!(
        l.decode_with_edges(128, 129, &data[1..], ChromaEdge::FloorRows)
            .is_err()
    );
    assert!(
        l.decode_with_edges(128, 128, &data, ChromaEdge::FloorRows)
            .is_err()
    );
    let mut odd = l.blank(3, 3).unwrap();
    odd.planes[2][3] = 79;
    check(&odd);
}

#[test]
fn components_and_blocks_have_independent_endianness() {
    let mut l = Layout::mono(12);
    l.components[0].align = 2;
    for (little, wire) in [(false, [0x0a, 0xbc]), (true, [0xbc, 0x0a])] {
        l.little_endian = little;
        let mut img = l.blank(1, 1).unwrap();
        img.planes[0] = vec![0xbc, 0xa];
        assert_eq!(img.encode_packet().unwrap(), wire);
        check(&img);
        img.planes[0][1] = 0x1a;
        assert!(img.encode_packet().is_err());
    }
    let mut l = Layout::rgb(5, false);
    l.components[1].depth = 6;
    l.block_size = 2;
    for (le, reverse, wire) in [
        (false, false, [0xf8, 0x00]),
        (true, false, [0x00, 0xf8]),
        (true, true, [0x1f, 0x00]),
    ] {
        l.block_little_endian = le;
        l.block_reversed = reverse;
        let mut img = l.blank(1, 1).unwrap();
        img.planes[0][0] = 31;
        assert_eq!(img.encode_packet().unwrap(), wire);
        check(&img);
    }
}

#[test]
fn repeated_components_private_types_signed_and_complex_preserve_bits() {
    let mut l = Layout::new(
        vec![
            Component::unsigned(0, 8),
            Component::unsigned(0, 12),
            Component::unsigned(0x8001, 64),
        ],
        Interleave::Pixel,
    );
    l.components[0].format = SampleFormat::Signed;
    l.components[1].align = 2;
    l.components[2].format = SampleFormat::Complex;
    assert!(l.blank(1, 1).is_err());
    l.components[2].uri = Some("urn:example:pair".into());
    let mut img = l.blank(1, 1).unwrap();
    img.planes = vec![vec![255], vec![9, 6], vec![1, 0, 192, 127, 0, 0, 0, 128]];
    // Preserve both the NaN payload and negative zero.
    assert_eq!(
        img.encode_packet().unwrap(),
        [255, 6, 9, 127, 192, 0, 1, 128, 0, 0, 0]
    );
    check(&img);
}

#[test]
fn filter_array_sites_reference_descriptions_without_storage() {
    let mut l = Layout::new(
        vec![Component::unsigned(kind::FILTER_ARRAY, 12)],
        Interleave::Component,
    );
    assert!(l.blank(2, 2).is_err());
    l.pattern = Some(BayerPattern {
        width: 2,
        height: 2,
        sites: [6, 5, 5, 4]
            .map(|kind| Site {
                kind,
                gain_bits: (f32::from(kind) / 2.0).to_bits(),
            })
            .to_vec(),
    });
    let mut img = l.blank(2, 2).unwrap();
    img.color = Some(Nclx {
        primaries: 1,
        transfer: 8,
        matrix: 0,
        full_range: true,
    });
    img.planes[0][1] = 7;
    check(&img);
    let mut file = img.encode().unwrap();
    let i = file.windows(4).position(|b| b == b"cpat").unwrap();
    file[i + 12..i + 16].fill(255);
    assert!(Image::decode(&file).is_err());
    let mut writer =
        SequenceEncoder::new(2, 2, 100, SequencePlays::Finite(1), l, img.color).unwrap();
    writer.push_frame(&img, 7).unwrap();
    let movie = writer.finish().unwrap();
    assert_eq!(
        UncompressedTrack::parse(&movie)
            .unwrap()
            .decode_sample(0)
            .unwrap(),
        img
    );
}

#[test]
fn validate_short_profiles_definitions_and_overflows() {
    let rgb = Layout::rgb(8, false);
    assert_eq!(Layout::parse(None, b"\x01\0\0\0rgb3").unwrap(), rgb);
    assert!(Layout::parse(None, b"\x01\0\0\0abcd").is_err());
    assert!(Layout::parse(None, b"\x01\0\0\0rgb3!").is_err());
    let file = rgb
        .blank(2, 2)
        .unwrap()
        .encode_with_short_form(false)
        .unwrap();
    let item = PrimaryItem::parse(&file).unwrap();
    let config = item.unc_c.unwrap();
    for cut in 0..config.len() {
        assert!(Layout::parse(item.cmpd, &config[..cut]).is_err())
    }
    let mut c = config.to_vec();
    c[13] = 3;
    assert!(Layout::parse(item.cmpd, &c).is_err());
    assert!(Layout::parse(None, config).is_err());
    assert!(rgb.packet_size(u32::MAX, u32::MAX).is_err());
    let mut l = Layout::yuv(8, Sampling::Yuv420);
    l.columns = 2;
    assert!(l.packet_size(6, 8).is_err());
    l.columns = u32::MAX;
    assert!(l.packet_size(2, 2).is_err());
    let mut l = Layout::mono(1);
    l.row_align = u32::MAX;
    assert!(l.packet_size(1, 1).is_err());
    let mut l = Layout::rgb(8, false);
    l.pixel_size = 2;
    assert!(l.packet_size(1, 1).is_err());
    let mut img = rgb.blank(1, 1).unwrap();
    img.planes[1].clear();
    assert!(img.encode().is_err());
}

#[test]
fn reject_mismatched_packets_and_frame_layouts() {
    let l = Layout::mono(8);
    let mut w =
        SequenceWriter::with_optional_color(4, 4, 1000, SequencePlays::Finite(1), None).unwrap();
    w.push_sample(&[0; 15], 10, true).unwrap();
    assert!(w.finish(SequenceConfig::Uncompressed(&l), None).is_err());
    let mut e = SequenceEncoder::new(4, 4, 100, SequencePlays::Finite(2), l.clone(), None).unwrap();
    assert!(e.push_frame(&l.blank(4, 3).unwrap(), 1).is_err());
    assert!(e.push_frame(&l.blank(4, 4).unwrap(), 0).is_err());
    assert!(
        e.push_frame(&Layout::mono(10).blank(4, 4).unwrap(), 1)
            .is_err()
    );
    e.push_frame(&l.blank(4, 4).unwrap(), 3).unwrap();
    let bytes = e.finish().unwrap();
    let t = UncompressedTrack::parse(&bytes).unwrap();
    assert!(t.decode_sample(1).is_err());
    assert_eq!(t.decode_frame(1, 0).unwrap(), l.blank(4, 4).unwrap());
}

#[test]
fn compressed_units_respect_exact_sizes_and_feature() {
    let mut l = Layout::rgb(8, false);
    l.columns = 2;
    let img = l.blank(8, 6).unwrap();
    assert!(
        Layout::yuv(8, Sampling::Yuv420)
            .blank(8, 6)
            .unwrap()
            .encode_compressed(Compression::Deflate, Units::Row)
            .is_err()
    );
    for codec in [Compression::Zlib, Compression::Brotli, Compression::Deflate] {
        let encoded = img.encode_compressed(codec, Units::Tile);
        if !cfg!(feature = "compression") {
            assert!(encoded.is_err());
            continue;
        }
        let mut data = encoded.unwrap();
        assert_eq!(Image::decode(&data).unwrap(), img);
        let i = data.windows(4).position(|b| b == b"icef").unwrap();
        let good = data.clone();
        for n in [i + 9, i + 13, i + 17] {
            data[n..n + 4].fill(0);
            assert!(Image::decode(&data).is_err());
            data.copy_from_slice(&good);
        }
        let k = data.windows(4).position(|b| b == b"ispe").unwrap();
        data[k + 11] = 4;
        assert!(Image::decode(&data).is_err());
    }
}

#[test]
fn short_form_does_not_discard_padding_or_channels() {
    for alpha in [false, true] {
        let mut l = Layout::rgb(8, alpha);
        for align in [0, 16] {
            l.row_align = align;
            let mut img = l.blank(3, 1).unwrap();
            img.color = Some(Nclx {
                primaries: 1,
                transfer: 13,
                matrix: 0,
                full_range: true,
            });
            let file = img.encode().unwrap();
            assert_eq!(file, img.encode_with_short_form(true).unwrap());
            let full = img.encode_with_short_form(false).unwrap();
            assert_eq!(file == full, align != 0);
            let item = PrimaryItem::parse(&file).unwrap();
            assert_eq!(item.cmpd.is_none(), align == 0);
            assert_eq!(item.unc_c.unwrap()[0], u8::from(align == 0));
            assert_eq!(Image::decode(&file).unwrap(), img);
        }
    }
}

#[test]
#[cfg(feature = "compression")]
fn unrelated_compressed_tiles_are_never_inflated() {
    let mut l = Layout::rgb(8, false);
    l.columns = 2;
    l.rows = 2;
    let mut img = l.blank(8, 6).unwrap();
    for (i, v) in img.planes[0].iter_mut().enumerate() {
        *v = i as u8;
    }
    let mut planar = img.clone();
    planar.layout.interleave = Interleave::Component;
    let rows = planar
        .encode_compressed(Compression::Zlib, Units::Row)
        .unwrap();
    assert_eq!(Image::decode(&rows).unwrap(), planar);
    let item = PrimaryItem::parse(&rows).unwrap();
    let tile = item.decode_uncompressed_tile(1, 1).unwrap();
    assert_eq!(
        tile.planes[0],
        [28, 29, 30, 31, 36, 37, 38, 39, 44, 45, 46, 47]
    );
    for unit in [Units::Row, Units::Tile] {
        let mut data = img.encode_compressed(Compression::Zlib, unit).unwrap();
        let i = data.windows(4).position(|b| b == b"mdat").unwrap();
        data[i + 4] = 0; // corrupt only the zlib header of the first unit
        let item = PrimaryItem::parse(&data).unwrap();
        assert!(Image::decode(&data).is_err());
        assert!(item.decode_uncompressed_tile(0, 0).is_err());
        assert!(item.decode_uncompressed_tile(2, 0).is_err());
        let tile = item.decode_uncompressed_tile(1, 1).unwrap();
        assert_eq!(
            tile.planes[0],
            [28, 29, 30, 31, 36, 37, 38, 39, 44, 45, 46, 47]
        );
    }
    let data = img
        .encode_compressed(Compression::Zlib, Units::Image)
        .unwrap();
    assert_eq!(Image::decode(&data).unwrap(), img);
    assert!(
        PrimaryItem::parse(&data)
            .unwrap()
            .decode_uncompressed_tile(1, 1)
            .is_err()
    );
}
