use heif_core::{FileType, MAX_BRANDS, ParseError};
use std::io::ErrorKind;

const AVIF: &[u8] = b"\x00\x00\x00\x18ftypavif\x00\x00\x00\x01avifmif1";

#[test]
fn reads_exactly_one_box() {
    let bytes = [AVIF, b"\x00\x00\x00\x08mdat"].concat();
    let header = FileType::parse(&bytes).unwrap();
    assert_eq!(header.major_brand, *b"avif");
    assert_eq!(header.minor_version, 1);
    assert!(header.compatible_brands().eq([*b"avif", *b"mif1"]));
    let mut out = Vec::new();
    header.write_to(&mut out).unwrap();
    assert_eq!(out, AVIF);
}

#[test]
fn compatible_brands_preserve_order_and_unknown_bytes() {
    let brands = [*b"heic", [0xff, 0, 0x7f, 0x80], *b"heic"];
    let header = FileType::new(*b"mif1", 0x1122_3344, &brands).unwrap();
    let mut encoded = Vec::new();
    header.write_to(&mut encoded).unwrap();
    assert_eq!(&encoded[0..16], b"\x00\x00\x00\x1cftypmif1\x11\x22\x33\x44");
    assert_eq!(FileType::parse(&encoded).unwrap(), header);
    assert!(header.compatible_brands().eq(brands));
}

#[test]
fn parses_extended_and_eof_sizes_and_writes_short_size() {
    let extended = [
        b"\x00\x00\x00\x01ftyp".as_slice(),
        &32u64.to_be_bytes(),
        &AVIF[8..],
    ]
    .concat();
    let mut eof = AVIF.to_vec();
    eof[..4].fill(0);
    for input in [extended, eof] {
        let mut output = Vec::new();
        FileType::parse(&input)
            .unwrap()
            .write_to(&mut output)
            .unwrap();
        assert_eq!(output, AVIF);
    }
}

#[test]
fn distinguishes_truncated_and_wrong_type() {
    for end in 0..AVIF.len() {
        assert_eq!(FileType::parse(&AVIF[..end]), Err(ParseError::Truncated));
    }
    assert_eq!(
        FileType::parse(b"\0\0\0\x08free"),
        Err(ParseError::ExpectedFileType)
    );
    assert_eq!(
        FileType::parse(b"\0\0\0\x01ftyp\0\0"),
        Err(ParseError::Truncated)
    );
}

#[test]
fn rejects_short_and_unaligned_sizes() {
    for size in [2u32, 7, 8, 12, 15, 17, 18, 19] {
        let mut bytes = AVIF.to_vec();
        bytes[..4].copy_from_slice(&size.to_be_bytes());
        assert_eq!(FileType::parse(&bytes), Err(ParseError::InvalidSize));
    }
    let small = [b"\0\0\0\x01ftyp".as_slice(), &12u64.to_be_bytes()].concat();
    assert_eq!(FileType::parse(&small), Err(ParseError::InvalidSize));
}

#[test]
fn preserves_empty_and_maximum_brand_lists() {
    for len in [0, MAX_BRANDS] {
        let brands = vec![*b"mif1"; len];
        let header = FileType::new(*b"mif1", 0, &brands).unwrap();
        let mut out = Vec::new();
        header.write_to(&mut out).unwrap();
        assert_eq!(
            FileType::parse(&out).unwrap().compatible_brands().len(),
            len
        );
    }
}

#[test]
fn limits_brands_before_allocating_or_narrowing_sizes() {
    let huge = [b"\0\0\0\x01ftyp".as_slice(), &(u64::MAX - 3).to_be_bytes()].concat();
    assert_eq!(FileType::parse(&huge), Err(ParseError::TooManyBrands));
    let brands = vec![*b"avif"; MAX_BRANDS + 1];
    assert_eq!(
        FileType::new(*b"avif", 0, &brands),
        Err(ParseError::TooManyBrands)
    );
}

#[test]
fn propagates_output_failure() {
    let mut short = [0u8; 10];
    let error = FileType::parse(AVIF)
        .unwrap()
        .write_to(&mut short[..])
        .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::WriteZero);
}
