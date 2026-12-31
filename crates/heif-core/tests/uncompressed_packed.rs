// SPDX-License-Identifier: LGPL-3.0-or-later
//! Wire examples computed independently of the row planner.
use heif_core::{
    PrimaryItem, SequencePlays, UncompressedTrack,
    uncompressed::{
        Component, Compression, Image, Interleave, Layout, Sampling, SequenceEncoder, Units,
        kind::*,
    },
};

fn profile(fourcc: &[u8; 4]) -> Layout {
    let mut bytes = [1, 0, 0, 0, 0, 0, 0, 0];
    bytes[4..].copy_from_slice(fourcc);
    Layout::parse(None, &bytes).unwrap()
}

fn fill(img: &mut Image) {
    for (c, plane) in img.layout.components.iter().zip(&mut img.planes) {
        let start: u16 = match c.kind {
            Y => 1,
            CB => 21,
            CR => 41,
            _ => unreachable!(),
        };
        for (j, v) in plane.chunks_exact_mut(c.bytes()).enumerate() {
            let code = (start + j as u16) & ((1_u16 << c.depth) - 1);
            v.copy_from_slice(&code.to_le_bytes()[..c.bytes()]);
        }
    }
}

fn check_profile(code: &[u8; 4], w: u32, wire: &[u8]) {
    let l = profile(code);
    let mut img = l.blank(w, 1).unwrap();
    fill(&mut img);
    assert_eq!(img.planes.len(), 3);
    assert_eq!(img.encode_packet().unwrap(), wire, "{code:?}");
    assert_eq!(l.decode_packet(w, 1, wire).unwrap(), img);
    for short in [true, false] {
        let data = img.encode_with_short_form(short).unwrap();
        let i = data.windows(4).position(|x| x == b"uncC").unwrap();
        assert_eq!(data[i + 4], u8::from(short));
        if short {
            assert_eq!(&data[i + 8..i + 12], code);
        }
        assert_eq!(Image::decode(&data).unwrap(), img);
    }
}

#[test]
fn compact_and_explicit_profiles_match_packed_words() {
    check_profile(b"2vuy", 4, &[21, 1, 41, 2, 22, 3, 42, 4]);
    check_profile(b"yuv2", 4, &[1, 21, 2, 41, 3, 22, 4, 42]);
    check_profile(b"yvyu", 4, &[1, 41, 2, 21, 3, 42, 4, 22]);
    check_profile(b"vyuy", 4, &[41, 1, 21, 2, 42, 3, 22, 4]);
    check_profile(b"yuv1", 8, &[1, 2, 21, 3, 4, 41, 5, 6, 22, 7, 8, 42]);
    let y210 = [1u16, 21, 2, 41, 3, 22, 4, 42]
        .into_iter()
        .flat_map(|v| (v << 6).to_le_bytes())
        .collect::<Vec<_>>();
    check_profile(b"y210", 4, &y210);
    let word = |u: u32, y: u32, v: u32| u | (y << 10) | (v << 20);
    let v210 = [
        word(21, 1, 41),
        word(2, 22, 3),
        word(42, 4, 23),
        word(5, 43, 6),
    ]
    .into_iter()
    .flat_map(u32::to_le_bytes)
    .collect::<Vec<_>>();
    check_profile(b"v210", 6, &v210);
    check_profile(b"v410", 1, &(word(21, 1, 41) << 2).to_le_bytes());
}

