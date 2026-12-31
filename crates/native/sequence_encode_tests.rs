// SPDX-License-Identifier: LGPL-3.0-or-later
use super::*;
use crate::{PlanarInfo, SequenceDecoder};
use heif_pixels::ENCODE_COLOR;

fn plane(width: u32, height: u32, format: Format, seed: u8) -> PlanarImage {
    let len = PlanarInfo::required_bytes(width, height, format).unwrap();
    let mask = (1u16 << format.bit_depth()) - 1;
    let mut bytes = Vec::with_capacity(len);
    for i in 0..len / format.bytes_per_sample() {
        let sample = ((i * 5 + usize::from(seed) * 7) as u16) & mask;
        bytes.extend_from_slice(&sample.to_le_bytes()[..format.bytes_per_sample()]);
    }
    PlanarImage {
        width,
        height,
        format,
        bytes,
        source_color: ENCODE_COLOR,
    }
}

fn lossless() -> SequenceEncodingOptions {
    SequenceEncodingOptions {
        color: EncodeMode::Lossless,
        ..Default::default()
    }
}

#[test]
fn invalid_settings_and_empty_movie_are_rejected() {
    let o = lossless();
    for bad in [
        SequenceEncodingOptions { timescale: 0, ..o },
        SequenceEncodingOptions {
            plays: SequencePlays::Finite(0),
            ..o
        },
        SequenceEncodingOptions {
            color: EncodeMode::Lossy(101),
            ..o
        },
        SequenceEncodingOptions {
            alpha: EncodeMode::Lossy(101),
            ..o
        },
        SequenceEncodingOptions {
            keyframe_interval: 0,
            ..o
        },
        SequenceEncodingOptions { threads: 0, ..o },
        SequenceEncodingOptions { threads: 65, ..o },
    ] {
        assert!(SequenceEncoder::new(bad).is_err());
    }
    let mut encoder = SequenceEncoder::new(o).unwrap();
    let mut image = plane(64, 64, Format::I420p10, 1);
    assert!(encoder.push_frame(&image, None, 0).is_err());
    image.bytes[1] = 4;
    assert!(encoder.push_frame(&image, None, 1).is_err());
    assert!(encoder.finish().is_err());
}

#[test]
fn layout_rejection_does_not_advance_either_encoder() {
    for (first, other) in [
        (Format::I420, Format::I420p10),
        (Format::I420p10, Format::I420),
    ] {
        let mut e = SequenceEncoder::new(lossless()).unwrap();
        let image = plane(64, 64, first, 7);
        let a = plane(64, 64, Format::I400, 17);
        let submitted = e.push_frame(&image, Some(&a), 3);
        #[cfg(not(heif_av1))]
        if matches!(submitted, Err(EncodeError::UnsupportedBitDepth(10))) {
            continue;
        }
        submitted.unwrap();
        let wrong = plane(64, 64, other, 7);
        assert_eq!(
            e.push_frame(&wrong, Some(&a), 9),
            Err(EncodeError::Invalid("sequence layout change"))
        );
        assert!(e.push_frame(&image, None, 9).is_err());
        assert!(e.push_frame(&image, Some(&image), 9).is_err());
        assert!(
            e.push_frame(&image, Some(&plane(64, 32, Format::I400, 1)), 9)
                .is_err()
        );
        assert!(
            e.push_frame(&image, Some(&plane(64, 64, Format::I400p10, 1)), 9)
                .is_err()
        );
        let mut bad = plane(64, 64, Format::I400, 1);
        bad.bytes.pop();
        assert!(e.push_frame(&image, Some(&bad), 9).is_err());
        let mut image2 = plane(64, 64, first, 11);
        image2.source_color.transfer = 16;
        assert!(e.push_frame(&image2, Some(&a), 9).is_err());
        image2.source_color = ENCODE_COLOR;
        e.push_frame(&image2, Some(&a), 5).unwrap();
        let data = e.finish().unwrap();
        let frames: Vec<_> = SequenceDecoder::new(&data)
            .unwrap()
            .map(Result::unwrap)
            .collect();
        assert_eq!(frames.len(), 2);
        assert_eq!((frames[1].pts, frames[1].duration), (3, 5));
        assert!(frames[1].image.bytes == image2.bytes);
        assert!(frames[1].alpha.as_ref().unwrap().bytes == a.bytes);
    }
}

#[test]
fn native_planes_roundtrip_intra_and_inter() {
    use Format::*;
    for format in [
        I400, I400p10, I400p12, I420, I420p10, I420p12, I422, I422p10, I422p12, I444, I444p10,
        I444p12,
    ] {
        let mut e = SequenceEncoder::new(SequenceEncodingOptions {
            keyframe_interval: 2,
            threads: 2,
            ..lossless()
        })
        .unwrap();
        let frames = [1, 2, 3].map(|i| plane(64, 64, format, i));
        let result = e.push_frame(&frames[0], None, 7);
        #[cfg(not(heif_av1))]
        if matches!(result, Err(EncodeError::UnsupportedBitDepth(_))) {
            continue;
        }
        result.unwrap_or_else(|err| panic!("{format:?}: {err}"));
        e.push_frame(&frames[1], None, 7).unwrap();
        e.push_frame(&frames[2], None, 12).unwrap();
        let bytes = e.finish().unwrap();
        let mut d = SequenceDecoder::new(&bytes).unwrap();
        assert_eq!(d.track().color, Some(ENCODE_COLOR));
        assert_eq!(
            d.track()
                .samples()
                .iter()
                .map(|s| s.is_sync)
                .collect::<Vec<_>>(),
            [true, false, true]
        );
        for image in frames {
            let got = d.next().unwrap().unwrap().image;
            assert_eq!(got.format, format);
            assert!(got.bytes == image.bytes, "{format:?}");
        }
        assert!(d.next().is_none());
    }
}

#[test]
fn independent_frames_with_unequal_depth_alpha_loop() {
    let mut e = SequenceEncoder::new(SequenceEncodingOptions {
        keyframe_interval: 1,
        timescale: 90_000,
        plays: SequencePlays::Infinite,
        ..lossless()
    })
    .unwrap();
    let mut color = plane(64, 64, Format::I420p10, 10);
    color.source_color = Nclx {
        primaries: 9,
        transfer: 16,
        matrix: 9,
        full_range: false,
    };
    let alpha = plane(64, 64, Format::I400, 3);
    let result = e.push_frame(&color, Some(&alpha), 3003);
    #[cfg(not(heif_av1))]
    if matches!(result, Err(EncodeError::UnsupportedBitDepth(10))) {
        return;
    }
    result.unwrap();
    e.push_frame(&color, Some(&alpha), 3004).unwrap();
    let bytes = e.finish().unwrap();
    let mut d = SequenceDecoder::with_playback(&bytes, 2, 2).unwrap();
    assert_eq!(d.track().plays, SequencePlays::Infinite);
    assert_eq!(d.track().timescale, 90_000);
    assert_eq!(d.track().color, Some(color.source_color));
    assert!(d.track().samples().iter().all(|s| s.is_sync));
    assert!(
        d.track()
            .alpha_track()
            .unwrap()
            .samples()
            .iter()
            .all(|s| s.is_sync)
    );
    for pts in [0, 3003, 6007, 9010] {
        let f = d.next().unwrap().unwrap();
        assert_eq!(f.pts, pts);
        assert_eq!(f.image.source_color, color.source_color);
        assert!(f.image.bytes == color.bytes);
        assert!(f.alpha.unwrap().bytes == alpha.bytes);
    }
    assert!(d.next().is_none());
}

#[test]
fn defaults_keep_alpha_and_drain_a_single_frame() {
    let image = plane(64, 64, Format::I420, 0);
    let mask = plane(64, 64, Format::I400, 4);
    for alpha in [None, Some(&mask)] {
        let mut encoder = SequenceEncoder::new(Default::default()).unwrap();
        encoder.push_frame(&image, alpha, 1).unwrap();
        let file = encoder.finish().unwrap();
        let mut decoder = SequenceDecoder::new(&file).unwrap();
        assert_eq!(decoder.track().plays, SequencePlays::Finite(1));
        let frame = decoder.next().unwrap().unwrap();
        assert_eq!(
            frame.alpha.as_ref().map(|a| &a.bytes),
            alpha.map(|a| &a.bytes)
        );
        assert!(decoder.next().is_none());
    }
}

