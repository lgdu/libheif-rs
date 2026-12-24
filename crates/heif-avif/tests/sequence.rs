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
