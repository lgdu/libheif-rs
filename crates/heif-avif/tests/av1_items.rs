// SPDX-License-Identifier: LGPL-3.0-or-later
//! Full AV1 sequence headers and explicit operating properties on AVIF items.
use heif_avif::{
    DecodeError, Format, decode, decode_planar, decode_with_threads, with_decoded_planes,
};
use heif_core::{ItemError, PrimaryItem, SingleImage};

// FFmpeg 7.1.5 with libaom, a flat 16x16 grey frame and one encoder thread.
// The first input uses -still-picture 0. The others use -still-picture 1.
const SINGLE: &[u8] = &[
    0x12, 0, 0x0a, 0x0a, 0, 0, 0, 1, 0x9f, 0xf9, 0xb5, 0xf3, 0, 0x80, 0x32, 0x0b, 0x10, 0, 0xc0, 0,
    0, 2, 0x80, 0, 0, 0, 0x9c,
];
const MONO: &[u8] = &[
    0x12, 0, 0x0a, 5, 0x18, 0x0c, 0xff, 0xdb, 0x54, 0x32, 7, 0x18, 0, 0, 1, 0x40, 4, 0x0c,
];
const I422: &[u8] = &[
    0x12, 0, 0x0a, 5, 0x58, 0x0c, 0xff, 0xdb, 2, 0x32, 0x0a, 0x18, 0, 0, 0, 0x50, 0, 0, 0, 0, 0x9c,
];
// The 12-bit OBU starts at the sequence header, without temporal delimiter.
const I422_12: &[u8] = &[
    0x0a, 6, 0x58, 0x0c, 0xff, 0xdb, 0xc4, 0x40, 0x32, 0x0a, 0x18, 0, 0, 0, 0x50, 0, 0, 0, 0, 0x78,
];
// libaom 3.12.1, real-time SVC with two 16x16 spatial layers, one temporal
// layer. The inputs have matching layouts and distinct luma (75, 175).
const LAYERS: &[u8] = &[
    18, 0, 10, 12, 0, 19, 1, 0, 128, 128, 207, 252, 218, 249, 0, 64, 54, 0, 16, 16, 0, 168, 0, 32,
    130, 8, 36, 16, 72, 57, 80, 159, 54, 97, 160, 54, 8, 21, 48, 3, 192, 132, 0, 0, 59, 136, 3,
    207, 60, 240, 176, 210, 40, 0, 0, 2, 32, 39, 64,
];

fn file(packet: &[u8], profile: u8, flags: u8, chroma: u8) -> Vec<u8> {
    let depth = match flags & 0x60 {
        0x60 => 12,
        0x40 => 10,
        _ => 8,
    };
    SingleImage::Avif {
        config: [0x81, profile << 5, flags, 0],
        packet,
    }
    .mux_planar(16, 16, depth, chroma)
    .unwrap()
}

#[test]
fn sequence_brand_with_an_independent_primary_is_still_an_image() {
    let mut data = file(SINGLE, 0, 0x0c, 1);
    let rgb = decode(&data).unwrap().rgb;
    assert_eq!(rgb.len(), 16 * 16 * 3);
    data[8..12].copy_from_slice(b"avis");
    data[20..24].copy_from_slice(b"avis");
    for n in [1, 2] {
        assert_eq!(decode_with_threads(&data, n).unwrap().rgb, rgb);
    }
    data[8..12].copy_from_slice(b"heic");
    assert_eq!(
        decode(&data).unwrap_err(),
        DecodeError::Unsupported("brand")
    );
}

#[test]
fn two_visible_frames_are_rejected_before_the_visit() {
    for data in [
        file(&SINGLE.repeat(2), 0, 0x0c, 1),
        file(&MONO.repeat(2), 0, 0x1c, 0),
    ] {
        let result: Result<(), _> = with_decoded_planes(&data, |_| panic!("multiframe visitor"));
        assert!(result.is_err());
        assert!(decode_with_threads(&data, 2).is_err());
    }
}

#[test]
fn professional_mono_requires_matching_coded_profile() {
    let mut professional = MONO.to_vec();
    // Profile 2 and profile 0 have identical monochrome syntax at 8 bits.
    professional[4] |= 2 << 5;
    let i0 = decode_planar(&file(MONO, 0, 0x1c, 0)).unwrap();
    let i2 = decode_planar(&file(&professional, 2, 0x1c, 0)).unwrap();
    assert_eq!(i2.format, Format::I400);
    assert_eq!(i0.bytes, i2.bytes);
    for invalid in [file(MONO, 2, 0x1c, 0), file(&professional, 0, 0x1c, 0)] {
        assert_eq!(
            decode(&invalid).unwrap_err(),
            DecodeError::Invalid("av1C and coded format")
        );
    }
}