#[cfg(heif_av1)]
#[test]
fn only_confirmed_monochrome_alpha_accepts_provisional_libheif_flags() {
    let mut e = SequenceEncoder::new(lossless()).unwrap();
    let color = plane(65, 63, Format::I420, 8);
    let alpha = plane(65, 63, Format::I400, 9);
    e.push_frame(&color, Some(&alpha), 1).unwrap();
    let mut bytes = e.finish().unwrap();
    let pos = bytes.windows(4).rposition(|p| p == b"av1C").unwrap() + 4;
    bytes[pos..pos + 4].copy_from_slice(&[0x81, 13, 0x12, 0]);
    let frame = SequenceDecoder::new(&bytes)
        .unwrap()
        .next()
        .unwrap()
        .unwrap();
    assert!(frame.image.bytes == color.bytes);
    assert!(frame.alpha.unwrap().bytes == alpha.bytes);
    // Wrong bit depth, unrelated provisional flags or a missing sequence
    // header cannot be inferred from the Alpha reference.
    for flags in [0x52, 0x10, 0x13] {
        bytes[pos + 2] = flags;
        assert!(SequenceDecoder::new(&bytes).is_err());
    }
    bytes[pos + 2] = 0x12;
    let t = heif_core::AvifTrack::parse(&bytes).unwrap();
    let packet = t.alpha_track().unwrap().samples()[0].bytes;
    let offset = packet.as_ptr() as usize - bytes.as_ptr() as usize;
    let len = packet.len();
    bytes[offset..offset + len].fill(0);
    assert!(SequenceDecoder::new(&bytes).is_err());
}

#[cfg(not(heif_av1))]
#[test]
fn hevc_requires_whole_chroma_groups_and_minimum_coding_units() {
    let mut e = SequenceEncoder::new(lossless()).unwrap();
    for (w, h) in [(8, 8), (32, 31), (33, 32)] {
        assert!(
            e.push_frame(&plane(w, h, Format::I420, 2), None, 8)
                .is_err()
        );
    }
    let small = plane(16, 18, Format::I420, 3);
    e.push_frame(&small, None, 1).unwrap();
    let bytes = e.finish().unwrap();
    assert!(
        SequenceDecoder::new(&bytes)
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .image
            .bytes
            == small.bytes
    );
}

#[test]
fn mixed_frame_dimensions_are_recoverable() {
    let mut e = SequenceEncoder::new(lossless()).unwrap();
    let first = plane(128, 64, Format::I420, 1);
    e.push_frame(&first, None, 5).unwrap();
    for (w, h) in [(64, 64), (128, 128), (64, 128)] {
        assert!(
            e.push_frame(&plane(w, h, Format::I420, 2), None, 7)
                .is_err()
        );
    }
    e.push_frame(&first, None, 8).unwrap();
    let data = e.finish().unwrap();
    let decoder = SequenceDecoder::new(&data).unwrap();
    assert_eq!((decoder.frame_count(), decoder.track().duration), (2, 13));
}

#[test]
fn independent_cover_survives_layout_retries_and_is_not_a_video_frame() {
    let mut encoder = SequenceEncoder::new(lossless()).unwrap();
    let poster = plane(62, 46, Format::I420, 43);
    let frame = plane(64, 64, Format::I420, 3);
    let alpha = plane(64, 64, Format::I400, 9);
    let mut bad = plane(62, 46, Format::I420, 43);
    bad.bytes.pop();
    assert!(encoder.set_cover(&bad, EncodeMode::Lossless).is_err());
    encoder.set_cover(&poster, EncodeMode::Lossless).unwrap();
    assert!(encoder.set_cover(&frame, EncodeMode::Lossless).is_err());
    assert!(encoder.push_frame(&frame, Some(&poster), 5).is_err());
    encoder.push_frame(&frame, Some(&alpha), 7).unwrap();
    assert!(encoder.set_cover(&poster, EncodeMode::Lossless).is_err());
    let file = encoder.finish().unwrap();
    let still = crate::decode_planar(&file).unwrap();
    assert_eq!((still.width, still.height), (62, 46));
    assert!(still.bytes == poster.bytes);
    let mut decoder = SequenceDecoder::new(&file).unwrap();
    let first = decoder.next().unwrap().unwrap();
    assert_eq!((first.pts, first.duration), (0, 7));
    assert!(first.image.bytes == frame.bytes);
    assert!(first.alpha.unwrap().bytes == alpha.bytes);
    assert!(decoder.next().is_none());
}

#[cfg(not(heif_av1))]
#[test]
fn hevc_b_pictures_roundtrip_variable_time_alpha_restarts_and_short_tail() {
    let options = SequenceEncodingOptions {
        keyframe_interval: 6,
        plays: SequencePlays::Finite(2),
        ..lossless()
    };
    assert!(SequenceEncoder::with_b_frames(options, 5).is_err());
    assert!(SequenceEncoder::with_b_frames(lossless(), 17).is_err());
    let mut e = SequenceEncoder::with_b_frames(options, 2).unwrap();
    let poster = plane(96, 80, Format::I420, 73);
    e.set_cover(&poster, EncodeMode::Lossless).unwrap();
    let dt = [40, 40, 17, 83, 31, 31, 31, 20, 41, 11, 73];
    let color = |i| plane(64, 64, Format::I420, i);
    let alpha = |i| plane(64, 64, Format::I400, 33 - i);
    for (i, &duration) in dt.iter().enumerate() {
        e.push_frame(&color(i as u8), Some(&alpha(i as u8)), duration)
            .unwrap();
    }
    let bytes = e.finish().unwrap();
    assert!(crate::decode_planar(&bytes).unwrap().bytes == poster.bytes);
    for info in crate::available_decoders() {
        let mut decoder = SequenceDecoder::with_backend(
            &bytes,
            heif_core::SequenceDecodingOptions {
                max_plays: 2,
                num_codec_threads: if info.backend == crate::backend::DEFAULT {
                    1
                } else {
                    4
                },
                ..Default::default()
            },
            info.backend,
        )
        .unwrap();
        let track = decoder.track();
        for t in [track, track.alpha_track().unwrap()] {
            assert!(t.samples().iter().any(|s| s.pts < s.dts));
            assert!(t.samples().iter().any(|s| s.pts > s.dts));
            assert!(t.samples()[t.sample_in_output_order(6).unwrap()].is_sync);
        }
        let mut pts = 0;
        for i in 0..2 * dt.len() {
            let f = decoder.next().unwrap().unwrap();
            let n = i % dt.len();
            assert_eq!((f.index, f.pts, f.duration), (n, pts, dt[n]));
            assert!(f.image.bytes == color(n as u8).bytes);
            assert!(f.alpha.unwrap().bytes == alpha(n as u8).bytes);
            pts += u64::from(dt[n]);
        }
        assert!(decoder.next().is_none());
        let mut cursor = decoder.into_cursor();
        for i in (0..dt.len()).rev() {
            let f = cursor.seek_frame(i as u64).unwrap();
            let at_end = cursor.seek_timestamp(f.pts + u64::from(dt[i]) - 1).unwrap();
            assert_eq!(at_end.index, i);
            assert!(f.image.bytes == color(i as u8).bytes);
            assert!(at_end.alpha.unwrap().bytes == alpha(i as u8).bytes);
        }
    }
}

#[cfg(not(heif_av1))]
#[test]
fn high_depth_lossless_b_frames_preserve_alpha_after_a_keyframe() {
    // The right edge of the second GOP exercises full-pel motion search
    // on a single CTU column. An incorrect bitstream can still have valid PTS.
    let options = SequenceEncodingOptions {
        keyframe_interval: 11,
        ..lossless()
    };
    for (color, mono) in [
        (Format::I420p10, Format::I400p10),
        (Format::I420p12, Format::I400p12),
    ] {
        let mut encoder = SequenceEncoder::with_b_frames(options, 9).unwrap();
        let alpha = |i: usize| {
            let mut mask = plane(64, 64, mono, 0);
            for (pos, value) in mask.bytes.chunks_exact_mut(2).enumerate() {
                let j = 6144 + pos;
                let sample =
                    (j * 7 + (j / 64) * 19 + i * (3 + j % 9)) & ((1 << mono.bit_depth()) - 1);
                value.copy_from_slice(&(sample as u16).to_le_bytes());
            }
            mask
        };
        let frame = plane(64, 64, color, 7);
        let mut submit = |i| encoder.push_frame(&frame, Some(&alpha(i)), 40);
        match submit(0) {
            Err(EncodeError::UnsupportedBitDepth(_)) => continue,
            result => result.unwrap(),
        }
        for i in 1..25 {
            submit(i).unwrap();
        }
        let file = encoder.finish().unwrap();
        let mut decoder = SequenceDecoder::new(&file).unwrap();
        for i in 0..25 {
            let decoded = decoder.next().unwrap().unwrap();
            assert!(
                decoded.alpha.unwrap().bytes == alpha(i).bytes,
                "{mono:?} frame {i}"
            );
        }
        assert!(decoder.next().is_none());
    }
}

