// SPDX-License-Identifier: LGPL-3.0-or-later
#[path = "../../heif-core/tests/sequence/fixture.rs"]
mod fixture;

use heif_avif::{DecodeError, Format, SequenceDecoder, decode_planar};

// Three flat 16x16 I420 frames generated with FFmpeg 7.1.5, libaom-av1,
// -threads 1 -crf 0 -lag-in-frames 0. Only the first is a keyframe.
const A: &[u8] = &[
    18, 0, 10, 10, 0, 0, 0, 1, 159, 249, 181, 243, 0, 128, 50, 11, 16, 0, 128, 0, 0, 20, 185, 183,
    167, 147, 224,
];
const B: &[u8] = &[
    18, 0, 50, 16, 48, 3, 128, 128, 0, 0, 122, 0, 4, 0, 0, 0, 228, 197, 26, 204,
];
const C: &[u8] = &[
    18, 0, 50, 16, 48, 4, 193, 0, 2, 0, 122, 0, 4, 0, 0, 3, 152, 155, 114, 64,
];
const CONFIG: &[u8] = &[0x81, 0, 12, 0];

#[test]
fn inter_frames_use_one_context_and_preserve_variable_timing() {
    let file = fixture::file([A, B, C], CONFIG, true, false);
    assert!(decode_planar(&file).is_err());
    for threads in [1, 4] {
        let mut decoder = SequenceDecoder::with_threads(&file, threads).unwrap();
        assert_eq!(decoder.track().timescale, 11);
        let mut frames = Vec::new();
        for (i, (pts, duration)) in [(0, 3), (3, 3), (6, 5)].into_iter().enumerate() {
            let frame = decoder.next().unwrap().unwrap();
            assert_eq!((frame.index, frame.pts, frame.duration), (i, pts, duration));
            frames.push(frame.image);
        }
        assert!(decoder.next().is_none() && decoder.next().is_none());
        drop(decoder);
        // Native picture ownership ended. Every output must remain independent.
        for (image, y) in frames.iter().zip([60, 100, 155]) {
            assert_eq!(
                (image.width, image.height, image.format),
                (16, 16, Format::I420)
            );
            assert_eq!(image.bytes[..256], [y; 256]);
            assert_eq!(image.bytes[256..], [128; 128]);
        }
    }
}

#[test]
fn sequence_header_can_live_in_the_sample_description() {
    let config = [CONFIG, &A[2..14]].concat();
    let file = fixture::file([&A[14..], B, C], &config, false, false);
    let frames = SequenceDecoder::new(&file)
        .unwrap()
        .map(|f| f.unwrap().image.bytes[0])
        .collect::<Vec<_>>();
    assert_eq!(frames, [60, 100, 155]);
}

#[test]
fn invalid_output_count_is_terminal_and_never_shifts_timestamps() {
    let extra = [A, A].concat();
    for invalid in [&[18, 0][..], &extra] {
        let file = fixture::file([A, invalid, C], CONFIG, false, false);
        let mut d = SequenceDecoder::new(&file).unwrap();
        assert_eq!(d.next().unwrap().unwrap().pts, 0);
        assert!(d.next().unwrap().is_err());
        assert!(d.next().is_none() && d.next().is_none());
    }
}

#[test]
fn thread_budget_and_track_format_are_checked() {
    let file = fixture::file([A, B, C], &[0x81, 0, 0x4c, 0], false, false);
    for threads in [0, 65] {
        assert!(matches!(
            SequenceDecoder::with_threads(&file, threads),
            Err(DecodeError::Invalid("thread count"))
        ));
    }
    let mut decoder = SequenceDecoder::new(&file).unwrap();
    assert!(matches!(
        decoder.next(),
        Some(Err(DecodeError::Invalid("av1C and coded format")))
    ));
    assert!(decoder.next().is_none());
}