#[test]
fn professional_422_is_implicit_below_twelve_bits_only() {
    let mut high = I422.to_vec();
    high[8] = 0x81; // Synthetic 10-bit 4:2:2 sequence header.
    for (packet, flags, format) in [(I422, 0, Format::I422), (&high[..], 0x40, Format::I422p10)] {
        let signalled = decode_planar(&file(packet, 2, flags | 8, 2)).unwrap();
        let implied = decode_planar(&file(packet, 2, flags, 2)).unwrap();
        assert_eq!(implied.format, format);
        assert_eq!(implied.bytes, signalled.bytes);
        assert_eq!(
            decode(&file(SINGLE, 2, flags, 2)).unwrap_err(),
            DecodeError::Invalid("av1C and coded format")
        );
    }
}

fn selector(name: &[u8; 4], value: &[u8]) -> Vec<u8> {
    with_property(SINGLE, name, value)
}

fn with_property(packet: &[u8], name: &[u8; 4], value: &[u8]) -> Vec<u8> {
    let mut data = file(packet, 0, 0x0c, 1);
    // Split the 19-byte colr box into the selector and an unused free
    // property. Adjust the ispe/pixi associations and mark the selector
    // essential. Neither the parent lengths nor the item offsets move.
    let colr = data.windows(4).position(|w| w == b"colr").unwrap() - 4;
    let n = 8 + value.len();
    data[colr..colr + 4].copy_from_slice(&(n as u32).to_be_bytes());
    data[colr + 4..colr + 8].copy_from_slice(name);
    data[colr + 8..colr + n].copy_from_slice(value);
    data[colr + n..colr + n + 4].copy_from_slice(&((19 - n) as u32).to_be_bytes());
    data[colr + n + 4..colr + n + 8].copy_from_slice(b"free");
    let ipma = data.windows(4).position(|w| w == b"ipma").unwrap();
    assert_eq!(&data[ipma + 15..ipma + 19], &[0x81, 2, 3, 4]);
    data[ipma + 16..ipma + 19].copy_from_slice(&[0x82, 4, 5]);
    data
}

#[test]
fn progressive_image_must_reach_the_requested_layer() {
    let default = decode_planar(&file(LAYERS, 0, 0x0c, 1)).unwrap().bytes;
    assert!(default[..256].iter().all(|&y| y > 160));
    for selector in [0xffff_u16, 1] {
        let data = with_property(LAYERS, b"lsel", &selector.to_be_bytes());
        assert_eq!(decode_planar(&data).unwrap().bytes, default);
        assert!(decode_with_threads(&data, 2).is_ok());
    }
    // The first layer by itself is decodable and the dimensions match.
    // The operating point still promises a second spatial layer.
    for input in [
        with_property(LAYERS, b"lsel", &[0, 0]),
        with_property(LAYERS, b"lsel", &[0, 2]),
        file(&LAYERS[..35], 0, 0x0c, 1),
    ] {
        let result: Result<(), _> = with_decoded_planes(&input, |_| panic!("incorrect layer"));
        assert!(result.is_err());
    }
}

#[test]
fn only_supported_selectors_reach_the_decoder() {
    let pixels = decode_planar(&file(SINGLE, 0, 0x0c, 1)).unwrap().bytes;
    for input in [
        selector(b"lsel", &[0xff, 0xff]),
        selector(b"lsel", &[0, 0]),
        selector(b"a1op", &[0]),
    ] {
        assert_eq!(decode_planar(&input).unwrap().bytes, pixels);
    }
    for layer in 1..=3 {
        let input = selector(b"lsel", &[0, layer]);
        assert_eq!(
            PrimaryItem::parse(&input).unwrap().av1_spatial_layer,
            Some(layer)
        );
        let result: Result<(), _> = with_decoded_planes(&input, |_| panic!("wrong layer"));
        assert_eq!(result, Err(DecodeError::Unsupported("AV1 spatial layer")));
    }
    for input in [
        selector(b"lsel", &[0, 4]),
        selector(b"a1op", &[1]),
        selector(b"abcd", &[0]),
    ] {
        assert!(matches!(
            decode(&input),
            Err(DecodeError::Container(ItemError::Unsupported(_)))
        ));
    }
    assert!(PrimaryItem::parse(&selector(b"lsel", &[0])).is_err());
    assert!(PrimaryItem::parse(&selector(b"a1op", &[0, 0])).is_err());
}

