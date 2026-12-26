// SPDX-License-Identifier: LGPL-3.0-or-later
#![cfg(feature = "encode")]

use heif_heic::{
    EncodeError, EncodeMode::Lossless, EncoderBackend::Kvazaar, Format, PlanarImage, PlanarInfo,
    SequenceEncoder, encode_planar_with_backend,
};

fn pattern(width: u32, height: u32, format: Format, offset: u8) -> PlanarImage {
    let len = PlanarInfo::required_bytes(width, height, format).unwrap();
    let mut bytes = vec![0; len];
    for (i, sample) in bytes
        .chunks_exact_mut(format.bytes_per_sample())
        .enumerate()
    {
        let value = (i * 47 + i / 11 + usize::from(offset)) as u16;
        let code = value & ((1 << format.bit_depth()) - 1);
        sample.copy_from_slice(&code.to_le_bytes()[..format.bytes_per_sample()]);
    }
    PlanarImage {
        width,
        height,
        format,
        bytes,
        source_color: heif_pixels::ENCODE_COLOR,
    }
}

#[cfg(not(feature = "kvazaar"))]
#[test]
fn explicit_selection_never_falls_back_to_x265() {
    assert!(!Kvazaar.available());
    assert_eq!(Kvazaar.version(), None);
    let image = pattern(32, 24, Format::I420, 0);
    assert_eq!(
        encode_planar_with_backend(&image, Lossless, 1, Kvazaar.into()),
        Err(EncodeError::BackendUnavailable(Kvazaar))
    );
    let mut enc = SequenceEncoder::new(Default::default()).unwrap();
    for (main, aux) in [
        (Kvazaar.into(), Default::default()),
        (Default::default(), Kvazaar.into()),
    ] {
        assert_eq!(
            enc.set_backends(main, aux),
            Err(EncodeError::BackendUnavailable(Kvazaar))
        );
    }
}

#[cfg(feature = "kvazaar")]
mod native {
    use super::*;
    use heif_core::{HeicTrack, PrimaryItem, SequencePlays};
    use heif_heic::{
        AlphaOptions, EncoderBackend::X265, EncoderChoice, SequenceDecoder,
        SequenceEncodingOptions, decode_planar, decode_planar_with_native_alpha_into,
        encode_planar_with_alpha_backends,
    };

    // Kvazaar allows one open encoder per process.
    fn exclusive() -> std::sync::MutexGuard<'static, ()> {
        static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
        LOCK.lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    #[test]
    fn odd_stills_and_independent_alpha_encoders() {
        let _guard = exclusive();
        assert!(Kvazaar.available());
        assert!(Kvazaar.version().is_some_and(|s| !s.is_empty()));
        for (w, h, format) in [
            (1, 1, Format::I400),
            (35, 19, Format::I420),
            (64, 48, Format::I420),
        ] {
            let image = pattern(w, h, format, 5);
            let file = encode_planar_with_backend(&image, Lossless, 1, Kvazaar.into()).unwrap();
            let item = PrimaryItem::parse(&file).unwrap();
            assert_eq!(
                (item.width, item.height),
                (w.next_multiple_of(8), h.next_multiple_of(8))
            );
            assert_eq!(item.clean_aperture.is_some(), (w | h) % 8 != 0);
            let decoded = decode_planar(&file).unwrap();
            assert_eq!(
                (decoded.width, decoded.height, decoded.format),
                (w, h, format)
            );
            assert_eq!(decoded.bytes, image.bytes);
        }
        let image = pattern(35, 19, Format::I420, 17);
        for (picture, alpha, format) in [
            (Kvazaar, Kvazaar, Format::I400),
            (Kvazaar, X265, Format::I400p10),
            (X265, Kvazaar, Format::I400),
        ] {
            let mask = pattern(35, 19, format, 101);
            let file = encode_planar_with_alpha_backends(
                &image,
                &mask,
                AlphaOptions::new(Lossless),
                picture.into(),
                alpha.into(),
            )
            .unwrap();
            let mut color = vec![0; image.bytes.len()];
            let mut coverage = vec![0; mask.bytes.len()];
            let (info, mask_info, prem) =
                decode_planar_with_native_alpha_into(&file, &mut color, &mut coverage).unwrap();
            assert_eq!((info.width, info.height, prem), (35, 19, false));
            assert_eq!(mask_info.format, format);
            assert_eq!(color, image.bytes);
            assert_eq!(coverage, mask.bytes);
        }
    }