#[cfg(not(heif_av1))]
#[test]
fn lossless_b_frames_preserve_edges_and_drain_the_final_mini_gop() {
    // Single CTU column at x265's default size, including the minimum.
    for (w, h, b) in [
        (16, 16, 3),
        (16, 32, 4),
        (32, 32, 3),
        (64, 64, 3),
        (64, 64, 16),
    ] {
        let mut e = SequenceEncoder::with_b_frames(lossless(), b).unwrap();
        let source = |i: usize| {
            let mut f = plane(w, h, Format::I420, 0);
            for (j, v) in f.bytes.iter_mut().enumerate() {
                *v = (j * 7 + (j / w as usize) * 19 + i * (3 + j % 9)) as u8;
            }
            f
        };
        for i in 0..19 {
            e.push_frame(&source(i), None, 40).unwrap();
        }
        let data = e.finish().unwrap();
        let mut decoder = SequenceDecoder::new(&data).unwrap();
        assert!(decoder.track().samples().iter().any(|s| s.pts != s.dts));
        for i in 0..19 {
            let f = decoder.next().unwrap().unwrap();
            assert!(f.image.bytes == source(i).bytes, "{w}x{h} B={b} frame {i}");
        }
        assert!(decoder.next().is_none());
    }
    for count in [0, 1, 2] {
        let mut e = SequenceEncoder::with_b_frames(lossless(), count).unwrap();
        e.push_frame(&plane(64, 64, Format::I420, 8), None, 15)
            .unwrap();
        let data = e.finish().unwrap();
        let d = SequenceDecoder::new(&data).unwrap();
        assert_eq!(d.frame_count(), 1);
        assert!(!data.windows(4).any(|x| x == b"ctts"));
    }
}

#[cfg(not(heif_av1))]
#[test]
fn open_gop_restarts_skip_rasl_and_keep_reference_b_pictures() {
    let options = SequenceEncodingOptions {
        keyframe_interval: 8,
        plays: SequencePlays::Finite(2),
        ..lossless()
    };
    let dt = [
        40, 40, 17, 83, 31, 31, 31, 20, 41, 40, 40, 17, 83, 31, 31, 31, 20, 15, 19,
    ];
    let color = |i| plane(64, 64, Format::I420, i);
    let mask = |i| plane(64, 64, Format::I400, 127 - i);
    for ctts_version in [CttsVersion::V0, CttsVersion::V1] {
        let mut e = SequenceEncoder::with_gop(
            options,
            HevcGopOptions {
                b_frames: 3,
                open_gop: true,
                b_pyramid: true,
                ctts_version,
            },
        )
        .unwrap();
        for (i, &duration) in dt.iter().enumerate() {
            e.push_frame(&color(i as u8), Some(&mask(i as u8)), duration)
                .unwrap();
        }
        let file = e.finish().unwrap();
        let mut decoder = SequenceDecoder::with_playback(&file, 1, 2).unwrap();
        let track = decoder.track();
        let restart = [0, 8, 16].map(|rank| track.sample_in_output_order(rank).unwrap());
        assert!(restart[1] < 8 && restart[2] < 16);
        for t in [track, track.alpha_track().unwrap()] {
            let samples = t.samples();
            let first = t.composition_time(0).unwrap();
            assert_eq!(first > 0, ctts_version == CttsVersion::V0);
            assert_eq!(samples.iter().filter(|s| s.is_sync).count(), 3);
            for &index in &restart[1..] {
                assert!(samples[index].is_sync);
                assert_eq!(samples[index].bytes[4] >> 1, 21); // CRA
                let leading = &samples[index + 1..=t.output_index(index).unwrap()];
                assert!(leading.iter().any(|s| s.bytes[4] >> 1 == 9)); // reference RASL
                assert!(leading.iter().any(|s| s.bytes[4] >> 1 == 8)); // non-reference RASL
            }
        }
        let mut pts = 0;
        for i in 0..2 * dt.len() {
            let rank = i % dt.len();
            let f = decoder.next().unwrap().unwrap();
            assert_eq!((f.index, f.pts, f.duration), (rank, pts, dt[rank]));
            assert!(f.image.bytes == color(rank as u8).bytes);
            assert!(f.alpha.unwrap().bytes == mask(rank as u8).bytes);
            pts += u64::from(dt[rank]);
        }
        assert!(decoder.next().is_none());
        let mut cursor = decoder.into_cursor();
        for i in (0..2 * dt.len()).rev() {
            let rank = i % dt.len();
            let f = cursor.seek_frame(i as u64).unwrap();
            assert_eq!(cursor.last_seek_start(), Some(restart[rank / 8]));
            let last = cursor
                .seek_timestamp(f.pts + u64::from(dt[rank]) - 1)
                .unwrap();
            assert_eq!(last.index, rank);
            assert!(last.image.bytes == color(rank as u8).bytes);
            assert!(last.alpha.unwrap().bytes == mask(rank as u8).bytes);
            if i + 1 < 2 * dt.len() {
                let next = cursor.next().unwrap().unwrap();
                assert!(next.image.bytes == color(((i + 1) % dt.len()) as u8).bytes);
            }
        }
    }
}

#[cfg(not(heif_av1))]
#[test]
fn gop_options_reject_inconsistent_modes_and_preserve_the_low_delay_default() {
    for b_frames in [0, 1] {
        let gop = HevcGopOptions {
            b_frames,
            b_pyramid: true,
            ..Default::default()
        };
        assert!(SequenceEncoder::with_gop(lossless(), gop).is_err());
    }
    let gop = HevcGopOptions {
        open_gop: true,
        ..Default::default()
    };
    assert!(
        SequenceEncoder::with_gop(
            SequenceEncodingOptions {
                keyframe_interval: 1,
                ..lossless()
            },
            gop
        )
        .is_err()
    );
    let encode = |mut e: SequenceEncoder| {
        for i in 0..8 {
            e.push_frame(&plane(64, 64, Format::I420, i), None, 10)
                .unwrap();
        }
        e.finish().unwrap()
    };
    let opts = SequenceEncodingOptions {
        keyframe_interval: 4,
        ..lossless()
    };
    // Compare the actual random access points and decoded planes. Concurrent
    // x265 instances need not produce byte-identical compressed payloads.
    for (encoder, open) in [
        (SequenceEncoder::new(opts).unwrap(), false),
        (
            SequenceEncoder::with_gop(opts, Default::default()).unwrap(),
            false,
        ),
        (SequenceEncoder::with_gop(opts, gop).unwrap(), true),
    ] {
        let encoded = encode(encoder);
        let mut decoder = SequenceDecoder::new(&encoded).unwrap();
        let nal = (decoder.track().samples()[4].bytes[4] >> 1) & 0x3f;
        if open {
            assert_eq!(nal, 21); // CRA
        } else {
            assert!(matches!(nal, 19 | 20)); // IDR
        }
        for i in 0..8 {
            let frame = decoder.next().unwrap().unwrap();
            assert!(frame.image.bytes == plane(64, 64, Format::I420, i).bytes);
        }
        assert!(decoder.next().is_none());
        assert!(!encoded.windows(4).any(|s| s == b"ctts"));
    }
}

