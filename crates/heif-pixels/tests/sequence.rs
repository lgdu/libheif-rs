// SPDX-License-Identifier: LGPL-3.0-or-later
use heif_core::{Nclx, VisualHandler};
use heif_pixels::{
    ChromaDownsampling, ChromaUpsampling, ENCODE_COLOR, Format, PixelError, PlanarImage,
    SequenceColorOptions, SequenceContentKind, SequenceProfile,
};

#[test]
fn copy_preserves_destination_tail_and_resolves_auto_last() {
    let mut dst = SequenceProfile {
        version: 2,
        save_alpha_channel: false,
        keyframe_distance_min: 3,
        content_kind: SequenceContentKind::Video,
        ..Default::default()
    };
    let before = dst;
    dst.copy_from(None);
    assert_eq!(before, dst);
    let mut src = SequenceProfile {
        version: 1,
        output_nclx_profile: Some(ENCODE_COLOR),
        ..Default::default()
    };
    dst.copy_from(Some(&src));
    assert_eq!(
        dst,
        SequenceProfile {
            output_nclx_profile: Some(ENCODE_COLOR),
            ..before
        }
    );
    src.version = 3;
    dst.copy_from(Some(&src));
    assert_eq!(
        dst,
        SequenceProfile {
            version: 2,
            content_kind: SequenceContentKind::Video,
            ..src
        }
    );
    assert_eq!(
        SequenceProfile::resolve(Some(&dst), VisualHandler::Picture).content_kind,
        SequenceContentKind::ImageSequence
    );
}

#[test]
fn gbr_red_to_ycbcr_and_range_endpoints() {
    let red = PlanarImage {
        width: 1,
        height: 1,
        format: Format::I444,
        source_color: Nclx {
            matrix: 0,
            ..ENCODE_COLOR
        },
        bytes: vec![0, 0, 255],
    };
    for (matrix, expected) in [(1, [54, 99, 255]), (6, [76, 85, 255]), (9, [67, 92, 255])] {
        let p = SequenceProfile {
            output_nclx_profile: Some(Nclx {
                matrix,
                ..ENCODE_COLOR
            }),
            ..Default::default()
        };
        assert_eq!(
            p.convert(&red, Format::I444).unwrap().unwrap().bytes,
            expected
        );
    }
    for format in [Format::I444, Format::I444p10, Format::I444p12] {
        let k = 1u16 << (format.bit_depth() - 8);
        let max = 255 * k + (k - 1);
        let packed = |samples: [u16; 6]| {
            samples
                .into_iter()
                .flat_map(|s| s.to_le_bytes().into_iter().take(format.bytes_per_sample()))
                .collect::<Vec<_>>()
        };
        let img = PlanarImage {
            width: 2,
            height: 1,
            format,
            source_color: ENCODE_COLOR,
            bytes: packed([0, max, 128 * k, 128 * k, 0, max]),
        };
        let p = SequenceProfile {
            output_nclx_profile: Some(Nclx {
                full_range: false,
                ..ENCODE_COLOR
            }),
            ..Default::default()
        };
        let limited = p.convert(&img, format).unwrap().unwrap();
        assert_eq!(
            limited.bytes,
            packed([16 * k, 235 * k, 128 * k, 128 * k, 16 * k, 240 * k])
        );
        assert!(p.convert(&limited, format).unwrap().is_none());
    }
}

#[test]
fn odd_extent_strict_and_fallback() {
    let img = PlanarImage {
        width: 3,
        height: 3,
        format: Format::I444,
        source_color: ENCODE_COLOR,
        bytes: (0..27).collect(),
    };
    let mut p = SequenceProfile {
        color_conversion_options: SequenceColorOptions {
            downsampling: ChromaDownsampling::Nearest,
            upsampling: ChromaUpsampling::Nearest,
            only_use_preferred_chroma_algorithm: true,
            ..Default::default()
        },
        ..Default::default()
    };
    let small = p.convert(&img, Format::I420).unwrap().unwrap();
    assert_eq!(&small.bytes[9..], &[9, 11, 15, 17, 18, 20, 24, 26]);
    let expanded = p.convert(&small, Format::I444).unwrap().unwrap();
    assert_eq!(&expanded.bytes[9..18], &[9, 9, 11, 9, 9, 11, 15, 15, 17]);
    p.color_conversion_options.downsampling = ChromaDownsampling::SharpYuv;
    #[cfg(heif_sharpyuv)]
    assert_eq!(
        p.convert(&img, Format::I420).unwrap().unwrap().bytes.len(),
        small.bytes.len()
    );
    #[cfg(not(heif_sharpyuv))]
    {
        assert!(matches!(
            p.convert(&img, Format::I420),
            Err(PixelError::Layout)
        ));
        p.color_conversion_options
            .only_use_preferred_chroma_algorithm = false;
        assert_eq!(
            p.convert(&img, Format::I420).unwrap().unwrap().bytes,
            SequenceProfile::default()
                .convert(&img, Format::I420)
                .unwrap()
                .unwrap()
                .bytes
        );
    }
    p.output_nclx_profile = Some(Nclx {
        transfer: 16,
        ..ENCODE_COLOR
    });
    assert!(matches!(
        p.convert(&img, Format::I444),
        Err(PixelError::UnsupportedMatrix)
    ));
}