// The same synthetic 16×16 monochrome picture used by av1_items.rs.
const MONO: &[u8] = &[
    0x12, 0, 0x0a, 5, 0x18, 0x0c, 0xff, 0xdb, 0x54, 0x32, 7, 0x18, 0, 0, 1, 0x40, 4, 0x0c,
];

#[test]
fn explicit_420_alpha_uses_only_the_auxiliary_luma_after_format_checks() {
    let movie = |config: &[u8]| {
        fixture::attach(
            fixture::file([A; 3], CONFIG, false, false),
            7,
            "urn:mpeg:mpegB:cicp:systems:auxiliary:alpha",
            &fixture::file([A, B, C], config, false, false),
        )
    };
    let file = movie(CONFIG);
    let mut frames = SequenceDecoder::new(&file).unwrap();
    for y in [60, 100, 155] {
        let frame = frames.next().unwrap().unwrap();
        let a = frame.alpha.unwrap();
        assert_eq!(frame.image.bytes[0], 60);
        assert_eq!(a.format, Format::I400);
        assert!(!a.source_color.full_range);
        assert_eq!(a.bytes, [y; 256]);
    }
    let mut cursor = SequenceDecoder::new(&file).unwrap().into_cursor();
    assert_eq!(
        cursor.seek_frame(2).unwrap().alpha.unwrap().bytes,
        [155; 256]
    );
    assert_eq!(
        cursor.seek_timestamp(3).unwrap().alpha.unwrap().bytes,
        [100; 256]
    );

    let mismatch = movie(&[0x81, 0, 0x4c, 0]);
    assert!(matches!(
        SequenceDecoder::new(&mismatch).unwrap().next(),
        Some(Err(DecodeError::Invalid("av1C and coded format")))
    ));
}

#[test]
fn loops_restart_all_contexts_and_stop_at_the_requested_bound() {
    let file = fixture::file([A, B, C], CONFIG, false, false);
    let file = fixture::aux(file, 8, "depth", [MONO; 3]);
    let mut file = fixture::aux(file, 7, "alpha", [MONO; 3]);
    assert!(SequenceDecoder::with_playback(&file, 1, 0).is_err());
    for (length, limit, passes) in [
        (1000, 2, 1),
        (3000, 4, 3),
        (u32::MAX, 1, 1),
        (u32::MAX, 2, 2),
    ] {
        fixture::repeat(&mut file, length);
        let mut decoder = SequenceDecoder::with_playback(&file, 4, limit).unwrap();
        for pass in 0..passes {
            for (index, pts) in [0, 3, 6].into_iter().enumerate() {
                let f = decoder.next().unwrap().unwrap();
                assert_eq!(
                    (f.play_index, f.index, f.pts),
                    (pass, index, 11 * u64::from(pass) + pts)
                );
                assert_eq!(f.image.bytes[0], [60, 100, 155][index]);
                let a = f.alpha.unwrap();
                assert_eq!(a.format, Format::I400);
                assert_eq!(a.bytes, f.depth.unwrap().bytes);
            }
        }
        assert!(decoder.next().is_none());
    }
    assert_eq!(SequenceDecoder::new(&file).unwrap().count(), 3);
}

#[test]
fn missing_coverage_never_reuses_the_previous_picture_or_restarts() {
    let mut file = fixture::aux(
        fixture::file([A, B, C], CONFIG, false, false),
        7,
        "alpha",
        [MONO, &[18, 0], MONO],
    );
    fixture::repeat(&mut file, u32::MAX);
    let mut decoder = SequenceDecoder::with_playback(&file, 1, 2).unwrap();
    assert!(decoder.next().unwrap().unwrap().alpha.is_some());
    assert!(matches!(
        decoder.next(),
        Some(Err(DecodeError::Invalid("missing alpha picture")))
    ));
    assert!(decoder.next().is_none() && decoder.next().is_none());
}

