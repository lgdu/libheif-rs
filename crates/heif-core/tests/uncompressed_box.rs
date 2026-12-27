// SPDX-License-Identifier: MIT
// Adapted from libheif v1.23.7 tests/uncompressed_box.cc.
/*
  libheif uncompressed box unit tests

  MIT License

  Copyright (c) 2023 Brad Hards <bradh@frogmouth.net>
  Copyright (c) 2026 Dirk Farin <dirk.farin@gmail.com>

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
    ItemError,
    uncompressed::{
        Component, Interleave, Layout, SampleFormat, Sampling,
        boxes::{
            BoxError, Channel, CompressedUnit, Configuration, Definition, Property, UncompressedBox,
        },
        kind,
    },
};

fn read(bytes: &[u8]) -> UncompressedBox {
    let parsed = UncompressedBox::parse(bytes).unwrap();
    assert_eq!(parsed.data.kind(), bytes[4..8]);
    if &bytes[4..8] == b"cmpd" {
        assert_eq!(parsed.data.version(), None);
    } else {
        assert_eq!(parsed.data.version(), Some(bytes[8]));
    }
    assert_eq!(parsed.encode().unwrap(), bytes);
    parsed
}

fn round_trip(property: Property, expected: &[u8]) -> UncompressedBox {
    let b = UncompressedBox::new(property);
    let bytes = b.encode().unwrap();
    assert_eq!(bytes, expected);
    let parsed = read(&bytes);
    assert_eq!(parsed.data, b.data);
    parsed
}

fn definitions(inputs: &[(u16, &str, &str)], expected: &[u8], dump: &str) {
    let mut entries = Vec::new();
    assert!(entries.is_empty());
    for &(kind, uri, _) in inputs {
        entries.push(Definition {
            kind,
            uri: (!uri.is_empty()).then(|| uri.to_owned()),
        });
    }
    let b = UncompressedBox::new(Property::Definitions(entries));
    assert_eq!(
        b.to_string(),
        format!("Box: cmpd -----\nsize: 0   (header size: 0)\n{dump}")
    );
    let parsed = round_trip(b.data, expected);
    let Property::Definitions(entries) = parsed.data else {
        panic!()
    };
    assert_eq!(entries.len(), inputs.len());
    for (entry, &(kind, uri, label)) in entries.iter().zip(inputs) {
        assert_eq!(entry.kind, kind);
        assert_eq!(entry.uri.as_deref().unwrap_or_default(), uri);
        assert_eq!(format!("{entry}\n"), label);
    }
}

#[test]
fn cmpd() {
    definitions(
        &[(1, "", "Y\n")],
        b"\0\0\0\x0ecmpd\0\0\0\x01\0\x01",
        "component_type: Y\n",
    );
}

#[test]
fn cmpd_multi() {
    definitions(
        &[(4, "", "red\n"), (5, "", "green\n"), (6, "", "blue\n")],
        b"\0\0\0\x12cmpd\0\0\0\x03\0\x04\0\x05\0\x06",
        "component_type: red\ncomponent_type: green\ncomponent_type: blue\n",
    );
}

#[test]
fn cmpd_custom() {
    definitions(
        &[
            (
                0x8000,
                "http://example.com/custom_component_uri",
                "0x8000\n",
            ),
            (
                0x8002,
                "http://example.com/another_custom_component_uri",
                "0x8002\n",
            ),
        ],
        b"\0\0\0\x68cmpd\0\0\0\x02\x80\0http://example.com/custom_component_uri\0\
          \x80\x02http://example.com/another_custom_component_uri\0",
        "component_type: 0x8000\n| component_type_uri: http://example.com/custom_component_uri\n\
         component_type: 0x8002\n| component_type_uri: http://example.com/another_custom_component_uri\n",
    );
}

fn rgba(cols_minus_one: u32, rows_minus_one: u32) -> [u8; 64] {
    let mut wire = *b"\0\0\0\x40uncC\0\0\0\0rgba\0\0\0\x04\
        \0\0\x07\0\0\0\x01\x07\0\0\0\x02\x07\0\0\0\x03\x07\0\0\
        \0\x01\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0";
    wire[56..60].copy_from_slice(&cols_minus_one.to_be_bytes());
    wire[60..].copy_from_slice(&rows_minus_one.to_be_bytes());
    wire
}

fn check_rgba(b: &UncompressedBox, cols: u32, rows: u32, size: u8, header: u8) {
    let Property::Configuration(c) = &b.data else {
        panic!()
    };
    assert_eq!(c.profile, *b"rgba");
    assert_eq!(c.components.len(), 4);
    for (i, &channel) in c.components.iter().enumerate() {
        assert_eq!(
            channel,
            Channel {
                index: i as u16,
                depth: 8,
                format: SampleFormat::Unsigned,
                align: 0
            }
        );
    }
    assert_eq!(c.sampling, Sampling::Full);
    assert_eq!(c.interleave, Interleave::Pixel);
    assert_eq!(c.block_size, 0);
    assert!(
        !c.little_endian
            && !c.block_pad_lsb
            && !c.block_little_endian
            && !c.block_reversed
            && !c.pad_unknown
    );
    assert_eq!((c.pixel_size, c.row_align, c.tile_align), (0, 0, 0));
    assert_eq!((c.columns, c.rows), (cols, rows));
    let mut expected = format!(
        "Box: uncC -----\nsize: {size}   (header size: {header})\nprofile: 1919378017 (rgba)\n"
    );
    for i in 0..4 {
        expected.push_str(&format!("component_index: {i}\n| component_bit_depth: 8\n| component_format: unsigned\n| component_align_size: 0\n"));
    }
    expected.push_str(&format!("sampling_type: no subsampling\ninterleave_type: pixel\nblock_size: 0\n\
        components_little_endian: 0\nblock_pad_lsb: 0\nblock_little_endian: 0\nblock_reversed: 0\npad_unknown: 0\n\
        pixel_size: 0\nrow_align_size: 0\ntile_align_size: 0\nnum_tile_cols: {cols}\nnum_tile_rows: {rows}\n"));
    assert_eq!(b.to_string(), expected);
}

#[test]
fn unc_c() {
    let mut layout = Layout::new(Vec::new(), Interleave::Pixel);
    assert!(layout.components.is_empty());
    for k in kind::RED..=kind::ALPHA {
        layout.components.push(Component::unsigned(k, 8));
    }
    let config = Configuration::from_layout(&layout, *b"rgba").unwrap();
    let b = UncompressedBox::new(Property::Configuration(config));
    check_rgba(&b, 1, 1, 0, 0);
    round_trip(b.data, &rgba(0, 0));
}

#[test]
fn unc_c_parse() {
    let b = read(&rgba(1, 2));
    check_rgba(&b, 2, 3, 64, 12);
}

#[test]
fn unc_c_parse_no_overflow() {
    let bytes = rgba(u32::MAX - 1, u32::MAX - 1);
    assert_eq!(
        UncompressedBox::parse(&bytes).unwrap_err(),
        BoxError::Item(ItemError::Limit)
    );
    let b = UncompressedBox::parse_with_tile_limit(&bytes, u64::MAX).unwrap();
    check_rgba(&b, u32::MAX, u32::MAX, 64, 12);
    assert_eq!(b.data.kind(), *b"uncC");
    assert_eq!(b.encode().unwrap(), bytes);
    assert_eq!(
        Layout::parse(Some(b"\0\0\0\x04\0\x04\0\x05\0\x06\0\x07"), &bytes[8..]),
        Err(ItemError::Limit)
    );
}

fn unsupported_count(bytes: [u8; 64]) {
    for limit in [65_536, u64::MAX] {
        assert_eq!(
            UncompressedBox::parse_with_tile_limit(&bytes, limit).unwrap_err(),
            BoxError::UnsupportedParameter("uncC tile count")
        );
    }
}

#[test]
fn unc_c_parse_excess_tile_cols() {
    unsupported_count(rgba(u32::MAX, 0x7fff));
}
#[test]
fn unc_c_parse_excess_tile_rows() {
    unsupported_count(rgba(0x7fff, u32::MAX));
}

fn compression(bytes: &[u8], codec: &str, unit_type: u8) {
    let b = read(bytes);
    assert_eq!(
        b.data,
        Property::Compression {
            codec: codec.as_bytes().try_into().unwrap(),
            unit_type
        }
    );
    assert_eq!(
        b.to_string(),
        format!(
            "Box: cmpC -----\nsize: 17   (header size: 12)\ncompression_type: {codec}\ncompressed_entity_type: {unit_type}\n"
        )
    );
}

#[test]
fn cmp_c_defl() {
    compression(b"\0\0\0\x11cmpC\0\0\0\0defl\0", "defl", 0);
}
#[test]
fn cmp_c_zlib() {
    compression(b"\0\0\0\x11cmpC\0\0\0\0zlib\x02", "zlib", 2);
}
#[test]
fn cmp_c_brot() {
    compression(b"\0\0\0\x11cmpC\0\0\0\0brot\x01", "brot", 1);
}

fn units(bytes: &[u8], [(a, b), (c, d)]: [(u64, u64); 2]) {
    let parsed = read(bytes);
    assert_eq!(
        parsed.data,
        Property::Units(vec![
            CompressedUnit { offset: a, size: b },
            CompressedUnit { offset: c, size: d }
        ])
    );
    assert_eq!(
        parsed.to_string(),
        format!(
            "Box: icef -----\nsize: {}   (header size: 12)\nnum_compressed_units: 2\n\
         unit_offset: {a}, unit_size: {b}\nunit_offset: {c}, unit_size: {d}\n",
            bytes.len()
        )
    );
}

const ICEF_24: &[u8] = b"\0\0\0\x19icef\0\0\0\0\x40\0\0\0\x02\0\x0a\x03\x03\x02\x03\x0a\x07";
#[test]
fn icef_24_8_bit() {
    units(ICEF_24, [(2563, 3), (131850, 7)]);
}
#[test]
fn icef_0_16_bit() {
    units(
        b"\0\0\0\x15icef\0\0\0\0\x04\0\0\0\x02\x40\x03\x0a\x07",
        [(0, 16387), (16387, 2567)],
    );
}
#[test]
fn icef_32bit() {
    units(b"\0\0\0\x21icef\0\0\0\0\x6c\0\0\0\x02\0\0\x03\x04\x01\x01\x02\x03\x01\x02\x03\x0a\0\x04\x05\x07",
        [(772,16843267),(16909066,263431)]);
}
#[test]
fn icef_uint64() {
    units(
        b"\0\0\0\x31icef\0\0\0\0\x90\0\0\0\x02\
            \0\0\0\x01\0\0\x0a\x03\0\0\0\x02\0\x01\x02\x03\
            \0\0\0\x02\0\x02\x03\x0a\0\0\0\x03\0\x04\x05\x07",
        [(4294969859, 8590000643), (8590066442, 12885165319)],
    );
}

fn bad_version(source: &[u8], kind: &str) {
    let mut bytes = source.to_vec();
    bytes[8] = 1;
    let err = UncompressedBox::parse(&bytes).unwrap_err();
    assert_eq!(
        err,
        BoxError::UnsupportedVersion {
            kind: kind.as_bytes().try_into().unwrap(),
            version: 1
        }
    );
    assert_eq!(
        err.to_string(),
        format!("{kind} box data version 1 is not implemented yet")
    );
}

#[test]
fn icef_bad_version() {
    bad_version(ICEF_24, "icef");
}

const CLOC: &[u8] = b"\0\0\0\x0dcloc\0\0\0\0\x02";
#[test]
fn cloc() {
    let b = round_trip(Property::ChromaLocation(2), CLOC);
    assert_eq!(
        b.to_string(),
        "Box: cloc -----\nsize: 13   (header size: 12)\nversion: 0\nflags: 0\nchroma_location: 2 (h=0,   v=0)\n"
    );
}
#[test]
fn cloc_bad_version() {
    bad_version(CLOC, "cloc");
}
#[test]
fn cloc_out_of_range() {
    let mut bytes = CLOC.to_vec();
    bytes[12] = 7;
    assert_eq!(
        UncompressedBox::parse(&bytes).unwrap_err(),
        BoxError::InvalidParameter("cloc chroma location")
    );
}

const SPLZ: &[u8] =
    b"\0\0\0\x24splz\0\0\0\0\0\0\0\x02\0\0\0\0\0\0\0\x01\0\x02\0\x01\x42\x34\0\0\x42\xb4\0\0";
#[test]
fn splz() {
    let b = round_trip(
        Property::Polarization {
            ids: vec![0, 1],
            width: 2,
            height: 1,
            angles: vec![45f32.to_bits(), 90f32.to_bits()],
        },
        SPLZ,
    );
    assert_eq!(
        b.to_string(),
        concat!(
            "Box: splz -----\nsize: 36   (header size: 12)\nversion: 0\nflags: 0\n",
            "component_count: 2\n  component_index[0]: 0\n  component_index[1]: 1\n",
            "pattern_width: 2\npattern_height: 1\n  [0,0]: 45 degrees\n  [1,0]: 90 degrees\n"
        )
    );
}
#[test]
fn splz_bad_version() {
    bad_version(SPLZ, "splz");
}

const SNUC: &[u8] = b"\0\0\0\x2dsnuc\0\0\0\0\0\0\0\x01\0\0\0\0\x80\0\0\0\x02\0\0\0\x01\
        \x3f\x80\0\0\x40\0\0\0\0\0\0\0\x40\x40\0\0";
#[test]
fn snuc() {
    let b = round_trip(
        Property::NonUniformity {
            ids: vec![0],
            applied: true,
            width: 2,
            height: 1,
            gains: vec![1f32.to_bits(), 2f32.to_bits()],
            offsets: vec![0f32.to_bits(), 3f32.to_bits()],
        },
        SNUC,
    );
    assert_eq!(
        b.to_string(),
        concat!(
            "Box: snuc -----\nsize: 45   (header size: 12)\nversion: 0\nflags: 0\n",
            "component_count: 1\n  component_index[0]: 0\nnuc_is_applied: 1\nimage_width: 2\n",
            "image_height: 1\nnuc_gains: 2 values\nnuc_offsets: 2 values\n"
        )
    );
}
#[test]
fn snuc_bad_version() {
    bad_version(SNUC, "snuc");
}

#[test]
fn sbpm_arrays_and_truncated_counts() {
    // One component, corrected, one row, one column and one (row, column).
    let bytes = b"\0\0\0\x31sbpm\0\0\0\0\0\0\0\x01\0\0\0\x02\x80\
        \0\0\0\x01\0\0\0\x01\0\0\0\x01\0\0\0\x07\0\0\0\x0f\0\0\0\x03\0\0\0\x02";
    let b = round_trip(
        Property::BadPixels {
            ids: vec![2],
            applied: true,
            rows: vec![7],
            columns: vec![15],
            pixels: vec![[3, 2]],
        },
        bytes,
    );
    assert!(b.to_string().contains("bad_pixel[0]: row=3, column=2"));
    bad_version(bytes, "sbpm");
    for pos in [21, 25, 29] {
        let mut invalid = *bytes;
        invalid[pos..pos + 4].fill(0xff);
        assert_eq!(
            UncompressedBox::parse(&invalid).unwrap_err(),
            BoxError::Item(ItemError::Truncated)
        );
    }
}

#[test]
fn unci_sensor_associations_survive_tile_updates() {
    use heif_core::{
        ImageIndex,
        uncompressed::{Image, UnciEncodingOptions, UnciParameters},
    };
    let mut tile = Layout::rgb(8, false).blank(2, 2).unwrap();
    let options = UnciEncodingOptions::default();
    let tables = vec![
        Property::Polarization {
            ids: vec![0, 2],
            width: 1,
            height: 1,
            angles: vec![u32::MAX],
        },
        Property::BadPixels {
            ids: vec![],
            applied: false,
            rows: vec![],
            columns: vec![],
            pixels: vec![[0, 1]],
        },
        Property::NonUniformity {
            ids: vec![1],
            applied: true,
            width: 1,
            height: 1,
            gains: vec![1f32.to_bits()],
            offsets: vec![(-0.25f32).to_bits()],
        },
    ];
    let verify = |bytes: &[u8]| {
        let index = ImageIndex::parse(bytes).unwrap();
        let properties = index.associated_properties(index.primary_id()).unwrap();
        assert!(properties.iter().any(|p| &p.kind == b"cmpd"));
        let decoded: Vec<_> = properties
            .into_iter()
            .filter(|p| matches!(&p.kind, b"splz" | b"sbpm" | b"snuc"))
            .map(|p| UncompressedBox::from_property(p).unwrap())
            .collect();
        assert_eq!(decoded, tables);
        Image::decode(bytes).unwrap()
    };
    let single = options.encode_with_sensors(&tile, &tables).unwrap();
    assert_eq!(verify(&single).planes, tile.planes);
    let mut draft = options
        .add_empty(
            Some(UnciParameters {
                image_width: 4,
                image_height: 2,
                tile_width: 2,
                tile_height: 2,
                ..Default::default()
            }),
            &tile,
        )
        .unwrap();
    draft.set_sensors(tables.clone());
    assert_eq!(verify(&draft.snapshot().unwrap()).planes[0], [0; 8]);
    tile.planes[0].fill(33);
    draft.set_tile(1, 0, &tile).unwrap();
    assert_eq!(
        verify(&draft.finish().unwrap()).planes[0],
        [0, 0, 33, 33, 0, 0, 33, 33]
    );
}