#[test]
fn independent_depth_prem_and_grid_cover_survive_seeks_and_layout_retries() {
    let opts = SequenceEncodingOptions {
        keyframe_interval: 8,
        plays: SequencePlays::Finite(2),
        ..lossless()
    };
    #[cfg(heif_av1)]
    let mut e = SequenceEncoder::new(opts).unwrap();
    #[cfg(not(heif_av1))]
    let mut e = SequenceEncoder::with_gop(
        opts,
        HevcGopOptions {
            b_frames: 3,
            open_gop: true,
            b_pyramid: true,
            ctts_version: CttsVersion::V0,
        },
    )
    .unwrap();
    let poster = crate::AlphaImage {
        color: plane(128, 64, Format::I420, 7),
        alpha: plane(128, 64, Format::I400p10, 11).bytes,
        alpha_bit_depth: 10,
        premultiplied: false,
    };
    let file = crate::encode_grid_planar_with_alpha(
        &poster,
        crate::GridEncodeOptions {
            color: EncodeMode::Lossless,
            tile_size: (64, 64),
            ..Default::default()
        },
    )
    .unwrap();
    assert!(e.set_encoded_cover(&file[..file.len() - 1]).is_err());
    e.set_encoded_cover(&file).unwrap();
    e.set_premultiplied(true).unwrap();
    let color = |i| plane(64, 64, Format::I420, i);
    let alpha = |i| plane(64, 64, Format::I400p10, i + 20);
    let depth = |i| plane(64, 64, Format::I400p12, i + 37);
    assert!(
        e.push_frame_with_depth(&color(0), None, Some(&depth(0)), 1)
            .is_err()
    );
    assert!(
        e.push_frame_with_depth(&color(0), Some(&alpha(0)), Some(&color(0)), 1)
            .is_err()
    );
    for i in 0..11 {
        if i == 1 {
            assert!(e.set_premultiplied(false).is_err());
            assert!(e.push_frame(&color(i), Some(&alpha(i)), 2).is_err());
            let mut bad = depth(i);
            bad.bytes.truncate(1);
            assert!(
                e.push_frame_with_depth(&color(i), Some(&alpha(i)), Some(&bad), 2)
                    .is_err()
            );
        }
        e.push_frame_with_depth(
            &color(i),
            Some(&alpha(i)),
            Some(&depth(i)),
            u32::from(i) + 12,
        )
        .unwrap();
    }
    let bytes = e.finish().unwrap();
    let cover = crate::decode_planar_with_alpha(&bytes).unwrap();
    assert!(!cover.premultiplied);
    assert!(cover.color.bytes == poster.color.bytes && cover.alpha == poster.alpha);
    let d = SequenceDecoder::with_playback(&bytes, 1, 2).unwrap();
    assert!(d.track().is_premultiplied());
    let mut c = d.into_cursor();
    for i in (0..22).rev() {
        let f = c.seek_frame(i).unwrap();
        let rank = (i % 11) as u8;
        assert!(f.premultiplied);
        assert!(f.image.bytes == color(rank).bytes);
        assert!(f.alpha.unwrap().bytes == alpha(rank).bytes);
        assert!(f.depth.unwrap().bytes == depth(rank).bytes);
        assert_eq!(f.duration, 12 + u32::from(rank));
    }
}

#[test]
fn premultiplied_cover_is_independent_of_a_depth_only_animation() {
    let mut e = SequenceEncoder::new(lossless()).unwrap();
    let poster = crate::AlphaImage {
        color: plane(64, 64, Format::I420, 1),
        alpha: plane(64, 64, Format::I400, 4).bytes,
        alpha_bit_depth: 8,
        premultiplied: true,
    };
    e.set_cover_with_alpha(&poster, EncodeMode::Lossless)
        .unwrap();
    let z = plane(64, 64, Format::I400p10, 2);
    let color = plane(64, 64, Format::I420, 3);
    e.push_frame_with_depth(&color, None, Some(&z), 11).unwrap();
    let file = e.finish().unwrap();
    let still = crate::decode_planar_with_alpha(&file).unwrap();
    assert!(still.premultiplied && still.alpha == poster.alpha);
    let mut d = SequenceDecoder::new(&file).unwrap();
    let f = d.next().unwrap().unwrap();
    assert!(f.alpha.is_none() && !f.premultiplied && f.depth.unwrap().bytes == z.bytes);
    assert!(d.next().is_none());
}

#[cfg(not(heif_av1))]
#[test]
fn lossless_low_delay_single_ctu_preserves_premultiplied_luma() {
    let mut encoder = SequenceEncoder::new(SequenceEncodingOptions {
        keyframe_interval: 4,
        ..lossless()
    })
    .unwrap();
    encoder.set_premultiplied(true).unwrap();
    let mut expected = Vec::new();
    for (i, dt) in [40, 40, 17, 83, 31, 31, 31, 20, 41].into_iter().enumerate() {
        let mut color = plane(64, 64, Format::I420p10, 0);
        let mut alpha = plane(64, 64, Format::I400p10, 0);
        for (j, sample) in color.bytes.chunks_exact_mut(2).enumerate() {
            let a = (j * 17 + i * 59) & 1023;
            let y = if j < 4096 {
                alpha.bytes[2 * j..2 * j + 2].copy_from_slice(&(a as u16).to_le_bytes());
                (((j * 7 + i * 37 + j / 64) & 1023) * a + 511) / 1023
            } else {
                512
            };
            sample.copy_from_slice(&(y as u16).to_le_bytes());
        }
        encoder.push_frame(&color, Some(&alpha), dt).unwrap();
        expected.push((color, alpha));
    }
    let file = encoder.finish().unwrap();
    let mut decoder = SequenceDecoder::new(&file).unwrap();
    for (color, alpha) in expected {
        let f = decoder.next().unwrap().unwrap();
        assert!(f.image.bytes == color.bytes);
        assert!(f.alpha.unwrap().bytes == alpha.bytes);
    }
    assert!(decoder.next().is_none());
}

#[test]
fn clipped_last_pass_with_auxiliaries_and_reordered_references() {
    use heif_core::{SequenceEdit, SequenceEditList};
    let options = SequenceEncodingOptions {
        plays: SequencePlays::Finite(2),
        keyframe_interval: 9,
        ..lossless()
    };
    #[cfg(heif_av1)]
    let mut encoder = SequenceEncoder::new(options).unwrap();
    #[cfg(not(heif_av1))]
    let mut encoder = SequenceEncoder::with_gop(
        options,
        HevcGopOptions {
            b_frames: 3,
            open_gop: false,
            b_pyramid: true,
            ctts_version: CttsVersion::V0,
        },
    )
    .unwrap();
    let edits = SequenceEditList::new(
        600,
        &[
            SequenceEdit {
                duration: 2,
                media_time: None,
                rate: 65536,
            },
            SequenceEdit {
                duration: 100,
                media_time: Some(10),
                rate: 98304,
            },
            SequenceEdit {
                duration: 7,
                media_time: Some(41),
                rate: 0,
            },
        ],
        Some(29),
    )
    .unwrap();
    encoder.set_edits(edits.clone()).unwrap();
    for i in 0..9 {
        encoder
            .push_frame_with_depth(
                &plane(64, 64, Format::I420, i),
                Some(&plane(64, 64, Format::I400, i + 30)),
                Some(&plane(64, 64, Format::I400p10, i + 60)),
                40,
            )
            .unwrap();
    }
    assert!(encoder.set_edits(edits).is_err());
    let file = encoder.finish().unwrap();
    let d = SequenceDecoder::with_playback(&file, 1, 5).unwrap();
    assert_eq!(d.track().presentation_timescale(), 3000);
    let mut c = d.into_cursor();
    assert_eq!(c.timescale(), 3000);
    #[cfg(heif_av1)]
    {
        let raw = SequenceDecoder::with_options(
            &file,
            crate::SequenceOptions {
                ignore_edit_list: true,
                ..Default::default()
            },
        )
        .unwrap();
        let mut raw = raw.into_cursor();
        assert_eq!(raw.timescale(), 1000);
        assert_eq!(raw.seek_timestamp(40).unwrap().sample_index, 1);
    }
    let expected = [0, 1, 2, 3, 4, 5, 6, 1, 0, 1];
    for i in expected {
        let f = c.next().unwrap().unwrap();
        assert!(f.image.bytes == plane(64, 64, Format::I420, i).bytes);
        assert!(f.alpha.unwrap().bytes == plane(64, 64, Format::I400, i + 30).bytes);
        assert!(f.depth.unwrap().bytes == plane(64, 64, Format::I400p10, i + 60).bytes);
    }
    assert!(c.next().is_none());
    assert_eq!(c.seek_frame(8).unwrap().pts, 555);
    for pts in [0, 9, 545, 554, 690, u64::MAX] {
        assert!(c.seek_timestamp(pts).is_err());
    }
    assert!(c.seek_frame(10).is_err());
    let last = c.next().unwrap().unwrap();
    assert_eq!((last.pts, last.duration), (615, 75));
    assert_eq!(c.seek_timestamp(689).unwrap().index, 1);
    assert!(c.next().is_none());
    assert_eq!(SequenceDecoder::new(&file).unwrap().count(), 8);
}