#[test]
fn blocks_restart_at_row_and_tile_boundaries() {
    for bits in 1..=15 {
        for bytes in [2u8, 3, 4, 8, 16] {
            for (lsb, le, rev) in [
                (true, false, false),
                (false, false, false),
                (true, true, true),
                (false, true, true),
                (false, true, false),
            ] {
                let mut l = Layout::mono(bits);
                l.block_size = bytes;
                l.block_pad_lsb = lsb;
                l.block_little_endian = le;
                l.block_reversed = rev;
                l.row_align = 7;
                l.tile_align = 17;
                l.columns = 2;
                l.rows = 2;
                let mut img = l.blank(34, 4).unwrap();
                let mask = (1u16 << bits) - 1;
                let values: Vec<u16> = (0..136u16).map(|j| (j * 233 + 9) & mask).collect();
                img.planes[0] = values
                    .iter()
                    .flat_map(|v| {
                        v.to_le_bytes()
                            .into_iter()
                            .take(if bits > 8 { 2 } else { 1 })
                    })
                    .collect();
                let capacity = usize::from(bytes) * 8 / usize::from(bits);
                let mut expected = vec![];
                for tile in 0..4 {
                    let mut packet = vec![];
                    for row in 0..2 {
                        let first = (tile / 2 * 2 + row) * 34 + tile % 2 * 17;
                        for block in values[first..first + 17].chunks(capacity) {
                            let mut word = 0u128;
                            for (j, &code) in block.iter().enumerate() {
                                let slot = if rev { j } else { block.len() - 1 - j };
                                word |= u128::from(code) << (slot * usize::from(bits));
                            }
                            if lsb {
                                word <<= usize::from(bytes) * 8 - block.len() * usize::from(bits);
                            }
                            let n = usize::from(bytes);
                            if le {
                                packet.extend_from_slice(&word.to_le_bytes()[..n]);
                            } else {
                                packet.extend_from_slice(&word.to_be_bytes()[16 - n..]);
                            }
                        }
                        packet.resize(packet.len().next_multiple_of(7), 0);
                    }
                    packet.resize(packet.len().next_multiple_of(17), 0);
                    expected.extend(packet);
                }
                assert_eq!(img.encode_packet().unwrap(), expected);
                assert_eq!(l.decode_packet(34, 4, &expected).unwrap(), img);
                assert!(l.decode_packet(34, 4, &expected[1..]).is_err());
            }
        }
    }
}

#[test]
fn shared_blocks_cross_pixels_with_unequal_depths() {
    let mut l = Layout::rgb(5, false);
    l.components[1].depth = 6;
    l.block_size = 3;
    let mut img = l.blank(3, 1).unwrap();
    img.planes = vec![vec![1, 4, 7], vec![2, 5, 8], vec![3, 6, 9]];
    // 5+6+5+5, 6+5+5+6, then 5 bits at the low end of the last block.
    let expected = [
        (1u32 << 16) | (2 << 10) | (3 << 5) | 4,
        (5 << 16) | (6 << 11) | (7 << 6) | 8,
        9,
    ]
    .into_iter()
    .flat_map(|w| w.to_be_bytes().into_iter().skip(1))
    .collect::<Vec<_>>();
    assert_eq!(img.encode_packet().unwrap(), expected);
    assert_eq!(Image::decode(&img.encode().unwrap()).unwrap(), img);
    assert!(
        img.encode_compressed(Compression::Deflate, Units::Pixel)
            .is_err()
    );
    l.pixel_size = 4;
    let mut spaced = l.blank(3, 1).unwrap();
    spaced.planes = img.planes;
    assert_eq!(
        spaced.encode_packet().unwrap(),
        [0, 8, 67, 0, 0, 32, 166, 0, 0, 57, 9, 0]
    );
}

