// SPDX-License-Identifier: LGPL-3.0-or-later
//! A populated moov and later moofs share a single edit timeline.
use heif_core::{
    AudioDescription, AudioSample, FragmentReader, FragmentStatus, SequenceEdit, SequenceMovie,
    SequenceMuxer, SequencePlays,
};

#[path = "sequence/fragments.rs"]
mod fragments;
use fragments::{append, atom, init, patch, words};

const UNIT: u32 = 1 << 16;

fn hybrid(edits: &[u32], origin: u32, length: u32) -> Vec<u8> {
    let mut file = init(true, edits);
    patch(&mut file, b"ctts", 3, origin);
    patch(&mut file, b"ctts", 5, 6 + origin);
    patch(&mut file, b"tkhd", 5, length);
    patch(&mut file, b"mvhd", 4, length);
    // The first fragment picture displays before the last moov picture.
    append(
        &mut file,
        1,
        11,
        &[words(
            b"trun",
            &[0x0100_0801, 2, 0, origin.wrapping_sub(5), origin],
        )],
        b"de",
    );
    file
}

#[test]
fn open_edit_resolves_once_after_gap_across_composition_reordering() {
    let file = hybrid(&[0, 2, 250, u32::MAX, UNIT, 0, 4, UNIT], 4, 1250);
    let mut input = FragmentReader::new(file.len());
    assert_eq!(input.push(&file).unwrap(), FragmentStatus::Ready);
    for (i, (dts, pts, duration)) in [(0, 4, 3), (3, 7, 3), (6, 16, 5), (11, 10, 3), (14, 18, 3)]
        .into_iter()
        .enumerate()
    {
        let p = input.next_packet().unwrap();
        assert_eq!((p.track_id, p.sample_index), (2, i));
        assert_eq!(p.fragment, (i >= 3).then_some(1));
        assert_eq!(p.bytes, &b"abcde"[i..i + 1]);
        assert_eq!(
            (p.dts, p.pts, p.decode_duration),
            (dts, Some(pts), duration)
        );
    }
    assert!(input.next_packet().is_none());
    let movie = input.finish().unwrap();
    let recut = movie.to_fragmented(800).unwrap();
    let after = SequenceMovie::parse(&recut).unwrap();
    assert_eq!(after.duration, movie.duration);
    let track = after.avif_track(2).unwrap();
    assert_eq!(
        track.presentation_duration(),
        movie.avif_track(2).unwrap().presentation_duration()
    );
    for (i, a) in movie.samples(2).unwrap().iter().enumerate() {
        let b = &track.samples()[i];
        assert_eq!(
            (a.bytes, a.dts, a.pts, a.duration, a.is_sync),
            (b.bytes, b.dts, b.pts, b.duration, b.is_sync)
        );
    }
    assert_eq!(movie.duration, 1796); // 250 + ceil(17 * 1000 / 11)
    let track = movie.avif_track(2).unwrap();
    assert_eq!(track.frame_count(), 5);
    let hz = u64::from(track.presentation_timescale());
    assert_eq!(hz, 44); // 11 media ticks per second and a 1/4 second gap
    assert_eq!(track.presentation_duration() * 44, 79 * hz);
    assert_eq!(track.frame_timing(0).unwrap().pts * 4, hz);
    assert_eq!(track.frame_timing(2).unwrap().sample_index, 3);
    assert_eq!(track.frame_timing(3).unwrap().sample_index, 2);
    assert_eq!(input.status().unwrap(), FragmentStatus::Finished);
}

#[test]
fn initial_composition_end_can_exceed_complete_normalized_duration() {
    // The final picture in the prefix has raw PTS 16 and decode duration
    // 5. Its composition end is not a lower bound on the final media clock.
    let mut file = hybrid(&[0, 1, 0, 4, UNIT], 4, 1910);
    patch(&mut file, b"mdhd", 4, 21);
    let movie = SequenceMovie::parse(&file).unwrap();
    assert_eq!(movie.duration, 1546);
    let mut stream = FragmentReader::new(file.len());
    stream.push(&file).unwrap();
    let track = stream.finish().unwrap().avif_track(2).unwrap();
    assert_eq!(track.duration, 17);
    assert_eq!(track.frame_count(), 5);
}

#[test]
fn bounded_edit_and_finite_repeat_do_not_extend_to_the_last_fragment() {
    for (repeat, length) in [(0, 1000), (1, 1500)] {
        let file = hybrid(&[repeat, 1, 1000, 0, UNIT], 0, length);
        let movie = SequenceMovie::parse(&file).unwrap();
        assert_eq!(movie.duration, u64::from(length));
        let track = movie.avif_track(2).unwrap();
        assert_eq!(track.samples().len(), 5);
        assert_eq!(track.frame_count(), 3);
        assert_eq!(track.frame_timing(2).unwrap().sample_index, 3);
        assert_eq!(track.plays, SequencePlays::Finite(u64::from(1 + repeat)));
        if repeat == 1 {
            assert_eq!(
                track.tail_duration().unwrap() * 2,
                track.presentation_duration()
            );
        }
    }
}