#[test]
fn expanding_alpha_is_opt_in_and_idempotent() {
    let file = fixture::aux(
        fixture::file([A, B, C], CONFIG, false, false),
        7,
        "alpha",
        [MONO; 3],
    );
    let mut frame = SequenceDecoder::new(&file)
        .unwrap()
        .next()
        .unwrap()
        .unwrap();
    for format in [Format::I400, Format::I400p10, Format::I400p12] {
        let a = frame.alpha.as_mut().unwrap();
        a.source_color.full_range = false;
        a.format = format;
        let bits = format.bit_depth();
        let pack = |codes: [u16; 4]| -> Vec<u8> {
            if bits == 8 {
                codes.map(|n| n as u8).repeat(64)
            } else {
                codes
                    .iter()
                    .flat_map(|n| n.to_le_bytes())
                    .collect::<Vec<_>>()
                    .repeat(64)
            }
        };
        let max = (1 << bits) - 1;
        a.bytes = pack([0, 16 << (bits - 8), 235 << (bits - 8), max]);
        for _ in 0..2 {
            frame.expand_alpha_to_full_range().unwrap();
            assert_eq!(frame.alpha.as_ref().unwrap().bytes, pack([0, 0, max, max]));
        }
    }
}

#[test]
fn seek_by_time_and_number_across_passes_resumes_after_target() {
    let mut file = fixture::file([A, B, C], CONFIG, true, false);
    fixture::repeat(&mut file, 3000);
    let mut decoder = SequenceDecoder::with_playback(&file, 4, 4).unwrap();
    assert_eq!(decoder.next().unwrap().unwrap().pts, 0);
    let mut cursor = decoder.into_cursor();
    assert_eq!(cursor.next().unwrap().unwrap().pts, 3);
    assert_eq!(cursor.last_seek_start(), None);
    for n in [8u64, 0, 4, 2, 6, 3, 1, 7, 5] {
        let pass = n / 3;
        let index = (n % 3) as usize;
        let pts = pass * 11 + [0, 3, 6][index];
        let duration = [3, 3, 5][index];
        let by_frame = cursor.seek_frame(n).unwrap();
        assert_eq!((by_frame.play_index, by_frame.index), (pass as u32, index));
        assert_eq!((by_frame.pts, by_frame.duration), (pts, duration));
        assert_eq!(by_frame.image.bytes[0], [60, 100, 155][index]);
        for tick in [pts, pts + u64::from(duration) - 1] {
            let by_time = cursor.seek_timestamp(tick).unwrap();
            assert_eq!(by_time.image.bytes, by_frame.image.bytes);
            assert_eq!(by_time.pts, pts);
            assert_eq!(cursor.last_seek_start(), Some(0));
        }
        assert!(cursor.seek_timestamp(33).is_err());
        assert!(cursor.seek_frame(9).is_err());
        assert!(cursor.seek_frame(u64::MAX).is_err());
        assert!(cursor.seek_timestamp(u64::MAX).is_err());
        let next = cursor.next().transpose().unwrap();
        assert_eq!(
            next.map(|f| f.pts),
            (n != 8).then_some(pts + u64::from(duration))
        );
    }
}

#[test]
fn every_track_restarts_at_the_same_verified_sample() {
    let mut file = fixture::file([A, A, B], CONFIG, false, false);
    fixture::all_sync(&mut file, 0);
    let mut file = fixture::aux(file, 7, "alpha", [MONO; 3]);
    fixture::all_sync(&mut file, 0);
    let mut file = fixture::aux(file, 8, "depth", [MONO; 3]);
    let mut cursor = SequenceDecoder::new(&file).unwrap().into_cursor();
    assert_eq!(cursor.seek_frame(2).unwrap().image.bytes[0], 100);
    // Depth only declares sample zero. Color and alpha claim all three.
    assert_eq!(cursor.last_seek_start(), Some(0));
    fixture::all_sync(&mut file, 0);
    let mut cursor = SequenceDecoder::new(&file).unwrap().into_cursor();
    assert_eq!(cursor.track().nearest_sync_sample(2), Some(2));
    for tick in [6, 3, 10] {
        let f = cursor.seek_timestamp(tick).unwrap();
        assert_eq!(f.image.bytes[0], if tick == 3 { 60 } else { 100 });
        assert_eq!(f.alpha.unwrap().bytes, f.depth.unwrap().bytes);
        // B needs A. Use the previous valid keyframe, not the first frame.
        assert_eq!(cursor.last_seek_start(), Some(1));
    }
}

