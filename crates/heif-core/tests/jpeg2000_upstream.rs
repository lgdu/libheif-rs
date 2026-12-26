// SPDX-License-Identifier: MIT
// Adapted from libheif v1.23.7 tests/jpeg2000.cc.
/*
  libheif JPEG 2000 unit tests

  MIT License

  Copyright (c) 2023 Brad Hards <bradh@frogmouth.net>

  Permission is hereby granted, free of charge, to any person obtaining a copy
  of this software and associated documentation files (the "Software"), to deal
  in the Software without restriction, including without limitation the rights
  to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
  copies of the Software, and to permit persons to whom the Software is
  furnished to do so, subject to the following conditions:

  The above copyright notice and this permission notice shall be included in all
  copies or substantial portions of the Software.

  THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
  IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
  FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
  AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
  LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
  OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
  SOFTWARE.
*/

use heif_core::{
    Boxes, ItemError, PrimaryItem,
    jpeg2000::{Channel, Codestream, Component, Layer, MainHeader, Mapping, Property},
};

fn roundtrip(property: Property, data: &[u8], dump: &str) {
    assert_eq!(property.to_box().unwrap(), data);
    assert_eq!(property.to_string(), dump);
    let mut children = Boxes::new(data);
    let parsed = Property::parse(children.next().unwrap().unwrap(), 4096).unwrap();
    assert!(children.next().is_none());
    assert_eq!(parsed, property);
}

#[test]
fn cdef() {
    let mut channels = Vec::new();
    assert!(channels.is_empty());
    channels.push(Channel {
        index: 1,
        kind: 2,
        association: 0,
    });
    let [channel] = channels.as_slice() else {
        panic!()
    };
    assert_eq!(
        (channel.index, channel.kind, channel.association),
        (1, 2, 0)
    );
    roundtrip(
        Property::Channels(channels),
        b"\0\0\0\x10cdef\0\x01\0\x01\0\x02\0\0",
        "Box: cdef -----\nsize: 0   (header size: 0)\nchannel_index: 1, channel_type: 2, channel_association: 0\n",
    );
}

#[test]
fn cmap() {
    let mut rows = Vec::new();
    assert!(rows.is_empty());
    rows.push(Mapping {
        component: 2,
        kind: 1,
        column: 3,
    });
    rows.push(Mapping {
        component: 4,
        kind: 0,
        column: 0,
    });
    assert_eq!(
        rows.iter()
            .map(|m| (m.component, m.kind, m.column))
            .collect::<Vec<_>>(),
        [(2, 1, 3), (4, 0, 0)]
    );
    roundtrip(
        Property::Mapping(rows),
        b"\0\0\0\x10cmap\0\x02\x01\x03\0\x04\0\0",
        "Box: cmap -----\nsize: 0   (header size: 0)\ncomponent_index: 2, mapping_type: 1, palette_colour: 3\ncomponent_index: 4, mapping_type: 0, palette_colour: 0\n",
    );
}

#[test]
fn pclr_empty() {
    let p = Property::Palette {
        depths: vec![],
        entries: vec![],
    };
    assert_eq!(
        p.to_string(),
        "Box: pclr -----\nsize: 0   (header size: 0)\nNE: 0, NPC: 0, B: \n"
    );
    assert!(p.to_box().unwrap().is_empty());
    assert!(
        Property::Palette {
            depths: vec![],
            entries: vec![1]
        }
        .to_box()
        .is_err()
    );
}

#[test]
fn pclr_8_bit() {
    roundtrip(
        Property::Palette {
            depths: vec![8; 3],
            entries: vec![1, 2, 3, 255, 254, 253],
        },
        b"\0\0\0\x14pclr\0\x02\x03\x07\x07\x07\x01\x02\x03\xff\xfe\xfd",
        "Box: pclr -----\nsize: 0   (header size: 0)\nNE: 2, NPC: 3, B: 8, 8, 8, \n",
    );
}

