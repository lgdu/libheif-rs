// SPDX-License-Identifier: LGPL-3.0-or-later
//! Byte fixtures and checks corresponding to libheif 1.23.7 tests/jpeg2000.cc.
use heif_core::{
    BoxView, Boxes, ItemError,
    jpeg2000::{Channel, Layer, Mapping, Property, components},
};

fn palette(data: &[u8], limit: usize) -> Result<Property, ItemError> {
    Property::parse(
        BoxView {
            kind: *b"pclr",
            payload: data,
            payload_offset: 0,
        },
        limit,
    )
}
fn round_trip(p: Property, expected: &[u8]) {
    let bytes = p.to_box().unwrap();
    assert_eq!(bytes, expected);
    let mut boxes = Boxes::new(&bytes);
    assert_eq!(
        Property::parse(boxes.next().unwrap().unwrap(), 4096).unwrap(),
        p
    );
    assert!(boxes.next().is_none());
}

#[test]
fn component_and_layer_boxes() {
    round_trip(
        Property::Channels(vec![Channel {
            index: 1,
            kind: 2,
            association: 0,
        }]),
        b"\0\0\0\x10cdef\0\x01\0\x01\0\x02\0\0",
    );
    round_trip(
        Property::Mapping(vec![
            Mapping {
                component: 2,
                kind: 1,
                column: 3,
            },
            Mapping {
                component: 4,
                kind: 0,
                column: 0,
            },
        ]),
        b"\0\0\0\x10cmap\0\x02\x01\x03\0\x04\0\0",
    );
    round_trip(
        Property::Layers(vec![Layer {
            id: 1,
            discard_levels: 2,
            decode_layers: 3,
        }]),
        b"\0\0\0\x13j2kL\0\0\0\0\0\x01\0\x01\x02\0\x03",
    );
    assert!(components(b"\0\0\0\x10cdef\0\x01\0\x01\0\x02\0\0").is_err());
}
#[test]
fn palette_precision_minus_one_and_mixed_columns() {
    round_trip(
        Property::Palette {
            depths: vec![8; 3],
            entries: vec![1, 2, 3, 255, 254, 253],
        },
        b"\0\0\0\x14pclr\0\x02\x03\x07\x07\x07\x01\x02\x03\xff\xfe\xfd",
    );
    round_trip(
        Property::Palette {
            depths: vec![8, 12],
            entries: vec![16, 0x123, 32, 0x456],
        },
        b"\0\0\0\x13pclr\0\x02\x02\x07\x0b\x10\x01\x23\x20\x04\x56",
    );
    round_trip(
        Property::Palette {
            depths: vec![1, 16],
            entries: vec![1, 65535],
        },
        b"\0\0\0\x10pclr\0\x01\x02\0\x0f\x01\xff\xff",
    );
    round_trip(
        Property::Palette {
            depths: vec![12; 3],
            entries: vec![1, 2, 4095, 2048, 0, 2047],
        },
        b"\0\0\0\x1apclr\0\x02\x03\x0b\x0b\x0b\0\x01\0\x02\x0f\xff\x08\0\0\0\x07\xff",
    );
}
#[test]
fn palette_more_than_255_and_allocation_budget() {
    let p = Property::Palette {
        depths: vec![8],
        entries: (0..300).map(|i| i & 255).collect(),
    };
    let bytes = p.to_box().unwrap();
    assert_eq!(bytes.len(), 312);
    assert_eq!(&bytes[8..10], &[1, 44]);
    assert_eq!(bytes[311], 43);
    assert_eq!(palette(&bytes[8..], 601).unwrap(), p);
    assert_eq!(palette(&bytes[8..], 600), Err(ItemError::Limit));
    let mut payload = vec![1, 0, 1, 7];
    payload.extend(0..=255);
    assert!(palette(&payload, 1024).is_ok());
    assert_eq!(palette(&payload, 512), Err(ItemError::Limit));
}
#[test]
fn reject_invalid_palette_columns_and_counts() {
    for p in [&[0, 1, 1, 16, 0, 0, 1][..], &[0, 1, 1, 0x87, 1]] {
        assert!(matches!(palette(p, 4096), Err(ItemError::Unsupported(_))));
    }
    for p in [[255, 255, 1, 0], [255, 255, 1, 7]] {
        assert_eq!(palette(&p, 4096), Err(ItemError::Truncated));
    }
    assert!(matches!(
        palette(&[255, 255, 0], 4096),
        Err(ItemError::Invalid(_))
    ));
    assert!(palette(&[0, 1, 1, 0, 2], 4096).is_err());
    assert!(components(b"\0\0\0\x0bpclr\xff\xff\0").is_err());
}

#[test]
fn typed_tables_range_check_padding_and_the_combined_allocation_budget() {
    use heif_core::jpeg2000::{PaletteColumn, PaletteTable};
    let columns = [(1, true), (8, false), (12, true), (16, true)]
        .map(|(depth, signed)| PaletteColumn { depth, signed });
    let t = PaletteTable::new(&columns, vec![1, 128, 4095, 32768, 0, 255, 2048, 65535]).unwrap();
    let mut data = t.to_box();
    let parse = |b: &[u8], limit| {
        PaletteTable::parse(heif_core::Boxes::new(b).next().unwrap().unwrap(), limit)
    };
    assert_eq!(parse(&data, 20), Ok(t.clone()));
    assert_eq!(parse(&data, 19), Err(ItemError::Limit));
    assert_eq!(columns[0].value(1).unwrap(), -1);
    assert_eq!(columns[2].value(2048).unwrap(), -2048);
    assert_eq!(columns[3].value(32768).unwrap(), -32768);
    assert!(columns[0].value(2).is_err());
    assert!(PaletteTable::new(&columns, vec![1, 2, 4096, 0]).is_err());
    data[15] = 255;
    data[17] = 255;
    assert_eq!(parse(&data, 20), Ok(t));
    data[17] = 0x8f;
    assert!(parse(&data, 20).is_err());
}