#[test]
fn config_is_sent_on_nonzero_restarts_and_long_loops_do_not_expand() {
    let config = [CONFIG, &A[2..14]].concat();
    let mut file = fixture::file([&A[14..]; 3], &config, false, true);
    fixture::repeat(&mut file, u32::MAX);
    let mut cursor = SequenceDecoder::with_playback(&file, 1, u32::MAX)
        .unwrap()
        .into_cursor();
    let count = u64::from(u32::MAX);
    let frame = cursor.seek_frame(3 * count - 1).unwrap();
    assert_eq!(
        (frame.play_index, frame.index, frame.pts),
        (u32::MAX - 1, 2, 11 * count - 5)
    );
    assert_eq!(cursor.last_seek_start(), Some(2));
    assert!(cursor.next().is_none());
    assert_eq!(
        cursor.seek_timestamp(11 * count - 1).unwrap().pts,
        frame.pts
    );
    assert!(cursor.seek_timestamp(11 * count).is_err());
    assert_eq!(cursor.seek_timestamp(0).unwrap().play_index, 0);
}

#[test]
fn seek_cannot_skip_a_missing_preroll_picture_or_return_stale_alpha() {
    let file = fixture::aux(
        fixture::file([A, B, C], CONFIG, false, false),
        7,
        "alpha",
        [MONO, &[18, 0], MONO],
    );
    let mut cursor = SequenceDecoder::new(&file).unwrap().into_cursor();
    for index in [1, 2] {
        assert!(cursor.seek_frame(0).unwrap().alpha.is_some());
        assert!(matches!(
            cursor.seek_frame(index),
            Err(DecodeError::Invalid("missing alpha picture"))
        ));
        assert_eq!(cursor.last_seek_start(), None);
        assert!(cursor.next().is_none());
    }
    assert_eq!(cursor.seek_timestamp(1).unwrap().pts, 0);
    assert!(cursor.next().unwrap().is_err());
    assert!(cursor.next().is_none());
}

fn delayed() -> heif_avif::SequenceOptions {
    heif_avif::SequenceOptions {
        threads: 4,
        frame_delay: 4,
        max_plays: 3,
        ..Default::default()
    }
}

#[test]
fn delayed_color_drains_short_edits_and_seeks_with_both_auxiliaries() {
    let mut file = fixture::file([A, B, C], CONFIG, false, false);
    fixture::all_sync(&mut file, 0);
    let file = fixture::aux(file, 3, "alpha", [MONO; 3]);
    let file = fixture::aux(file, 5, "depth", [MONO; 3]);
    let file = fixture::edits(
        file,
        &[(2, -1), (5, 4), (2, -1), (4, 1), (1, 4), (3, -1)],
        true,
        2,
    );
    let expected = [(1, 2, 2), (2, 4, 3), (0, 9, 2), (1, 11, 2), (1, 13, 1)];
    let check = |frame: heif_avif::SequenceFrame, i: usize| {
        let (sample, pts, duration) = expected[i % 5];
        assert_eq!(
            (frame.index, frame.play_index, frame.sample_index),
            (i % 5, (i / 5) as u32, sample)
        );
        assert_eq!(
            (frame.pts, frame.duration),
            (pts + 17 * (i / 5) as u64, duration)
        );
        assert_eq!(frame.image.bytes[0], [60, 100, 155][sample]);
        assert_eq!(frame.alpha.unwrap().bytes, frame.depth.unwrap().bytes);
    };
    for frame_delay in [1, 2, 4] {
        let mut decoder = SequenceDecoder::with_options(
            &file,
            heif_avif::SequenceOptions {
                frame_delay,
                ..delayed()
            },
        )
        .unwrap();
        assert_eq!((decoder.frame_count(), decoder.duration()), (5, 17));
        for i in 0..10 {
            check(decoder.next().unwrap().unwrap(), i);
            if [1, 3, 4].contains(&(i % 5)) {
                assert_eq!(decoder.pending_samples(), 0);
            }
        }
        assert!(decoder.next().is_none());
        let mut cursor = decoder.into_cursor();
        for i in [9, 0, 7, 3, 2, 6, 1, 5, 8, 4] {
            let f = cursor.seek_frame(i as u64).unwrap();
            for tick in [f.pts, f.pts + u64::from(f.duration) - 1] {
                check(cursor.seek_timestamp(tick).unwrap(), i);
            }
            check(f, i);
            assert_eq!(cursor.last_seek_start(), Some(0));
            for gap in [0, 1, 7, 8, 16, 17, 25, 33, 34] {
                assert!(cursor.seek_timestamp(gap).is_err());
            }
            if i == 9 {
                assert!(cursor.next().is_none());
            } else {
                check(cursor.next().unwrap().unwrap(), i + 1);
            }
        }
    }
}

