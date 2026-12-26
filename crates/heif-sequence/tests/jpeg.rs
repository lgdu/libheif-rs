// SPDX-License-Identifier: LGPL-3.0-or-later
#![cfg(feature = "jpeg")]
#[path = "inputs/jpeg.rs"]
mod fixture;
use fixture::*;
use heif_core::SequencePlays;
use heif_pixels::Format;
use heif_sequence::{DecoderBackends, SequenceDecoder};

#[test]
fn independent_jpeg_tables_repeated_in_both_handlers() {
    for video in [false, true] {
        let bytes = switched_jpeg(video);
        assert_eq!(&bytes[8..12], b"jpgs");
        let track = heif_core::JpegTrack::parse(&bytes).unwrap();
        assert_eq!(track.plays, SequencePlays::Finite(2));
        for backend in heif_jpeg::available_decoders() {
            let mut d = SequenceDecoder::with_track(&bytes, 0, 1, 2).unwrap();
            d.set_jpeg_backend(backend.backend).unwrap();
            for i in 0..6 {
                let f = d.next().unwrap().unwrap();
                assert_eq!(f.pts, (i / 3 * 750 + [0, 100, 350][i % 3]) as u64);
                let width = [64, 96, 64][i % 3];
                assert_eq!(f.image.width, width);
                let input = image(Format::I420, width, 64, (i % 3) as u32);
                let original =
                    heif_jpeg::encode_planar(&input, if width == 64 { 90 } else { 50 }).unwrap();
                assert!(
                    f.image.bytes
                        == heif_jpeg::decode_planar_with_backend(&original, backend.backend)
                            .unwrap()
                            .bytes
                );
            }
            assert!(d.next().is_none());
            assert_eq!(d.seek_timestamp(850).unwrap().image.width, 96);
        }
    }
}

#[test]
fn hevc_jpeg_hevc_switch_resets_decoder_and_seeks() {
    for reorder in [false, true] {
        let file = mixed(reorder, false);
        assert_eq!(&file[8..12], b"msf1");
        for hevc in heif_heic::available_decoders() {
            for jpeg in heif_jpeg::available_decoders() {
                let mut d = SequenceDecoder::with_backends(
                    &file,
                    0,
                    4,
                    2,
                    DecoderBackends {
                        hevc: hevc.backend,
                        ..Default::default()
                    },
                )
                .unwrap();
                d.set_jpeg_backend(jpeg.backend).unwrap();
                let verify = |i: usize, f: heif_sequence::SequenceFrame| {
                    let n = i % 22;
                    assert_eq!(f.play_index, i as u32 / 22);
                    assert_eq!(f.index, n);
                    assert_eq!(f.pts, (i * 40) as u64 - if n == 11 { 13 } else { 0 });
                    if n == 10 || n == 11 {
                        let raw = heif_jpeg::encode_planar(
                            &image(Format::I420, 64, 64, n as u32),
                            if n == 10 { 85 } else { 60 },
                        )
                        .unwrap();
                        assert!(
                            f.image.bytes
                                == heif_jpeg::decode_planar_with_backend(&raw, jpeg.backend)
                                    .unwrap()
                                    .bytes
                        );
                    } else {
                        assert!(
                            f.image.bytes
                                == image(
                                    Format::I420,
                                    64,
                                    64,
                                    if n < 10 { n } else { n - 12 } as u32
                                )
                                .bytes
                        );
                    }
                };
                for i in 0..44 {
                    verify(i, d.next().unwrap().unwrap());
                }
                assert!(d.next().is_none());
                for i in [12, 11, 9, 10, 32, 34, 43, 0] {
                    let f = d.seek_frame(i as u64).unwrap();
                    let end = f.pts + u64::from(f.duration) - 1;
                    verify(i, f);
                    verify(i, d.seek_timestamp(end).unwrap());
                }
            }
        }
    }
}

#[test]
fn missing_jpeg_output_does_not_advance_or_poison_an_explicit_restart() {
    let file = mixed(false, true);
    for jpeg in heif_jpeg::available_decoders() {
        let mut d = SequenceDecoder::with_track(&file, 0, 1, 2).unwrap();
        d.set_jpeg_backend(jpeg.backend).unwrap();
        for _ in 0..10 {
            d.next().unwrap().unwrap();
        }
        assert!(matches!(
            d.next(),
            Some(Err(heif_sequence::DecodeError::Jpeg(_)))
        ));
        assert!(d.next().is_none() && d.next().is_none());
        assert_eq!(d.seek_frame(11).unwrap().index, 11);
        assert_eq!(d.seek_frame(12).unwrap().index, 12);
    }
}

#[test]
fn only_hevc_slots_can_be_decode_only() {
    use heif_core::{SequenceConfig, SequenceWriter};
    let file = hidden();
    for hevc in heif_heic::available_decoders() {
        let mut d = SequenceDecoder::with_backends(
            &file,
            0,
            4,
            2,
            DecoderBackends {
                hevc: hevc.backend,
                ..Default::default()
            },
        )
        .unwrap();
        let samples: Vec<_> = (0..22).filter(|&n| n != 4 && n != 16).collect();
        for (i, n) in samples.iter().copied().cycle().take(40).enumerate() {
            let f = d.next().unwrap().unwrap();
            assert_eq!(
                (f.sample_index, f.pts),
                (n, i as u64 * 40 - if n == 11 { 13 } else { 0 })
            );
            if !(10..12).contains(&n) {
                assert!(f.image.bytes == image(Format::I420, 64, 64, (n % 12) as u32).bytes);
            }
        }
        assert!(d.next().is_none());
        for (index, &sample) in samples.iter().enumerate().rev() {
            assert_eq!(d.seek_frame(index as u64).unwrap().sample_index, sample);
        }
    }
    let mut writer = SequenceWriter::new(
        64,
        64,
        1000,
        SequencePlays::Finite(1),
        heif_pixels::ENCODE_COLOR,
    )
    .unwrap();
    let packet = heif_jpeg::encode_packet(&image(Format::I420, 64, 64, 1), 80).unwrap();
    writer.push_non_output_sample(&packet, 10, true).unwrap();
    writer.push_sample(&packet, 10, true).unwrap();
    assert!(writer.finish(SequenceConfig::Jpeg(&[]), None).is_err());
}