#[test]
fn playback_limit_counts_only_the_visible_part_of_the_final_pass() {
    use heif_core::{SequenceEdit, SequenceEditList};
    // Two full passes would overflow u64, but the second ends inside frame 0.
    let pass = 1u64 << 63;
    let make = |plays, tail| {
        let mut e = SequenceEncoder::new(SequenceEncodingOptions {
            plays,
            ..lossless()
        })
        .unwrap();
        let edits = [
            SequenceEdit {
                duration: 4,
                media_time: Some(0),
                rate: 65536,
            },
            SequenceEdit {
                duration: pass - 4,
                media_time: None,
                rate: 65536,
            },
        ];
        e.set_edits(SequenceEditList::new(1000, &edits, tail).unwrap())
            .unwrap();
        e.push_frame(&plane(64, 64, Format::I420, 1), None, 4)
            .unwrap();
        e.finish().unwrap()
    };
    let bytes = make(SequencePlays::Finite(2), Some(2));
    let mut cursor = SequenceDecoder::with_playback(&bytes, 1, 2)
        .unwrap()
        .into_cursor();
    let last = cursor.seek_timestamp(pass + 1).unwrap();
    assert_eq!((last.pts, last.duration), (pass, 2));
    assert!(cursor.seek_timestamp(pass + 2).is_err());
    assert!(cursor.next().is_none());
    let bytes = make(SequencePlays::Infinite, None);
    assert!(matches!(
        SequenceDecoder::with_playback(&bytes, 1, 2),
        Err(crate::DecodeError::Limit)
    ));
}

#[test]
fn switching_descriptions_reconfigures_each_stream_independently() {
    use heif_core::SequenceDescriptions;
    let mut files = Vec::new();
    for (color, alpha) in [
        (Format::I420, Format::I400),
        (Format::I420p10, Format::I400p10),
    ] {
        let mut enc = SequenceEncoder::new(SequenceEncodingOptions {
            keyframe_interval: 1,
            ..lossless()
        })
        .unwrap();
        for i in 0..6 {
            enc.push_frame(
                &plane(64, 64, color, i),
                Some(&plane(64, 64, alpha, i + 30)),
                40,
            )
            .unwrap();
        }
        files.push(enc.finish().unwrap());
    }
    let decoders = files
        .iter()
        .map(|f| SequenceDecoder::new(f).unwrap())
        .collect::<Vec<_>>();
    let mut w = SequenceWriter::new(64, 64, 1000, SequencePlays::Finite(1), ENCODE_COLOR).unwrap();
    let pictures = [1, 1, 2, 2, 1, 1];
    let alpha = [1, 2, 2, 1, 1, 2];
    for i in 0..6 {
        w.push_sample(
            decoders[pictures[i] as usize - 1].track().samples()[i].bytes,
            40,
            true,
        )
        .unwrap();
        w.push_alpha(
            decoders[alpha[i] as usize - 1]
                .track()
                .alpha_track()
                .unwrap()
                .samples()[i]
                .bytes,
            true,
        )
        .unwrap();
    }
    let configs = |aux: bool| {
        decoders
            .iter()
            .map(|d| {
                let t = if aux {
                    d.track().alpha_track().unwrap()
                } else {
                    d.track()
                };
                #[cfg(heif_av1)]
                let c = SequenceConfig::Avif(t.av1_config);
                #[cfg(not(heif_av1))]
                let c = SequenceConfig::Heic(t.hevc_config);
                c
            })
            .collect::<Vec<_>>()
    };
    let bytes = w
        .finish_with_descriptions(
            SequenceDescriptions {
                configs: &configs(false),
                indices: &pictures,
            },
            Some(SequenceDescriptions {
                configs: &configs(true),
                indices: &alpha,
            }),
            None,
        )
        .unwrap();
    #[cfg(heif_av1)]
    let d = SequenceDecoder::with_options(
        &bytes,
        crate::SequenceOptions {
            threads: 4,
            frame_delay: 4,
            ..Default::default()
        },
    )
    .unwrap();
    #[cfg(not(heif_av1))]
    let d = SequenceDecoder::with_threads(&bytes, 4).unwrap();
    let mut cursor = d.into_cursor();
    let verify = |i: usize, f: crate::SequenceFrame| {
        let color = if pictures[i] == 1 {
            Format::I420
        } else {
            Format::I420p10
        };
        let mask = if alpha[i] == 1 {
            Format::I400
        } else {
            Format::I400p10
        };
        assert!(f.image.bytes == plane(64, 64, color, i as u8).bytes);
        assert!(f.alpha.unwrap().bytes == plane(64, 64, mask, i as u8 + 30).bytes);
    };
    for i in 0..6 {
        verify(i, cursor.next().unwrap().unwrap())
    }
    for i in (0..6).rev() {
        verify(i, cursor.seek_frame(i as u64).unwrap())
    }
}

#[test]
fn track_selection_preserves_each_groups_own_auxiliaries_and_clock() {
    use heif_core::{MetadataSample, SequenceMovie, SequenceMuxer, VisualHandler};
    let mut mux = SequenceMuxer::new(1000).unwrap();
    let mut ids = Vec::new();
    for (handler, hz, seed) in [
        (VisualHandler::Video, 2000, 1),
        (VisualHandler::Picture, 1000, 21),
    ] {
        let mut e = SequenceEncoder::new(SequenceEncodingOptions {
            timescale: hz,
            alpha: EncodeMode::Lossless,
            ..lossless()
        })
        .unwrap();
        for i in 0..3 {
            e.push_frame_with_depth(
                &plane(64, 64, Format::I420, seed + i),
                Some(&plane(64, 64, Format::I400, seed + i + 6)),
                Some(&plane(64, 64, Format::I400, seed + i + 12)),
                40,
            )
            .unwrap();
        }
        ids.push(e.finish_into(&mut mux, handler).unwrap());
    }
    assert_eq!(ids, [1, 4]);
    let m = mux
        .add_uri_track(
            "urn:test:packet",
            1000,
            &[MetadataSample {
                bytes: b"\x00a\xff",
                duration: 70,
            }],
        )
        .unwrap();
    for &id in &ids {
        mux.add_reference(m, *b"cdsc", id).unwrap();
    }
    let bytes = mux.finish().unwrap();
    let dir = SequenceMovie::parse(&bytes).unwrap();
    assert_eq!((dir.duration, dir.tracks().len()), (120, 7));
    assert_eq!(dir.track(0).unwrap().id, 1);
    assert_eq!(dir.samples(m).unwrap()[0].bytes, b"\x00a\xff");
    assert!(SequenceDecoder::new(&bytes).is_err());
    assert!(SequenceDecoder::with_track(&bytes, m, 1, 1).is_err());
    for (id, seed, hz) in [(0, 1, 2000), (4, 21, 1000)] {
        let decoder = SequenceDecoder::with_track(&bytes, id, 2, 1).unwrap();
        let base = decoder.track().id;
        assert_eq!(base, id.max(1));
        assert_eq!(decoder.timescale(), hz);
        let mut cursor = decoder.into_cursor();
        let last = cursor.seek_timestamp(119).unwrap();
        assert!(last.image.bytes == plane(64, 64, Format::I420, seed + 2).bytes);
        let mask = last.alpha.unwrap().bytes;
        let depth = last.depth.unwrap().bytes;
        assert!(mask == plane(64, 64, Format::I400, seed + 8).bytes);
        assert!(depth == plane(64, 64, Format::I400, seed + 14).bytes);
        for (aux, expected) in [(base + 1, mask), (base + 2, depth)] {
            let frame = SequenceDecoder::with_track(&bytes, aux, 1, 1)
                .unwrap()
                .into_cursor()
                .seek_frame(2)
                .unwrap();
            assert!(frame.image.bytes == expected);
            assert!(frame.alpha.is_none() && frame.depth.is_none());
        }
    }
}

