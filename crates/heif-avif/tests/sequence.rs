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