#[test]
fn packed_yuv_tiles_sequences_and_compressed_units() {
    for code in [b"v210", b"y210", b"yuv1", b"2vuy"] {
        let mut l = profile(code);
        l.columns = 2;
        l.rows = 2;
        l.row_align = 16;
        let mut img = l.blank(16, 4).unwrap();
        fill(&mut img);
        let mut sequence =
            SequenceEncoder::new(16, 4, 100, SequencePlays::Finite(2), l.clone(), None).unwrap();
        sequence.push_frame(&img, 10).unwrap();
        let file = sequence.finish().unwrap();
        let movie = UncompressedTrack::parse(&file).unwrap();
        assert_eq!(movie.decode_frame(1, 0).unwrap(), img);
        let expected = l
            .decode_tile(16, 4, &img.encode_packet().unwrap(), 1, 1)
            .unwrap();
        let y = l.components.iter().position(|c| c.kind == Y).unwrap();
        assert_eq!(expected.planes[y][0], 41);
        for method in [Compression::Zlib, Compression::Brotli, Compression::Deflate] {
            for units in [Units::Image, Units::Row, Units::Tile] {
                let encoded = img.encode_compressed(method, units);
                if !cfg!(feature = "compression") {
                    assert!(encoded.is_err());
                    continue;
                }
                let file = encoded.unwrap();
                assert_eq!(Image::decode(&file).unwrap(), img);
                let item = PrimaryItem::parse(&file).unwrap();
                if units == Units::Image {
                    assert_eq!(item.uncompressed_tiling().unwrap(), (1, 1));
                    assert_eq!(item.decode_uncompressed_tile(0, 0).unwrap(), img);
                    assert!(item.decode_uncompressed_tile(1, 1).is_err());
                } else {
                    assert_eq!(item.uncompressed_tiling().unwrap(), (2, 2));
                    assert_eq!(item.decode_uncompressed_tile(1, 1).unwrap(), expected);
                }
            }
        }
    }
}

#[test]
fn reject_incomplete_or_ambiguous_descriptors_before_allocation() {
    for order in [
        &[Y, CB, CR][..],
        &[Y, Y, CB, CB],
        &[Y, CB, CR, ALPHA],
        &[Y; 6],
    ] {
        assert!(Layout::multi_y(8, Sampling::Yuv422, order).is_err());
    }
    assert!(Layout::multi_y(8, Sampling::Yuv420, &[CB, Y, CR, Y]).is_err());
    let mut l = profile(b"v210");
    l.multi_y_order[1] = u16::MAX;
    assert!(l.blank(4, 2).is_err());
    let mut l = Layout::new(vec![Component::unsigned(RED, 10)], Interleave::Component);
    l.block_size = 1;
    assert!(l.packet_size(32, 32).is_err());
    l.block_size = 16;
    assert!(l.packet_size(u32::MAX, u32::MAX).is_err());
}

#[test]
fn final_partial_group_preserves_only_visible_samples() {
    let mut img = profile(b"2vuy").blank(3, 1).unwrap();
    fill(&mut img);
    let mut wire = img.encode_packet().unwrap();
    assert_eq!(wire, [21, 1, 41, 2, 22, 3, 42, 0]);
    *wire.last_mut().unwrap() = 255;
    assert_eq!(img.layout.decode_packet(3, 1, &wire).unwrap(), img);
    // A 2-pixel v210 tail has a separate partial block, with high bits unused.
    let mut img = profile(b"v210").blank(2, 1).unwrap();
    fill(&mut img);
    let mut wire = (21u32 | 1 << 10 | 41 << 20).to_le_bytes().to_vec();
    wire.extend_from_slice(&2u32.to_le_bytes());
    assert_eq!(img.encode_packet().unwrap(), wire);
    assert_eq!(img.layout.decode_packet(2, 1, &wire).unwrap(), img);
}

#[test]
fn repeated_luma_descriptors_must_agree() {
    let image = profile(b"yuv2").blank(4, 1).unwrap();
    let original = image.encode_with_short_form(false).unwrap();
    let start = original.windows(4).position(|v| v == b"uncC").unwrap() + 16;
    assert_eq!(original[start..start + 5], original[start + 10..start + 15]);
    for (offset, byte) in [(1, 255), (2, 9), (3, 1), (4, 2)] {
        let mut file = original.clone();
        file[start + 10 + offset] = byte;
        assert!(Image::decode(&file).is_err());
    }
}