#[cfg(heif_av1)]
#[test]
fn av1_independent_composition_maps_follow_the_same_display_clock() {
    use heif_core::{CttsVersion, SequenceEdit, SequenceEditList};
    let mut e = SequenceEncoder::new(SequenceEncodingOptions {
        keyframe_interval: 4,
        ..lossless()
    })
    .unwrap();
    for i in 0..8 {
        e.push_frame_with_depth(
            &plane(64, 64, Format::I420, i),
            Some(&plane(64, 64, Format::I400, i + 10)),
            Some(&plane(64, 64, Format::I400, i + 20)),
            40,
        )
        .unwrap();
    }
    let src = e.finish().unwrap();
    let decoder = SequenceDecoder::new(&src).unwrap();
    let t = decoder.track();
    let alpha = t.alpha_track().unwrap();
    let depth = t.depth_track().unwrap();
    let mapping = [0, 3, 1, 2, 4, 6, 7, 5];
    let a = [0, 2, 3, 1, 4, 5, 7, 6];
    let d = [0, 1, 2, 3, 4, 7, 6, 5];
    for version in [CttsVersion::V0, CttsVersion::V1] {
        let mut w =
            SequenceWriter::new(64, 64, 1000, SequencePlays::Finite(1), ENCODE_COLOR).unwrap();
        w.set_ctts_version(version);
        w.set_edits(
            SequenceEditList::new(
                1000,
                &[SequenceEdit::reverse(320, 320, 65536).unwrap()],
                None,
            )
            .unwrap(),
        );
        for i in 0..8 {
            let s = t.samples()[i];
            let x = alpha.samples()[i];
            let y = depth.samples()[i];
            w.push_sample_at(s.bytes, 40, s.is_sync, mapping[i])
                .unwrap();
            w.push_alpha_at(x.bytes, x.is_sync, a[i]).unwrap();
            w.push_depth_at(y.bytes, y.is_sync, d[i]).unwrap();
        }
        let config = SequenceConfig::Avif;
        let data = w
            .finish_with_depth(
                config(t.av1_config),
                Some(config(alpha.av1_config)),
                Some(config(depth.av1_config)),
            )
            .unwrap();
        let mut c = SequenceDecoder::with_options(
            &data,
            crate::SequenceOptions {
                frame_delay: 4,
                threads: 4,
                ..Default::default()
            },
        )
        .unwrap()
        .into_cursor();
        let verify = |i: usize, f: crate::SequenceFrame| {
            let physical =
                |order: [usize; 8]| order.iter().position(|&k| k == 7 - i).unwrap() as u8;
            assert_eq!(
                (f.pts, f.duration, f.sample_index),
                (40 * i as u64, 40, physical(mapping) as usize)
            );
            assert!(f.image.bytes == plane(64, 64, Format::I420, physical(mapping)).bytes);
            assert!(f.alpha.unwrap().bytes == plane(64, 64, Format::I400, physical(a) + 10).bytes);
            assert!(f.depth.unwrap().bytes == plane(64, 64, Format::I400, physical(d) + 20).bytes);
        };
        for i in 0..8 {
            verify(i, c.next().unwrap().unwrap());
        }
        assert!(c.next().is_none());
        for i in (0..8).rev() {
            verify(i, c.seek_timestamp(40 * i as u64 + 39).unwrap());
        }
        let mut raw = SequenceDecoder::with_options(
            &data,
            crate::SequenceOptions {
                ignore_edit_list: true,
                ..Default::default()
            },
        )
        .unwrap()
        .into_cursor();
        for i in 0..8 {
            let f = raw.seek_timestamp(i * 40).unwrap();
            assert_eq!((f.sample_index, f.pts), (i as usize, i * 40));
        }
    }
}

#[cfg(not(heif_av1))]
#[test]
fn reverse_b_frames_replay_the_required_physical_prefix() {
    use heif_core::{SequenceEdit, SequenceEditList};
    let mut e = SequenceEncoder::with_b_frames(
        SequenceEncodingOptions {
            keyframe_interval: 6,
            ..lossless()
        },
        2,
    )
    .unwrap();
    e.set_edits(
        SequenceEditList::new(
            1000,
            &[SequenceEdit::reverse(480, 480, 65536).unwrap()],
            None,
        )
        .unwrap(),
    )
    .unwrap();
    for i in 0..12 {
        e.push_frame(&plane(64, 64, Format::I420p10, i), None, 40)
            .unwrap();
    }
    let data = e.finish().unwrap();
    let mut c = SequenceDecoder::new(&data).unwrap().into_cursor();
    assert!(c.track().has_composition_offsets());
    for i in 0..12 {
        let f = c.next().unwrap().unwrap();
        assert_eq!(f.pts, u64::from(i) * 40);
        assert!(f.image.bytes == plane(64, 64, Format::I420p10, 11 - i).bytes);
    }
    for i in 0..12 {
        let f = c.seek_frame(i).unwrap();
        assert!(f.image.bytes == plane(64, 64, Format::I420p10, 11 - i as u8).bytes);
    }
}

#[test]
fn profile_null_alpha_defaults_match_explicit_on() {
    use heif_core::{SequenceMovie, VisualHandler::Picture};
    let encode = |save: Option<bool>, aux: bool| {
        let profile = save.map(|save_alpha_channel| SequenceProfile {
            save_alpha_channel,
            ..Default::default()
        });
        let mut enc = SequenceEncoder::with_profile(
            SequenceEncodingOptions::libheif_defaults(),
            Picture,
            profile.as_ref(),
        )
        .unwrap();
        let mask = plane(64, 64, Format::I400, 1);
        enc.push_frame(&plane(64, 64, Format::I420, 2), aux.then_some(&mask), 1000)
            .unwrap();
        enc.finish().unwrap()
    };
    let plain = encode(None, false);
    let null = encode(None, true);
    let disabled = encode(Some(false), true);
    assert!(null == encode(Some(true), true));
    assert!(null != disabled && plain == disabled);
    for (file, count) in [(&plain, 1), (&null, 2), (&disabled, 1)] {
        let movie = SequenceMovie::parse(file).unwrap();
        assert_eq!(movie.tracks().len(), count);
        assert_eq!(movie.track(0).unwrap().timescale, 90_000);
    }
}

#[test]
fn profile_version_bounds_gop_and_video_handler() {
    use heif_core::{SequenceMovie, VisualHandler::*};
    let mut p = SequenceProfile {
        version: 1,
        save_alpha_channel: false,
        keyframe_distance_min: 8,
        keyframe_distance_max: 3,
        content_kind: SequenceContentKind::ImageSequence,
        ..Default::default()
    };
    let v1 = SequenceEncoder::with_profile(lossless(), Video, Some(&p))
        .unwrap()
        .profile()
        .unwrap();
    assert_eq!(v1.content_kind, SequenceContentKind::Video);
    assert!(v1.save_alpha_channel);
    assert_eq!(v1.keyframe_distance_min, 0);
    p.version = 2;
    assert!(SequenceEncoder::with_profile(lossless(), Video, Some(&p)).is_err());
    p.keyframe_distance_min = 3;
    for gop in [
        SequenceGop::IntraOnly,
        SequenceGop::LowDelay,
        SequenceGop::Unrestricted,
    ] {
        p.gop_structure = gop;
        let mut enc = SequenceEncoder::with_profile(lossless(), Video, Some(&p)).unwrap();
        for i in 0..8 {
            enc.push_frame(&plane(64, 64, Format::I420, i), None, 7)
                .unwrap();
        }
        let data = enc.finish().unwrap();
        let m = SequenceMovie::parse(&data).unwrap();
        assert_eq!(m.track(0).unwrap().handler, *b"vide");
        let samples = m.samples(0).unwrap();
        let sync = samples
            .iter()
            .enumerate()
            .filter_map(|(i, s)| s.is_sync.then_some(i))
            .collect::<Vec<_>>();
        assert_eq!(
            sync,
            if gop == SequenceGop::IntraOnly {
                (0..8).collect()
            } else {
                vec![0, 3, 6]
            }
        );
        let decoder = SequenceDecoder::with_libheif_options(
            &data,
            heif_core::SequenceDecodingOptions {
                num_codec_threads: 1,
                ..Default::default()
            },
        )
        .unwrap();
        let frames = decoder.collect::<Result<Vec<_>, _>>().unwrap();
        assert_eq!(frames.len(), 8);
        for (i, f) in frames.iter().enumerate() {
            assert!(f.image.bytes == plane(64, 64, Format::I420, i as u8).bytes);
        }
    }
}

#[test]
fn profile_mixed_depth_and_frame_dimensions() {
    use heif_core::VisualHandler::Video;
    for (fmt, wrong) in [
        (Format::I420p10, Format::I420),
        (Format::I420, Format::I420p10),
    ] {
        let mut encoder = SequenceEncoder::with_profile(lossless(), Video, None).unwrap();
        let image = plane(128, 64, fmt, 0);
        let submitted = encoder.push_frame(&image, None, 1);
        #[cfg(not(heif_av1))]
        if matches!(submitted, Err(EncodeError::UnsupportedBitDepth(10))) {
            continue;
        }
        submitted.unwrap();
        for (w, h, f) in [
            (128, 64, wrong),
            (64, 64, fmt),
            (128, 128, fmt),
            (64, 128, fmt),
        ] {
            assert!(matches!(
                encoder.push_frame(&plane(w, h, f, 1), None, 1),
                Err(EncodeError::Invalid(_))
            ));
        }
        encoder.push_frame(&image, None, 1).unwrap();
        let data = encoder.finish().unwrap();
        assert_eq!(SequenceDecoder::new(&data).unwrap().frame_count(), 2);
    }
}