#[test]
fn pclr_12_bit() {
    roundtrip(
        Property::Palette {
            depths: vec![12; 3],
            entries: vec![1, 2, 3, 4095, 4094, 4093],
        },
        b"\0\0\0\x1apclr\0\x02\x03\x0b\x0b\x0b\0\x01\0\x02\0\x03\x0f\xff\x0f\xfe\x0f\xfd",
        "Box: pclr -----\nsize: 0   (header size: 0)\nNE: 2, NPC: 3, B: 12, 12, 12, \n",
    );
}

#[test]
fn j2kl() {
    let mut layers = Vec::new();
    assert!(layers.is_empty());
    layers.push(Layer {
        id: 1,
        discard_levels: 2,
        decode_layers: 3,
    });
    let [layer] = layers.as_slice() else { panic!() };
    assert_eq!(
        (layer.id, layer.discard_levels, layer.decode_layers),
        (1, 2, 3)
    );
    roundtrip(
        Property::Layers(layers),
        b"\0\0\0\x13j2kL\0\0\0\0\0\x01\0\x01\x02\0\x03",
        "Box: j2kL -----\nsize: 0   (header size: 0)\nlayer_id: 1, discard_levels: 2, decode_layers: 3\n",
    );
}

#[test]
fn palette_budget() {
    let property = Property::Palette {
        depths: vec![8],
        entries: (0..256).collect(),
    };
    let bytes = property.to_box().unwrap();
    let view = Boxes::new(&bytes).next().unwrap().unwrap();
    // The existing native API charges a packed array. libheif charges a
    // vector object per row as well as the samples stored in the rows.
    assert_eq!(Property::parse(view, 513), Ok(property.clone()));
    assert_eq!(
        Property::parse_with_libheif_budget(view, 1024),
        Err(ItemError::Limit)
    );
    let cost = 256 * (size_of::<Vec<u16>>() + 2);
    assert_eq!(
        Property::parse_with_libheif_budget(view, cost - 1),
        Err(ItemError::Limit)
    );
    assert_eq!(
        Property::parse_with_libheif_budget(view, cost),
        Ok(property.clone())
    );
    assert_eq!(
        Property::parse_with_libheif_budget(view, usize::MAX),
        Ok(property)
    );
}

#[test]
#[ignore = "requires the original libheif v1.23.7 tests/data"]
fn upstream_p1110_nested_j2kh() {
    let tests = std::path::PathBuf::from(std::env::var_os("LIBHEIF_TESTS").unwrap());
    let bytes = std::fs::read(tests.join("data/pclr_zero_columns.heic")).unwrap();
    assert_eq!(bytes.windows(4).filter(|b| *b == b"pclr").count(), 200);
    assert_eq!(
        PrimaryItem::parse(&bytes).err(),
        Some(ItemError::Invalid("pclr columns"))
    );
}

// The 24 original codestream vectors share the same 1×9 reference grid.
// Build their common prefix once, leaving the varying marker fields explicit.
const MONO: &[[u8; 3]] = &[[7, 1, 1]];
const QCD: &[u8] = &[0xff, 0x5c, 0];
fn prefix(components: &[[u8; 3]], tail: &[u8]) -> Vec<u8> {
    let n = components.len() as u16;
    let mut b = vec![0xff, 0x4f, 0xff, 0x51];
    b.extend((38 + 3 * n).to_be_bytes());
    b.extend([0, 0]);
    for value in [1u32, 9, 0, 0, 1, 9, 0, 0] {
        b.extend(value.to_be_bytes());
    }
    b.extend(n.to_be_bytes());
    b.extend(components.as_flattened());
    b.extend(tail);
    b
}

fn accepted(components: &[[u8; 3]], tail: &[u8], chroma: Option<u8>, ht: bool) {
    let input = prefix(components, tail);
    let header = MainHeader::parse(&input).unwrap();
    assert_eq!(
        (
            header.width,
            header.height,
            header.x_origin,
            header.y_origin
        ),
        (1, 9, 0, 0)
    );
    assert_eq!(
        (
            header.tile_width,
            header.tile_height,
            header.tile_x_origin,
            header.tile_y_origin
        ),
        (1, 9, 0, 0)
    );
    assert_eq!(header.components.len(), components.len());
    for (actual, &[precision, h_separation, v_separation]) in
        header.components.iter().zip(components)
    {
        assert_eq!(
            *actual,
            Component {
                precision: precision + 1,
                signed: false,
                h_separation,
                v_separation
            }
        );
    }
    assert_eq!(header.chroma(), chroma);
    assert_eq!(header.high_throughput, ht);
    // A metadata prefix never qualifies as a complete decodable packet.
    assert!(Codestream::parse(&input).is_err());
}