#[test]
fn ignore_edits_reads_physical_samples_once_and_seeks_in_media_time() {
    let file = fixture::edits(
        fixture::file([A, B, C], CONFIG, false, false),
        &[(2, 5)],
        false,
        2,
    );
    let options = heif_avif::SequenceOptions {
        ignore_edit_list: true,
        ..delayed()
    };
    let mut decoder = SequenceDecoder::with_options(&file, options).unwrap();
    assert_eq!(
        (
            decoder.track().frame_count(),
            decoder.track().presentation_duration()
        ),
        (2, 2)
    );
    assert_eq!((decoder.frame_count(), decoder.duration()), (3, 11));
    for (i, pts) in [0, 3, 6].into_iter().enumerate() {
        let f = decoder.next().unwrap().unwrap();
        assert_eq!((f.index, f.sample_index, f.pts), (i, i, pts));
        assert_eq!(f.image.bytes[0], [60, 100, 155][i]);
    }
    assert_eq!(decoder.pending_samples(), 0);
    assert!(decoder.next().is_none());
    let mut cursor = decoder.into_cursor();
    assert_eq!(cursor.seek_timestamp(10).unwrap().sample_index, 2);
    assert_eq!(cursor.seek_frame(0).unwrap().duration, 3);
    assert!(cursor.seek_frame(3).is_err());
    assert!(cursor.seek_timestamp(11).is_err());
}

#[test]
fn delayed_output_cannot_leak_from_future_edits_or_shift_past_invalid_samples() {
    let malformed = [A, A].concat();
    for invalid in [&[18, 0][..], &malformed] {
        let file = fixture::file([A, B, invalid], CONFIG, false, false);
        let mut decoder = SequenceDecoder::with_options(&file, delayed()).unwrap();
        for i in 0..2 {
            let f = decoder.next().unwrap().unwrap();
            assert_eq!(f.image.bytes[0], [60, 100][i]);
        }
        assert!(decoder.next().unwrap().is_err());
        assert!(decoder.next().is_none());
        let clip = fixture::edits(file, &[(2, 3), (2, 0)], false, 2);
        let values = SequenceDecoder::with_options(&clip, delayed())
            .unwrap()
            .map(|f| f.unwrap().image.bytes[0])
            .collect::<Vec<_>>();
        assert_eq!(values, [100, 60, 100, 60]);
    }
    let file = fixture::file([A, &[18, 0], A], CONFIG, false, false);
    let mut d = SequenceDecoder::with_options(&file, delayed()).unwrap();
    assert_eq!(d.next().unwrap().unwrap().sample_index, 0);
    assert!(d.next().unwrap().is_err());
    assert!(d.next().is_none());
    let mut cursor = d.into_cursor();
    assert!(cursor.seek_frame(2).is_err());
    assert_eq!(cursor.seek_frame(0).unwrap().image.bytes[0], 60);
}