#[test]
fn ignore_edit_list_and_preserve_per_frame_color() {
    use heif_core::{SequenceDecodingOptions, VisualHandler::Picture};
    let mut enc = SequenceEncoder::with_profile(
        SequenceEncodingOptions {
            plays: SequencePlays::Finite(2),
            ..lossless()
        },
        Picture,
        None,
    )
    .unwrap();
    for time in [100, 250, 400] {
        enc.push_frame(&plane(64, 64, Format::I420, 2), None, time)
            .unwrap();
    }
    let file = enc.finish().unwrap();
    let auto = SequenceDecoder::with_libheif_options(&file, Default::default()).unwrap();
    assert_eq!(auto.collect::<Result<Vec<_>, _>>().unwrap().len(), 3);
    for limits in [
        heif_core::SequenceLimits {
            max_sequence_frames: 2,
            ..Default::default()
        },
        heif_core::SequenceLimits {
            max_index_bytes: 1,
            ..Default::default()
        },
    ] {
        assert!(
            SequenceDecoder::with_libheif_options(
                &file,
                SequenceDecodingOptions {
                    limits,
                    ..Default::default()
                }
            )
            .is_err()
        );
    }
    for ignore_sequence_editlist in [true, false] {
        let opts = SequenceDecodingOptions {
            num_codec_threads: 1,
            max_plays: 3,
            ignore_sequence_editlist,
            ..Default::default()
        };
        let d = SequenceDecoder::with_libheif_options(&file, opts).unwrap();
        let times: Vec<_> = d
            .map(|f| {
                let f = f.unwrap();
                assert_eq!(f.image.source_color, ENCODE_COLOR);
                f.duration
            })
            .collect();
        assert_eq!(
            times,
            [100, 250, 400].repeat(if ignore_sequence_editlist { 1 } else { 2 })
        );
    }
}

#[cfg(heif_av1)]
#[test]
fn drain_vfr_descriptions_before_repeating() {
    use heif_core::{SequenceDecodingOptions, SequenceDescriptions};
    let times = [100, 250, 400];
    let mut enc = SequenceEncoder::new(SequenceEncodingOptions {
        keyframe_interval: 1,
        ..lossless()
    })
    .unwrap();
    for (i, dt) in times.iter().enumerate() {
        enc.push_frame(&plane(64, 64, Format::I420, i as u8), None, *dt)
            .unwrap();
    }
    let file = enc.finish().unwrap();
    let original = SequenceDecoder::new(&file).unwrap();
    let config = SequenceConfig::Avif(original.track().av1_config);
    for indices in [[1, 1, 1], [1, 2, 2]] {
        for plays in [1, 2] {
            let mut w =
                SequenceWriter::new(64, 64, 1000, SequencePlays::Finite(plays), ENCODE_COLOR)
                    .unwrap();
            for (sample, dt) in original.track().samples().iter().zip(times) {
                w.push_sample(sample.bytes, dt, true).unwrap();
            }
            let bytes = w
                .finish_with_descriptions(
                    SequenceDescriptions {
                        configs: &[config, config],
                        indices: &indices,
                    },
                    None,
                    None,
                )
                .unwrap();
            for ignore_sequence_editlist in [true, false] {
                let frames = SequenceDecoder::with_libheif_options(
                    &bytes,
                    SequenceDecodingOptions {
                        ignore_sequence_editlist,
                        max_plays: 2,
                        num_codec_threads: 1,
                        ..Default::default()
                    },
                )
                .unwrap();
                let got = frames
                    .enumerate()
                    .map(|(i, f)| {
                        let f = f.unwrap();
                        assert!(f.image.bytes == plane(64, 64, Format::I420, (i % 3) as u8).bytes);
                        f.duration
                    })
                    .collect::<Vec<_>>();
                assert_eq!(
                    got,
                    times.repeat(if ignore_sequence_editlist {
                        1
                    } else {
                        plays as usize
                    })
                );
            }
        }
    }
}

#[cfg(not(heif_av1))]
#[test]
fn high_depth_intra_default_is_scoped_to_libheif_profiles() {
    use heif_core::{SequenceMovie, VisualHandler::Picture};
    'formats: for format in [Format::I420p10, Format::I420p12] {
        for (profile, expected) in [
            (None, vec![0]),
            (Some(SequenceProfile::default()), vec![0, 1, 2, 3]),
            (
                Some(SequenceProfile {
                    keyframe_distance_max: 3,
                    ..Default::default()
                }),
                vec![0, 3],
            ),
        ] {
            let mut encoder = match profile.as_ref() {
                Some(p) => SequenceEncoder::with_profile(lossless(), Picture, Some(p)),
                None => SequenceEncoder::new(SequenceEncodingOptions {
                    keyframe_interval: 30,
                    ..lossless()
                }),
            }
            .unwrap();
            for i in 0..4 {
                let result = encoder.push_frame(&plane(64, 64, format, i), None, 40);
                if i == 0 && matches!(result, Err(EncodeError::UnsupportedBitDepth(_))) {
                    continue 'formats;
                }
                result.unwrap();
            }
            let bytes = encoder.finish().unwrap();
            let dir = SequenceMovie::parse(&bytes).unwrap();
            let sync = dir
                .samples(0)
                .unwrap()
                .iter()
                .enumerate()
                .filter_map(|(i, s)| s.is_sync.then_some(i))
                .collect::<Vec<_>>();
            assert_eq!(sync, expected);
            for (i, frame) in SequenceDecoder::new(&bytes).unwrap().enumerate() {
                assert!(frame.unwrap().image.bytes == plane(64, 64, format, i as u8).bytes);
            }
        }
    }
}

#[cfg(heif_alt)]
#[test]
fn alternative_decoder_flushes_across_runs_and_plays() {
    use heif_core::{SequenceDecodingOptions, SequenceDescriptions};
    for info in crate::available_decoders().filter(|d| d.backend != crate::backend::DEFAULT) {
        for layout in ["short", "inter", "switch"] {
            let times: &[u32] = if layout == "short" {
                &[100]
            } else {
                &[100, 250, 400]
            };
            let mut enc = SequenceEncoder::new(SequenceEncodingOptions {
                keyframe_interval: if layout == "switch" { 1 } else { 8 },
                ..lossless()
            })
            .unwrap();
            for (i, &dt) in times.iter().enumerate() {
                enc.push_frame(&plane(64, 64, Format::I420, i as u8), None, dt)
                    .unwrap();
            }
            let file = enc.finish().unwrap();
            let src = SequenceDecoder::new(&file).unwrap();
            #[cfg(heif_av1)]
            let config = SequenceConfig::Avif(src.track().av1_config);
            #[cfg(not(heif_av1))]
            let config = SequenceConfig::Heic(src.track().hevc_config);
            for plays in [1, 2] {
                let mut w =
                    SequenceWriter::new(64, 64, 1000, SequencePlays::Finite(plays), ENCODE_COLOR)
                        .unwrap();
                for (s, &dt) in src.track().samples().iter().zip(times) {
                    w.push_sample(s.bytes, dt, s.is_sync).unwrap();
                }
                let bytes = if layout == "switch" {
                    w.finish_with_descriptions(
                        SequenceDescriptions {
                            configs: &[config, config],
                            indices: &[1, 2, 2],
                        },
                        None,
                        None,
                    )
                    .unwrap()
                } else {
                    w.finish(config, None).unwrap()
                };
                for ignore_sequence_editlist in [false, true] {
                    let opts = SequenceDecodingOptions {
                        num_codec_threads: 4,
                        max_plays: 2,
                        ignore_sequence_editlist,
                        ..Default::default()
                    };
                    let mut d = SequenceDecoder::with_backend(&bytes, opts, info.backend).unwrap();
                    let mut pts = 0;
                    for pass in 0..if ignore_sequence_editlist { 1 } else { plays } {
                        for (i, &dt) in times.iter().enumerate() {
                            let f = d.next().unwrap().unwrap();
                            assert_eq!(
                                (u64::from(f.play_index), f.index, f.pts, f.duration),
                                (pass, i, pts, dt)
                            );
                            assert!(f.image.bytes == plane(64, 64, Format::I420, i as u8).bytes);
                            pts += u64::from(dt);
                        }
                    }
                    assert!(d.next().is_none() && d.next().is_none());
                    let mut cursor = d.into_cursor();
                    assert_eq!(cursor.seek_frame(0).unwrap().pts, 0);
                    assert_eq!(
                        cursor.seek_timestamp(pts - 1).unwrap().duration,
                        *times.last().unwrap()
                    );
                }
            }
        }
    }
}