fn invalid(bytes: &[u8]) {
    assert_eq!(
        MainHeader::parse(bytes),
        Err(ItemError::Invalid("JPEG 2000 codestream"))
    );
}
fn invalid_field(index: usize, value: u16) {
    let mut b = prefix(MONO, QCD);
    b[index..index + 2].copy_from_slice(&value.to_be_bytes());
    invalid(&b);
}

#[test]
fn short_soc() {
    invalid(&[0xff]);
}
#[test]
fn missing_soc() {
    invalid(&[0xff, 0x4e]);
}
#[test]
fn short_siz() {
    invalid(&[0xff, 0x4f, 0xff, 0x51]);
}
#[test]
fn mono() {
    accepted(MONO, QCD, Some(0), false);
}
#[test]
fn first_plane_subsampled() {
    accepted(&[[7, 1, 2]], QCD, None, false);
}
#[test]
fn mixed_precision_444() {
    accepted(&[[7, 1, 1], [6, 1, 1], [5, 1, 1]], QCD, Some(3), false);
}
#[test]
fn yuv_422() {
    accepted(&[[7, 1, 1], [7, 2, 1], [7, 2, 1]], QCD, Some(2), false);
}
#[test]
fn yuv_420() {
    accepted(&[[7, 1, 1], [7, 2, 2], [7, 2, 2]], QCD, Some(1), false);
}
#[test]
fn mismatched_vertical() {
    accepted(&[[7, 1, 1], [7, 2, 2], [7, 2, 1]], QCD, None, false);
}
#[test]
fn mismatched_horizontal() {
    accepted(&[[7, 1, 1], [7, 1, 2], [7, 2, 2]], QCD, None, false);
}
#[test]
fn unsupported_sampling() {
    accepted(&[[7, 1, 1], [7, 4, 1], [7, 4, 1]], QCD, None, false);
}
#[test]
fn wrong_siz() {
    invalid_field(2, 0xffef);
}
#[test]
fn small_lsiz() {
    invalid_field(4, 40);
}
#[test]
fn large_lsiz() {
    invalid_field(4, 0xc027);
}
#[test]
fn small_csiz() {
    invalid_field(40, 0);
}
#[test]
fn large_csiz() {
    invalid_field(40, 0x4001);
}
#[test]
fn bad_csiz() {
    invalid_field(40, 4);
}
#[test]
fn missing_segments() {
    invalid(&prefix(MONO, &[]));
}
#[test]
fn cap_ht() {
    accepted(
        MONO,
        &[0xff, 0x50, 0, 8, 0, 2, 0, 0, 0, 0x22, 0xff, 0x5c, 0],
        Some(0),
        true,
    );
}
#[test]
fn truncated_cap() {
    invalid(&prefix(MONO, &[0xff, 0x50, 0, 8, 0, 2, 0, 0, 0]));
}
#[test]
fn small_lcap() {
    invalid(&prefix(
        MONO,
        &[0xff, 0x50, 0, 7, 0, 2, 0, 0, 0, 0x22, 0xff, 0x5c, 0],
    ));
}
#[test]
fn large_lcap() {
    invalid(&prefix(
        MONO,
        &[0xff, 0x50, 0, 0x47, 0, 2, 0, 0, 0, 0x22, 0xff, 0x5c, 0],
    ));
}
#[test]
fn cap_multiple() {
    accepted(
        MONO,
        &[
            0xff, 0x50, 0, 10, 0, 0x12, 0, 0, 0xff, 0xff, 0, 0x22, 0xff, 0x5c, 0,
        ],
        Some(0),
        true,
    );
}
#[test]
fn cap_other() {
    accepted(
        MONO,
        &[0xff, 0x50, 0, 8, 0, 0x40, 0, 0, 0, 0x22, 0xff, 0x5c, 0],
        Some(0),
        false,
    );
}
