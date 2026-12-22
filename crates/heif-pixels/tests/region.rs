// SPDX-License-Identifier: LGPL-3.0-or-later
// Rust equivalents of the well-formed monochrome cases from
// libheif v1.23.7 tests/extract_area_plane_checks.cc (Dirk Farin, MIT).
use heif_pixels::{ChromaFilter, ENCODE_COLOR, Format, PixelError, PlanarImage, PlaneView, Planes};

#[test]
fn extract_visible_samples_and_zero_pad() {
    let src = PlanarImage::from_planes(
        4,
        4,
        Format::I400,
        ENCODE_COLOR,
        &[(&(0..16).collect::<Vec<u8>>(), 4)],
    )
    .unwrap();
    let area = src.extract_area(1, 1, 2, 2).unwrap();
    assert_eq!((area.width, area.height), (2, 2));
    assert_eq!(area.bytes, [5, 6, 9, 10]);
    let src =
        PlanarImage::from_planes(2, 2, Format::I400, ENCODE_COLOR, &[(&[1, 2, 3, 4], 2)]).unwrap();
    let area = src.extract_area(1, 1, 4, 4).unwrap();
    assert_eq!((area.width, area.height), (4, 4));
    assert_eq!(area.bytes, [4, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
    assert!(src.extract_area(2, 0, 1, 1).is_err());
    assert!(src.extract_area(0, 0, u32::MAX, 2).is_err());
    assert!(src.extend_with_zero(1, 3).is_err());
    assert!(src.crop(u32::MAX, 2, 0, 0).is_err());
    assert!(src.crop(1, 1, 0, 0).is_err());
    let bad = PlanarImage {
        width: 8,
        height: 8,
        bytes: vec![0; 16],
        ..src
    };
    assert!(matches!(
        bad.extract_area(0, 0, 4, 4),
        Err(PixelError::Layout)
    ));
}

#[test]
fn crop_and_extract_have_distinct_chroma_origins() {
    let src = PlanarImage::from_planes(
        3,
        3,
        Format::I420,
        ENCODE_COLOR,
        &[(&[2; 9], 3), (&[10, 20, 30, 40], 2), (&[50, 60, 70, 80], 2)],
    )
    .unwrap();
    let cropped = src.crop(1, 0, 1, 0).unwrap();
    assert_eq!(cropped.format, Format::I444);
    let full = src
        .resample_chroma(Format::I444, ChromaFilter::Bilinear)
        .unwrap();
    assert_eq!(cropped.bytes, full.extract_area(1, 1, 2, 2).unwrap().bytes);
    assert_eq!(
        src.extract_area(1, 1, 2, 2).unwrap().bytes,
        [2, 2, 2, 2, 40, 80]
    );
    assert_eq!(src.crop(2, 0, 2, 0).unwrap().bytes, [2, 40, 80]);
    assert_eq!(
        src.extend_with_zero(5, 4).unwrap().bytes[20..],
        [10, 20, 0, 30, 40, 0, 50, 60, 0, 70, 80, 0]
    );
}

#[test]
fn padded_words_round_trip_without_accessing_guards() {
    struct Native([[u8; 6]; 2]);
    impl Planes for Native {
        fn row(&self, i: usize, y: usize) -> &[u8] {
            if i == 0 {
                &self.0[y]
            } else {
                &self.0[i - 1][..4]
            }
        }
    }
    let row = |values: [u16; 3]| {
        let mut out = [0u8; 6];
        for (pair, x) in out.chunks_exact_mut(2).zip(values) {
            pair.copy_from_slice(&x.to_ne_bytes());
        }
        out
    };
    let input = Native([row([1, 4095, 11]), row([7, 3000, 14])]);
    let fmt = Format::I420p12;
    let view = PlaneView::new(&input, 3, 2, ENCODE_COLOR, fmt);
    let (mut y, mut u, mut v) = ([0x55; 15], [0x55; 7], [0x55; 6]);
    for stride in [0, 5, 10, usize::MAX] {
        assert!(
            view.copy_to_planes(&mut [(&mut y, stride), (&mut u, 7), (&mut v, 6)])
                .is_err()
        );
    }
    assert!(
        view.copy_to_planes(&mut [(&mut y, 9), (&mut u, 7), (&mut v[..3], 6)])
            .is_err()
    );
    assert_eq!(y, [0x55; 15]);
    assert_eq!(u, [0x55; 7]);
    view.copy_to_planes(&mut [(&mut y, 9), (&mut u, 7), (&mut v, 6)])
        .unwrap();
    assert_eq!(&y[6..9], &[0x55; 3]);
    assert_eq!(&u[4..], &[0x55; 3]);
    let img =
        PlanarImage::from_planes(3, 2, fmt, ENCODE_COLOR, &[(&y, 9), (&u, 7), (&v, 6)]).unwrap();
    assert_eq!(
        img.bytes,
        [1u16, 4095, 11, 7, 3000, 14, 1, 4095, 7, 3000]
            .into_iter()
            .flat_map(u16::to_le_bytes)
            .collect::<Vec<_>>()
    );
    v[3] = 0xff;
    assert!(
        PlanarImage::from_planes(3, 2, fmt, ENCODE_COLOR, &[(&y, 9), (&u, 7), (&v, 6)]).is_err()
    );
}