#[cfg(heif_alt)]
#[test]
fn alternative_still_decoders_preserve_planes() {
    for format in [
        Format::I400,
        Format::I420,
        Format::I422,
        Format::I444,
        Format::I400p10,
        Format::I420p10,
        Format::I422p10,
        Format::I444p10,
        Format::I400p12,
        Format::I420p12,
        Format::I422p12,
        Format::I444p12,
    ] {
        let input = plane(64, 64, format, 9);
        let file = match crate::encode_planar(&input, EncodeMode::Lossless) {
            Ok(f) => f,
            #[cfg(not(heif_av1))]
            Err(EncodeError::UnsupportedBitDepth(_)) => continue,
            Err(err) => panic!("{format:?}: {err}"),
        };
        let default = crate::decode_planar(&file).unwrap();
        for d in crate::available_decoders().filter(|d| d.backend != crate::backend::DEFAULT) {
            let image = crate::decode_planar_with_backend(&file, 2, d.backend)
                .unwrap_or_else(|e| panic!("{format:?} {d:?}: {e}"));
            assert_eq!(
                (image.format, image.source_color),
                (default.format, default.source_color)
            );
            assert!(image.bytes == default.bytes, "{d:?} {format:?}");
            assert!(
                crate::decode_planar_with_backend(&file[..file.len() / 2], 2, d.backend).is_err()
            );
        }
    }
}

#[cfg(heif_alt)]
#[test]
fn alternative_single_packet_drain() {
    // Some implementations return the frame immediately, others retain it
    // until EOF. Require exactly one output and a terminal state in both cases.
    use crate::{backend, rgba};
    let input = plane(64, 64, Format::I420, 7);
    let file = crate::encode_planar(&input, EncodeMode::Lossless).unwrap();
    let rgba::OpaqueImage::Coded(item) = rgba::opaque_image(&file, None, 1).unwrap() else {
        panic!("expected coded item")
    };
    for info in crate::available_decoders().filter(|d| d.backend != backend::DEFAULT) {
        for threads in [1, 4] {
            let mut d = backend::Decoder::new(info.backend, threads, crate::MAX_PIXELS).unwrap();
            assert!(d.receive().unwrap().is_none());
            #[cfg(heif_av1)]
            crate::with_packet(&item, info.backend, |packet, _, config| {
                d.send_av1(packet, 17, config)
            })
            .unwrap();
            #[cfg(not(heif_av1))]
            {
                let mut packet = Vec::new();
                crate::hevc::submit(&item, |nal| backend::append_nal(&mut packet, nal)).unwrap();
                d.packet(&packet, 17).unwrap();
            }
            let mut outputs = [0, 0];
            for (phase, n) in outputs.iter_mut().enumerate() {
                if phase == 1 {
                    d.drain().unwrap();
                }
                while let Some(f) = d.receive().unwrap() {
                    assert_eq!(f.index().unwrap(), 17);
                    assert!(
                        f.view((64, 64), input.format, item.color)
                            .unwrap()
                            .to_planar()
                            .unwrap()
                            .bytes
                            == input.bytes
                    );
                    *n += 1;
                    assert_eq!(*n, 1);
                }
            }
            eprintln!(
                "{} threads={threads} before_eof={} after_eof={}",
                info.implementation, outputs[0], outputs[1]
            );
            assert_eq!(outputs[0] + outputs[1], 1);
            assert!(d.drain().is_err());
            assert!(d.packet(&[0], 18).is_err());
        }
    }
}

#[test]
fn alternative_encoders_reject_mixed_sizes_without_advancing() {
    #[cfg(heif_av1)]
    let backends = [EncoderBackend::Rav1e, EncoderBackend::Svt];
    #[cfg(not(heif_av1))]
    let backends = [EncoderBackend::Kvazaar];
    for backend in backends.into_iter().filter(|b| b.available()) {
        // libheif tests/encode.cc (kvazaar encodes monochrome images).
        #[cfg(not(heif_av1))]
        {
            let mut gray = plane(128, 128, Format::I400, 0);
            for (i, p) in gray.bytes.iter_mut().enumerate() {
                *p = (i % 128 + i / 128) as u8;
            }
            let file = encode_planar_with_backend(&gray, EncodeMode::Lossy(50), 1, backend.into())
                .unwrap();
            let primary = heif_core::PrimaryItem::parse(&file).unwrap();
            assert_eq!((primary.width, primary.height), (128, 128));
            assert_eq!(crate::decode_planar(&file).unwrap().format, Format::I400);
        }
        // libheif tests/sequence_mixed_frame_size.cc. Both valid frames
        // must survive the three rejected submissions and drain.
        let mut enc =
            SequenceEncoder::with_profile(Default::default(), VisualHandler::Video, None).unwrap();
        enc.set_backends(backend.into(), Default::default())
            .unwrap();
        let gray = |w, h| {
            let mut p = plane(w, h, Format::I420, 0);
            p.bytes.fill(128);
            p
        };
        let frame = gray(128, 64);
        enc.push_frame(&frame, None, 100).unwrap();
        for (w, h) in [(64, 64), (128, 128), (64, 128)] {
            assert!(matches!(
                enc.push_frame(&gray(w, h), None, 100),
                Err(EncodeError::Invalid("sequence layout change"))
            ));
        }
        enc.push_frame(&frame, None, 100).unwrap();
        let movie = enc.finish().unwrap();
        let frames = SequenceDecoder::new(&movie)
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        assert_eq!(frames.len(), 2);
        assert!(
            frames
                .iter()
                .all(|f| (f.image.width, f.image.height) == (128, 64))
        );
    }
}

#[test]
#[cfg(not(heif_av1))]
fn per_track_gops_drain_even_when_two_consecutive_inputs_return_no_output() {
    let opts = SequenceEncodingOptions {
        keyframe_interval: 9,
        plays: SequencePlays::Finite(2),
        ..lossless()
    };
    let gop = |b_frames, b_pyramid, open_gop, ctts_version| HevcGopOptions {
        b_frames,
        b_pyramid,
        open_gop,
        ctts_version,
    };
    for bad in [
        gop(2, true, false, CttsVersion::V0),
        gop(1, true, false, CttsVersion::V1),
        gop(8, false, true, CttsVersion::V1),
    ] {
        assert!(
            SequenceEncoder::with_track_gops(opts, Default::default(), bad, Default::default())
                .is_err()
        );
        assert!(
            SequenceEncoder::with_track_gops(opts, Default::default(), Default::default(), bad)
                .is_err()
        );
    }
    for (version, open, count, reverse) in [
        (CttsVersion::V1, true, 18u8, false),
        (CttsVersion::V0, false, 14, true),
        (CttsVersion::V1, false, 2, true),
        (CttsVersion::V0, true, 1, false),
    ] {
        let mut a = gop(5, true, open, version);
        let mut b = gop(2, false, !open, version);
        if reverse {
            std::mem::swap(&mut a, &mut b);
        }
        let mut e =
            SequenceEncoder::with_track_gops(opts, a, b, gop(0, false, false, version)).unwrap();
        let main = |i| plane(64, 64, Format::I420, i);
        let alpha = |i| plane(64, 64, Format::I400, i + 20);
        let depth = |i| plane(64, 64, Format::I400p10, i + 40);
        let duration = |i| 10 + u32::from(i) * 3;
        for i in 0..count {
            e.push_frame_with_depth(&main(i), Some(&alpha(i)), Some(&depth(i)), duration(i))
                .unwrap();
            if i < 2 {
                let s = e.state.as_ref().unwrap();
                assert_eq!(
                    (s.picture.received, s.alpha.as_ref().unwrap().received),
                    (0, 0)
                );
            }
        }
        let movie = e.finish().unwrap();
        let decoder = SequenceDecoder::with_playback(&movie, 1, 2).unwrap();
        let t = decoder.track();
        if count > 9 {
            let order = |t: &heif_core::HeicTrack<'_>| {
                (0..usize::from(count))
                    .map(|i| t.frame_timing(i).unwrap().sample_index)
                    .collect::<Vec<_>>()
            };
            let identity = (0..usize::from(count)).collect::<Vec<_>>();
            let alpha_order = order(t.alpha_track().unwrap());
            assert_ne!(order(t), alpha_order);
            assert_ne!(order(t), identity);
            assert_ne!(alpha_order, identity);
            assert_eq!(order(t.depth_track().unwrap()), identity);
        }
        let mut cursor = decoder.into_cursor();
        let check = |f: crate::SequenceFrame, i: u8| {
            assert_eq!(f.duration, duration(i));
            assert!(f.image.bytes == main(i).bytes);
            assert!(f.alpha.unwrap().bytes == alpha(i).bytes);
            assert!(f.depth.unwrap().bytes == depth(i).bytes);
        };
        for i in (0..count).cycle().take(usize::from(count) * 2) {
            check(cursor.next().unwrap().unwrap(), i);
        }
        assert!(cursor.next().is_none());
        assert!(cursor.next().is_none());
        for i in (0..count * 2).rev() {
            check(cursor.seek_frame(i.into()).unwrap(), i % count);
        }
    }
}