#[test]
fn latency_is_bounded_by_threads_and_checked_before_playback() {
    let file = fixture::file([A, B, C], CONFIG, false, false);
    for (threads, frame_delay) in [(1, 0), (1, 2), (64, 17)] {
        let options = heif_avif::SequenceOptions {
            threads,
            frame_delay,
            ..delayed()
        };
        assert!(matches!(
            SequenceDecoder::with_options(&file, options),
            Err(DecodeError::Invalid("frame delay"))
        ));
    }
}

// Upgrade mvhd and tkhd to version 1 in the single-track fixture. Neither
// track references nor sample offsets move because all mdat precede moov.
fn long_repeat(duration: u64) -> Vec<u8> {
    let mut file = fixture::edits(
        fixture::file([A, B, C], CONFIG, false, false),
        &[(1, 0)],
        true,
        2,
    );
    let offset = |file: &[u8], name: &[u8; 4]| file.windows(4).position(|v| v == name).unwrap() - 4;
    for (name, extra) in [(b"moov", 24), (b"trak", 12), (b"tkhd", 12), (b"mvhd", 12)] {
        let start = offset(&file, name);
        let size = u32::from_be_bytes(file[start..start + 4].try_into().unwrap());
        file[start..start + 4].copy_from_slice(&(size + extra).to_be_bytes());
    }
    for (kind, field) in [(b"tkhd", 20), (b"mvhd", 16)] {
        let payload = offset(&file, kind) + 8;
        file[payload] = 1;
        let at = payload + field;
        file.splice(at..at + 4, duration.to_be_bytes());
        file.splice(payload + 4..payload + 4, [0; 8]);
    }
    file
}

#[test]
fn a_repeated_one_tick_cut_drains_even_when_shorter_than_decoder_latency() {
    use heif_core::SequencePlays;
    // The limits mirror sequence_timing_overflow.cc. Here a pass contains
    // exactly one displayed frame, so max_plays also bounds frame count.
    for (ticks, max_plays, plays) in [
        (u64::MAX, 100, SequencePlays::Infinite),
        (0x1_0000_0001, 50, SequencePlays::Finite(0x1_0000_0001)),
        (u64::MAX, 200, SequencePlays::Infinite),
    ] {
        let file = long_repeat(ticks);
        let mut d = SequenceDecoder::with_options(
            &file,
            heif_avif::SequenceOptions {
                max_plays,
                ..delayed()
            },
        )
        .unwrap();
        assert_eq!(d.track().plays, plays);
        assert_eq!(d.frame_count(), 1);
        for i in 0..max_plays {
            let f = d.next().unwrap().unwrap();
            assert_eq!(
                (f.play_index, f.index, f.pts, f.duration),
                (i, 0, u64::from(i), 1)
            );
            assert_eq!(f.image.bytes[0], 60);
            assert_eq!(d.pending_samples(), 0);
        }
        assert!(d.next().is_none() && d.next().is_none());
    }
}

#[test]
fn silent_input_is_bounded_even_with_indefinite_repetition() {
    let mut file = fixture::file([&[18, 0]; 3], CONFIG, false, true);
    fixture::repeat(&mut file, u32::MAX);
    for ignore_edit_list in [false, true] {
        let options = heif_avif::SequenceOptions {
            max_plays: u32::MAX,
            ignore_edit_list,
            ..delayed()
        };
        let mut d = SequenceDecoder::with_options(&file, options).unwrap();
        assert!(matches!(
            d.next(),
            Some(Err(DecodeError::Invalid("missing color picture")))
        ));
        assert_eq!(d.pending_samples(), 3);
        assert!(d.next().is_none() && d.next().is_none());
        assert_eq!(d.pending_samples(), 3);
    }
}
