// SPDX-License-Identifier: LGPL-3.0-or-later
#![cfg(feature = "encode")]

use heif_avif::{
    EncodeError, EncodeMode, EncoderBackend, EncoderChoice, Format, PlanarImage, PlanarInfo,
    SequenceEncoder, encode_planar_with_backend,
};
use heif_pixels::ENCODE_COLOR;

const MODE: EncodeMode = EncodeMode::Lossy(85);

fn image(width: u32, height: u32, format: Format, y: u8) -> PlanarImage {
    let len = PlanarInfo::required_bytes(width, height, format).unwrap();
    let mut bytes = Vec::with_capacity(len);
    for i in 0..len / format.bytes_per_sample() {
        let value = if i < (width * height) as usize {
            y
        } else {
            128
        };
        if format.bit_depth() == 8 {
            bytes.push(value);
        } else {
            let sample = u16::from(value) << (format.bit_depth() - 8);
            bytes.extend_from_slice(&sample.to_le_bytes());
        }
    }
    PlanarImage {
        width,
        height,
        format,
        source_color: ENCODE_COLOR,
        bytes,
    }
}

#[test]
fn explicit_selection_never_falls_back() {
    for (backend, enabled) in [
        (EncoderBackend::Rav1e, cfg!(feature = "rav1e")),
        (EncoderBackend::Svt, cfg!(feature = "svt")),
    ] {
        assert_eq!(backend.available(), enabled);
        if enabled {
            assert!(!backend.version().unwrap().is_empty());
            continue;
        }
        assert_eq!(backend.version(), None);
        let frame = image(64, 64, Format::I420, 80);
        assert_eq!(
            encode_planar_with_backend(&frame, MODE, 1, backend.into()),
            Err(EncodeError::BackendUnavailable(backend))
        );
        let mut seq = SequenceEncoder::new(Default::default()).unwrap();
        assert_eq!(
            seq.set_backends(EncoderChoice::default(), backend.into()),
            Err(EncodeError::BackendUnavailable(backend))
        );
    }
}

#[cfg(any(feature = "rav1e", feature = "svt"))]
mod optional {
    use super::*;
    use heif_avif::{
        AlphaOptions, SequenceDecoder, SequenceEncodingOptions, SequencePlays, decode_planar,
        decode_planar_with_alpha, encode_planar_with_alpha_backends,
    };
    fn check_plane(bytes: &[u8], depth: u8, y: u8) {
        let actual = if depth == 8 {
            bytes[0]
        } else {
            (u16::from_le_bytes([bytes[0], bytes[1]]) >> (depth - 8)) as u8
        };
        assert!(actual.abs_diff(y) <= 4, "expected {y}, got {actual}");
    }

    fn auxiliary(backend: EncoderBackend) -> EncoderChoice {
        match backend {
            EncoderBackend::Svt => EncoderChoice::default(),
            _ => backend.into(),
        }
    }

    fn enabled() -> impl Iterator<Item = EncoderBackend> {
        [EncoderBackend::Rav1e, EncoderBackend::Svt]
            .into_iter()
            .filter(|b| b.available())
    }

    #[test]
    fn odd_stills_preserve_color_and_independent_alpha_depth() {
        for backend in enabled() {
            let picture = image(67, 47, Format::I420, 75);
            let alpha = image(67, 47, Format::I400p10, 150);
            let file = encode_planar_with_backend(&picture, MODE, 1, backend.into()).unwrap();
            let decoded = decode_planar(&file).unwrap();
            assert_eq!(
                (decoded.width, decoded.height, decoded.format),
                (67, 47, Format::I420)
            );
            assert_eq!(decoded.source_color, ENCODE_COLOR);
            check_plane(&decoded.bytes, 8, 75);

            let file = encode_planar_with_alpha_backends(
                &picture,
                &alpha,
                AlphaOptions::new(MODE),
                backend.into(),
                auxiliary(backend),
            )
            .unwrap();
            let decoded = decode_planar_with_alpha(&file).unwrap();
            assert_eq!((decoded.color.width, decoded.color.height), (67, 47));
            assert_eq!(decoded.alpha_bit_depth, 10);
            check_plane(&decoded.color.bytes, 8, 75);
            check_plane(&decoded.alpha, 10, 150);
        }
    }

    #[test]
    fn variable_duration_keyframes_seek_and_repeat_with_alpha() {
        for backend in enabled() {
            for keyframe_interval in [1, 2] {
                let mut seq = SequenceEncoder::new(SequenceEncodingOptions {
                    color: MODE,
                    alpha: MODE,
                    keyframe_interval,
                    plays: SequencePlays::Finite(2),
                    ..Default::default()
                })
                .unwrap();
                let color = EncoderChoice {
                    backend,
                    // Exercise the default for 10-bit low-delay inter coding.
                    speed: (keyframe_interval == 1).then_some(9),
                };
                seq.set_backends(color, auxiliary(backend)).unwrap();
                let frames = [(50, 185, 40), (80, 155, 60), (110, 125, 20), (140, 95, 80)];
                for (index, (y, a, duration)) in frames.into_iter().enumerate() {
                    let picture = image(64, 64, Format::I420p10, y);
                    let mask = image(64, 64, Format::I400, a);
                    seq.push_frame(&picture, Some(&mask), duration).unwrap();
                    if index == 0 {
                        assert!(matches!(
                            seq.set_backends(Default::default(), Default::default()),
                            Err(EncodeError::Invalid(_))
                        ));
                    }
                }
                let bytes = seq.finish().unwrap();
                let mut decoder = SequenceDecoder::with_playback(&bytes, 1, 3).unwrap();
                for (i, sample) in decoder.track().samples().iter().enumerate() {
                    assert_eq!(sample.is_sync, i % keyframe_interval as usize == 0);
                }
                let mut pts = 0;
                for pass in 0..2 {
                    for (i, (y, a, duration)) in frames.into_iter().enumerate() {
                        let f = decoder.next().unwrap().unwrap();
                        assert_eq!(
                            (f.play_index, f.index, f.pts, f.duration),
                            (pass, i, pts, duration)
                        );
                        assert_eq!(f.image.format, Format::I420p10);
                        assert_eq!(f.image.source_color, ENCODE_COLOR);
                        check_plane(&f.image.bytes, 10, y);
                        check_plane(&f.alpha.unwrap().bytes, 8, a);
                        pts += u64::from(duration);
                    }
                }
                assert!(decoder.next().is_none());
                let mut cursor = decoder.into_cursor();
                let frame = cursor.seek_frame(2).unwrap();
                assert_eq!(cursor.last_seek_start(), Some(2));
                check_plane(&frame.image.bytes, 10, 110);
                check_plane(&frame.alpha.unwrap().bytes, 8, 125);
            }
        }
    }