fn offset(data: &[u8], name: &[u8; 4]) -> usize {
    data.windows(4).position(|w| w == name).unwrap()
}

fn append_property(mut data: Vec<u8>, name: &[u8; 4], fields: &[u8]) -> Vec<u8> {
    // Grow the property and its ancestors, and shift the base offset of mdat.
    let at = offset(&data, name) - 4;
    let end = at + u32::from_be_bytes(data[at..at + 4].try_into().unwrap()) as usize;
    for at in [
        at,
        offset(&data, b"ipco") - 4,
        offset(&data, b"iprp") - 4,
        offset(&data, b"meta") - 4,
        offset(&data, b"iloc") + 16,
    ] {
        let old = u32::from_be_bytes(data[at..at + 4].try_into().unwrap());
        data[at..at + 4].copy_from_slice(&(old + fields.len() as u32).to_be_bytes());
    }
    data.splice(end..end, fields.iter().copied());
    data
}

#[test]
fn twelve_bit_422_recovery_requires_matching_sequence_headers() {
    let signalled = decode_planar(&file(I422_12, 2, 0x68, 2)).unwrap();
    let sequence = &I422_12[..8];
    let legacy = file(I422_12, 2, 0x60, 2);
    let repeated = append_property(legacy.clone(), b"av1C", sequence);
    let recovered = decode_planar(&repeated).unwrap();
    assert_eq!(recovered.format, Format::I422p12);
    assert_eq!(recovered.bytes, signalled.bytes);
    // A 4:4:4 packet at the same bit depth and dimensions.
    let mut full = I422_12.to_vec();
    full[6..8].copy_from_slice(&[0xc0, 0x80]);
    let valid = append_property(file(&full, 2, 0x60, 3), b"av1C", &full[..8]);
    assert_eq!(decode_planar(&valid).unwrap().format, Format::I444p12);
    let switched = [sequence, &full].concat();
    for invalid in [
        legacy.clone(), // no configuration sequence
        append_property(legacy.clone(), b"av1C", &full[..8]),
        append_property(legacy.clone(), b"av1C", &sequence[..7]),
        append_property(legacy, b"av1C", &sequence.repeat(2)),
        // The frame is preceded by yet another header contradicting the
        // otherwise matching av1C and initial item headers.
        append_property(file(&switched, 2, 0x60, 2), b"av1C", sequence),
    ] {
        let result: Result<(), _> = with_decoded_planes(&invalid, |_| panic!("wrong sampling"));
        assert!(result.is_err());
    }
}

fn extended_pixi(mut data: Vec<u8>, fields: &[u8]) -> Vec<u8> {
    let pixi = offset(&data, b"pixi");
    data[pixi + 7] = 1;
    let mut data = append_property(data, b"pixi", fields);
    // Associate pixi before av1C to exercise order-independent validation.
    let ipma = offset(&data, b"ipma");
    data.swap(ipma + 15, ipma + 18);
    data
}

#[test]
fn extended_pixi_checks_layout_and_optional_labels() {
    for (data, fields) in [
        (file(SINGLE, 0, 0x0c, 1), &[2, 0, 2, 0x20, 2, 0x20][..]),
        (file(I422, 2, 0x08, 2), &[3, 0, b'Y', 0, 2, 0x10, 2, 0x10]),
        (file(MONO, 0, 0x1c, 0), &[2, 0]),
    ] {
        let pixels = decode_planar(&data).unwrap().bytes;
        let extended = extended_pixi(data, fields);
        assert_eq!(decode_planar(&extended).unwrap().bytes, pixels);
    }
    for fields in [
        &[2, 0, 2, 0x20, 2][..], // truncated chroma
        &[0, 0, 0, 0],           // extra data
        &[0, 0, 1, b'Y'],        // unterminated label
        &[0, 0, 1, 0xff, 0],     // malformed UTF-8
        &[0x10, 0, 0],           // reserved
        &[0x20, 0, 0],           // alpha in a colour item
        &[4, 0, 0],              // unsupported component format
        &[2, 0x20, 0, 0],        // subsampled luma
        &[0, 2, 0x10, 0],        // chroma layout mismatch
        &[0, 2, 0x25, 0],        // reserved location
        &[0, 2, 0x22, 0],        // co-located vs vertical
    ] {
        let data = extended_pixi(file(SINGLE, 0, 0x0d, 1), fields);
        assert!(PrimaryItem::parse(&data).is_err(), "{fields:?}");
    }
}