    #[test]
    fn variable_durations_sync_points_drain_and_loop_seeks() {
        let _guard = exclusive();
        let durations = [40, 25, 35, 60, 50, 20, 30];
        let images = (0..7)
            .map(|i| pattern(64, 48, Format::I420, i * 29))
            .collect::<Vec<_>>();
        let masks = (0..7)
            .map(|i| pattern(64, 48, Format::I400, i * 37))
            .collect::<Vec<_>>();
        for (picture, alpha) in [(Kvazaar, X265), (X265, Kvazaar)] {
            let mut enc = SequenceEncoder::new(SequenceEncodingOptions {
                plays: SequencePlays::Finite(2),
                color: Lossless,
                keyframe_interval: 3,
                threads: 2,
                ..Default::default()
            })
            .unwrap();
            enc.set_backends(picture.into(), alpha.into()).unwrap();
            for (i, duration) in durations.into_iter().enumerate() {
                enc.push_frame(&images[i], Some(&masks[i]), duration)
                    .unwrap();
            }
            let file = enc.finish().unwrap();
            let track = HeicTrack::parse(&file).unwrap();
            assert_eq!(track.samples().len(), durations.len());
            for (i, sample) in track.samples().iter().enumerate() {
                assert_eq!(sample.is_sync, i % 3 == 0);
            }
            let mut cursor = SequenceDecoder::with_playback(&file, 1, 2)
                .unwrap()
                .into_cursor();
            let mut pts = 0;
            for i in 0..14 {
                let frame = cursor.next().unwrap().unwrap();
                let j = i % durations.len();
                assert_eq!((frame.pts, frame.duration), (pts, durations[j]));
                assert_eq!(frame.image.bytes, images[j].bytes);
                assert_eq!(frame.alpha.unwrap().bytes, masks[j].bytes);
                pts += u64::from(durations[j]);
            }
            assert!(cursor.next().is_none());
            for i in [12, 6, 8, 3, 0] {
                let j = i % durations.len();
                let frame = cursor.seek_frame(i as u64).unwrap();
                assert_eq!(cursor.last_seek_start(), Some(j / 3 * 3));
                assert_eq!(frame.image.bytes, images[j].bytes);
                let end = frame.pts + u64::from(frame.duration) - 1;
                let frame = cursor.seek_timestamp(end).unwrap();
                assert_eq!(frame.alpha.unwrap().bytes, masks[j].bytes);
            }
        }
    }

    #[test]
    fn invalid_layout_and_busy_encoder_leave_the_next_open_usable() {
        let _guard = exclusive();
        for format in [Format::I420p10, Format::I422, Format::I444] {
            let img = pattern(32, 24, format, 17);
            assert!(matches!(
                encode_planar_with_backend(&img, Lossless, 1, Kvazaar.into()),
                Err(EncodeError::Invalid(_))
            ));
        }
        let img = pattern(32, 24, Format::I420, 0);
        let speed = EncoderChoice {
            backend: Kvazaar,
            speed: Some(7),
        };
        assert!(matches!(
            encode_planar_with_backend(&img, Lossless, 1, speed),
            Err(EncodeError::Invalid(_))
        ));
        let mut reordered = SequenceEncoder::with_b_frames(Default::default(), 2).unwrap();
        reordered.set_backends(Kvazaar.into(), X265.into()).unwrap();
        assert!(matches!(
            reordered.push_frame(&img, None, 40),
            Err(EncodeError::Invalid(_))
        ));
        let mut enc = SequenceEncoder::new(Default::default()).unwrap();
        enc.set_backends(Kvazaar.into(), X265.into()).unwrap();
        let unaligned = pattern(34, 24, Format::I420, 0);
        assert!(matches!(
            enc.push_frame(&unaligned, None, 40),
            Err(EncodeError::Invalid(_))
        ));
        enc.push_frame(&img, None, 40).unwrap();
        assert_eq!(
            encode_planar_with_backend(&img, Lossless, 1, Kvazaar.into()),
            Err(EncodeError::BackendFailed(Kvazaar))
        );
        drop(enc);
        let file = encode_planar_with_backend(&img, Lossless, 1, Kvazaar.into()).unwrap();
        assert_eq!(decode_planar(&file).unwrap().bytes, img.bytes);
    }
}