    #[test]
    fn unrestricted_video_drains_delayed_packets_in_order() {
        use heif_avif::{SequenceGop, SequenceProfile, VisualHandler};

        let profile = SequenceProfile {
            gop_structure: SequenceGop::Unrestricted,
            ..Default::default()
        };
        for backend in enabled() {
            let mut sequence = SequenceEncoder::with_profile(
                SequenceEncodingOptions::default(),
                VisualHandler::Video,
                Some(&profile),
            )
            .unwrap();
            sequence
                .set_backends(backend.into(), EncoderChoice::default())
                .unwrap();
            for i in 0..9 {
                let picture = image(64, 64, Format::I420, 40 + i * 16);
                sequence.push_frame(&picture, None, 40).unwrap();
            }
            let bytes = sequence.finish().unwrap();
            let mut frames = SequenceDecoder::new(&bytes).unwrap();
            for i in 0..9 {
                let f = frames.next().unwrap().unwrap();
                assert_eq!(f.pts, u64::from(i) * 40);
                check_plane(&f.image.bytes, 8, 40 + i * 16);
            }
            assert!(frames.next().is_none());
        }
    }

    #[test]
    fn reject_unsupported_modes_and_invalid_input_before_submission() {
        for backend in enabled() {
            let mut picture = image(64, 64, Format::I420, 75);
            let lossless =
                encode_planar_with_backend(&picture, EncodeMode::Lossless, 1, backend.into());
            if heif_avif::Av1EncoderParameters::new(backend)
                .unwrap()
                .supports_lossless()
            {
                assert!(
                    heif_avif::decode_planar(&lossless.unwrap()).unwrap().bytes == picture.bytes
                );
            } else {
                assert!(matches!(lossless, Err(EncodeError::Invalid(_))));
            }
            let invalid = EncoderChoice {
                backend,
                speed: Some(255),
            };
            assert!(matches!(
                encode_planar_with_backend(&picture, MODE, 1, invalid),
                Err(EncodeError::Invalid(_))
            ));
            picture.bytes.pop();
            assert!(matches!(
                encode_planar_with_backend(&picture, MODE, 1, backend.into()),
                Err(EncodeError::Invalid(_))
            ));
            let mut seq = SequenceEncoder::new(Default::default()).unwrap();
            seq.set_backends(backend.into(), Default::default())
                .unwrap();
            assert!(matches!(
                seq.push_frame(&image(15, 15, Format::I420, 75), None, 10),
                Err(EncodeError::Invalid(_))
            ));
        }
    }

    #[cfg(feature = "svt")]
    #[test]
    fn svt_parallel_encoder_lifecycles() {
        let start = std::sync::Barrier::new(2);
        std::thread::scope(|scope| {
            for (format, y) in [(Format::I420, 64), (Format::I420p10, 160)] {
                let start = &start;
                scope.spawn(move || {
                    let picture = image(64, 64, format, y);
                    start.wait();
                    for _ in 0..3 {
                        let bytes = encode_planar_with_backend(
                            &picture,
                            MODE,
                            1,
                            EncoderBackend::Svt.into(),
                        )
                        .unwrap();
                        let frame = decode_planar(&bytes).unwrap();
                        assert_eq!(frame.format, format);
                        check_plane(&frame.bytes, format.bit_depth(), y);
                    }
                });
            }
        });
    }

    #[cfg(feature = "svt")]
    #[test]
    fn svt_requires_color_420_at_8_or_10_bits() {
        for format in [Format::I400, Format::I420p12, Format::I422, Format::I444] {
            let picture = image(64, 64, format, 75);
            assert!(matches!(
                encode_planar_with_backend(&picture, MODE, 1, EncoderBackend::Svt.into()),
                Err(EncodeError::Invalid(_))
            ));
        }
    }

    #[cfg(feature = "rav1e")]
    #[test]
    fn rav1e_preserves_native_12_bit_formats() {
        for format in [
            Format::I400p12,
            Format::I420p12,
            Format::I422p12,
            Format::I444p12,
        ] {
            let picture = image(33, 31, format, 90);
            let bytes = encode_planar_with_backend(&picture, MODE, 1, EncoderBackend::Rav1e.into())
                .unwrap();
            let decoded = decode_planar(&bytes).unwrap();
            assert_eq!(
                (decoded.width, decoded.height, decoded.format),
                (33, 31, format)
            );
            check_plane(&decoded.bytes, 12, 90);
        }
    }
}