#[test]
fn explicit_v1_reverse_edit_can_start_at_the_end_of_the_final_run() {
    let file = hybrid(&[1 << 24, 1, 0, 1000, 0, 17, UNIT.wrapping_neg()], 0, 1000);
    let movie = SequenceMovie::parse(&file).unwrap();
    let track = movie.avif_track(2).unwrap();
    assert_eq!(track.frame_count(), 3);
    for (i, sample) in [4, 2, 3].into_iter().enumerate() {
        assert_eq!(track.frame_timing(i).unwrap().sample_index, sample);
        assert!(track.frame_is_reverse(i));
    }
}

#[test]
fn bad_header_origin_repeat_and_ambiguous_open_edits_are_rejected() {
    for file in [
        hybrid(&[0, 1, 0, 4, UNIT], 4, 999),
        hybrid(&[0, 1, 900, 4, UNIT], 4, 1000),
        hybrid(&[0, 1, 0, 3, UNIT], 4, 1000),
        hybrid(&[0, 1, 0, 5, UNIT], 4, 1000),
        hybrid(&[1, 1, 1000, 4, UNIT], 4, 0),
        hybrid(&[1, 1, 0, 4, UNIT], 4, 1000),
        hybrid(&[0, 2, 250, 4, UNIT, 0, 4, UNIT], 4, 1250),
    ] {
        assert!(SequenceMovie::parse(&file).is_err());
        let mut input = FragmentReader::new(file.len());
        input.push(&file).unwrap();
        assert!(input.finish().is_err());
    }
}

fn hybrid_audio() -> Vec<u8> {
    let mut mux = SequenceMuxer::metadata_only(1000).unwrap();
    mux.add_audio_track_with_edits(
        48_000,
        &[AudioDescription::pcm_s16le(48_000, 1)],
        &[
            AudioSample::new(&[0; 960], 480),
            AudioSample::new(&[1; 1920], 960),
        ],
        &[
            SequenceEdit {
                duration: 2,
                media_time: None,
                rate: UNIT,
            },
            SequenceEdit {
                duration: 20,
                media_time: Some(480),
                rate: UNIT,
            },
        ],
    )
    .unwrap();
    let mut file = mux.finish_with_track_ids(&[2], false).unwrap();
    // FFmpeg leaves the final media edit open and sets tkhd from
    // the initial post-priming samples, before appending the moofs.
    patch(&mut file, b"elst", 5, 0);
    let mvex = atom(b"mvex", &words(b"trex", &[0, 2, 1, 1024, 2048, 0]));
    let start = file.windows(4).position(|w| w == b"moov").unwrap() - 4;
    let size = (file.len() + mvex.len() - start) as u32;
    file[start..start + 4].copy_from_slice(&size.to_be_bytes());
    file.extend(mvex);
    append(
        &mut file,
        1,
        1440,
        &[words(b"trun", &[1, 2, 0])],
        &[2; 4096],
    );
    file
}

#[test]
fn open_audio_skips_priming_once_and_keeps_fractional_movie_ticks() {
    let file = hybrid_audio();
    let movie = SequenceMovie::parse(&file).unwrap();
    assert_eq!(movie.duration, 65); // 2 + ceil(3008 / 48)
    let edits = movie.audio_edits(2).unwrap();
    assert_eq!(edits[1].media_time, Some(480));
    assert_eq!(edits[1].duration, 63);
    let windows = movie.audio_windows(2).unwrap();
    assert_eq!(windows.len(), 3);
    assert_eq!((windows[0].sample_index, windows[0].pts), (1, 96));
    assert_eq!((windows[2].pts, windows[2].duration), (2080, 1024));
    let mut remux = SequenceMuxer::metadata_only(48_000).unwrap();
    remux.copy_audio_track(&movie, 2).unwrap();
    let output = remux.finish().unwrap();
    let copied = SequenceMovie::parse(&output).unwrap();
    assert_eq!(copied.duration, 3104);
    assert_eq!(copied.audio_windows(1).unwrap(), windows);
}

#[test]
fn rounded_delay_allows_at_most_one_extra_movie_tick_in_the_prefix_header() {
    let mut file = hybrid_audio();
    patch(&mut file, b"elst", 6, 0);
    // The initial media spans 30 ms. A fractional delay in [2, 3) ms
    // gives elst a 2 ms gap, while FFmpeg writes tkhd as 33 ms.
    patch(&mut file, b"mvhd", 4, 33);
    patch(&mut file, b"tkhd", 5, 33);
    let movie = SequenceMovie::parse(&file).unwrap();
    assert_eq!(movie.duration, 75);
    assert_eq!(movie.audio_windows(2).unwrap()[0].pts, 96);
    patch(&mut file, b"mvhd", 4, 34);
    patch(&mut file, b"tkhd", 5, 34);
    assert!(SequenceMovie::parse(&file).is_err());
}
