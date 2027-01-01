// SPDX-License-Identifier: LGPL-3.0-or-later
//! Packet-header fixtures for restart planning. Decoder tests use encoded media.
use heif_core::{
    AudioDescription, AudioSample, AvifTrack, CttsVersion, HeicTrack, ItemError, MetadataSample,
    SequenceConfig, SequenceDescriptions, SequenceMovie, SequenceMuxer, SequencePlays,
    SequenceWriter, VisualHandler,
};

const AV1: SequenceConfig<'_> = SequenceConfig::Avif(&[0x81, 0, 12, 0]);
const MONO: SequenceConfig<'_> = SequenceConfig::Avif(&[0x81, 0, 28, 0]);
const KEY: &[u8] = &[0x0a, 1, 0, 0x32, 1, 0x10];
const INTER: &[u8] = &[0x32, 1, 0x30];

fn writer(timescale: u32) -> SequenceWriter {
    SequenceWriter::with_optional_color(48, 36, timescale, SequencePlays::Finite(1), None).unwrap()
}

fn chunks(input: &[u8], id: u32) -> Vec<usize> {
    SequenceMovie::parse(input)
        .unwrap()
        .sample_chunk_starts(id)
        .unwrap()
}

#[test]
fn wait_for_a_key_with_configuration_and_measure_from_the_last_cut() {
    let mut w = writer(1000);
    // An inter frame, a reference, an unconfigured key and an undeclared
    // restart cannot form boundaries, even with an optimistic stss.
    for (i, bytes) in [
        KEY,
        INTER,
        &[0x32, 1, 0x80],
        &KEY[3..],
        KEY,
        KEY,
        KEY,
        KEY,
        KEY,
    ]
    .into_iter()
    .enumerate()
    {
        w.push_sample(bytes, 10, i != 4).unwrap();
    }
    let file = w.finish(AV1, None).unwrap();
    let movie = SequenceMovie::parse(&file).unwrap();
    let mut stream = Vec::new();
    movie.write_sync_fragmented(20, &mut stream).unwrap();
    assert_eq!(movie.to_sync_fragmented(20).unwrap(), stream);
    assert_eq!(chunks(&stream, 1), [0, 5, 7]);
    assert_eq!(
        chunks(&movie.to_fragmented(20).unwrap(), 1),
        [0, 2, 4, 6, 8]
    );
    let track = AvifTrack::parse(&stream).unwrap();
    for i in [0, 5, 7] {
        assert_eq!(track.nearest_sync_sample(i), Some(i));
        assert_eq!(track.sync_decoder_input(i).unwrap().1, KEY);
    }
}

#[test]
fn av1_tiled_continuation_stays_with_its_header() {
    let mut w = writer(1000);
    let pair = [0x0a, 1, 0, 26, 1, 0x10, 34, 1, 1, 26, 1, 0x10, 34, 1, 2];
    let tail = [34, 1, 3];
    for sample in [&pair[..], &tail, KEY] {
        w.push_sample(sample, 10, true).unwrap();
    }
    let file = w.finish(AV1, None).unwrap();
    let data = SequenceMovie::parse(&file)
        .unwrap()
        .to_sync_fragmented(1)
        .unwrap();
    assert_eq!(chunks(&data, 1), [0, 2]);
    let got = AvifTrack::parse(&data).unwrap();
    assert!(got.sync_decoder_input(1).is_err());
    assert_eq!(got.decoder_input(1).unwrap(), (&pair[9..], &tail[..]));
}

fn hevc_config() -> Vec<u8> {
    let mut config = vec![0; 23];
    config[0] = 1;
    config[1] = 1;
    config[16] = 1;
    config[21] = 3;
    config[22] = 3;
    for kind in 32..=34 {
        config.extend([kind | 0x80, 0, 1, 0, 3, kind << 1, 1, 128]);
    }
    config
}

fn nal(kind: u8) -> [u8; 7] {
    [0, 0, 0, 3, kind << 1, 1, 0x80]
}

#[test]
fn idr_cuts_exclude_leading_and_pending_pictures_on_both_composition_clocks() {
    for version in [CttsVersion::V0, CttsVersion::V1] {
        let mut w = writer(1000);
        w.set_ctts_version(version);
        // The apparent restart at 1 has future leading pictures, and at
        // 2 the decoder has yet to emit a previous packet. 5 is a CRA.
        for (rank, kind) in [(0, 20), (3, 19), (1, 20), (2, 1), (4, 19), (5, 21), (6, 20)] {
            w.push_sample_at(&nal(kind), 10, kind >= 19, rank).unwrap();
        }
        let file = w
            .finish(SequenceConfig::Heic(&hevc_config()), None)
            .unwrap();
        let data = SequenceMovie::parse(&file)
            .unwrap()
            .to_sync_fragmented(10)
            .unwrap();
        assert_eq!(chunks(&data, 1), [0, 4, 5, 6]);
        let before = HeicTrack::parse(&file).unwrap();
        let after = HeicTrack::parse(&data).unwrap();
        for i in 0..7 {
            assert_eq!(before.composition_time(i), after.composition_time(i));
            assert_eq!(before.frame_timing(i), after.frame_timing(i));
        }
    }
}

#[test]
fn leading_nals_and_decode_only_samples_do_not_create_spurious_cuts() {
    let mut w = writer(1000);
    for kind in [20, 19, 6, 1, 19, 9] {
        w.push_sample(&nal(kind), 10, kind >= 19).unwrap();
    }
    w.push_non_output_sample(&nal(20), 5, true).unwrap();
    w.push_sample(&nal(20), 10, true).unwrap();
    let file = w
        .finish(SequenceConfig::Heic(&hevc_config()), None)
        .unwrap();
    let data = SequenceMovie::parse(&file)
        .unwrap()
        .to_sync_fragmented(1)
        .unwrap();
    assert_eq!(chunks(&data, 1), [0, 7]);
    let track = HeicTrack::parse(&data).unwrap();
    assert_eq!(track.composition_time(6), None);
    assert_eq!(track.samples()[7].dts, 65);
    let mut out = Vec::new();
    let movie = SequenceMovie::parse(&data).unwrap();
    let err = movie.write_player_fragmented(1, &mut out).unwrap_err();
    assert_eq!(err.kind(), std::io::ErrorKind::InvalidData);
    assert!(out.is_empty());
    assert_eq!(movie.to_sync_fragmented(1).unwrap(), data);
}

#[test]
fn common_cuts_use_exact_media_clocks_until_each_visual_track_ends() {
    let mut mux = SequenceMuxer::new(1000).unwrap();
    let mut w = writer(30);
    for i in 0..9 {
        w.push_sample(KEY, 1, true).unwrap();
        w.push_alpha(if i == 1 { INTER } else { KEY }, true)
            .unwrap();
        w.push_depth(KEY, i != 2).unwrap();
    }
    w.finish_into(
        &mut mux,
        VisualHandler::Picture,
        SequenceDescriptions::single(&AV1),
        Some(SequenceDescriptions::single(&MONO)),
        Some(SequenceDescriptions::single(&MONO)),
    )
    .unwrap();
    let mut w = writer(60);
    for i in 0..12 {
        w.push_sample(KEY, 1, i != 6).unwrap();
    }
    w.finish_into(
        &mut mux,
        VisualHandler::Video,
        SequenceDescriptions::single(&AV1),
        None,
        None,
    )
    .unwrap();
    mux.add_audio_track(
        8000,
        &[AudioDescription::pcm_s16le(8000, 1)],
        &[AudioSample::new(&[0; 320], 160); 15],
    )
    .unwrap();
    let file = mux.finish_sync_fragmented(33).unwrap();
    for id in 1..=3 {
        assert_eq!(chunks(&file, id), [0, 4, 5, 6, 7, 8]);
    }
    assert_eq!(chunks(&file, 4), [0, 8, 10]);
    assert_eq!(chunks(&file, 5), [0, 7, 9, 10, 12, 14]);
    // The 30 Hz and 50 Hz clocks intersect only at multiples of 100ms.
    // Frame 3 was already vetoed by track 4.
    let source = SequenceMovie::parse(&file).unwrap();
    let joint = source.to_joint_sync_fragmented(33).unwrap();
    let mut streamed = Vec::new();
    source
        .write_joint_sync_fragmented(33, &mut streamed)
        .unwrap();
    assert_eq!(joint, streamed);
    assert_eq!(chunks(&joint, 1), [0, 6]);
    assert_eq!(chunks(&joint, 5), [0, 10]);
    let track = AvifTrack::parse_track(&file, 1).unwrap();
    for i in chunks(&file, 1) {
        assert_eq!(track.nearest_sync_sample(i), Some(i));
    }
}

#[test]
fn a_dependent_first_packet_or_description_switch_fails_before_output() {
    for (first, second) in [(INTER, KEY), (KEY, INTER)] {
        let mut w = writer(1000);
        w.push_sample(first, 10, true).unwrap();
        w.push_sample(second, 10, true).unwrap();
        let file = w
            .finish_with_descriptions(
                SequenceDescriptions {
                    configs: &[AV1, SequenceConfig::Avif(&[0x81, 0, 0x4c, 0])],
                    indices: &[1, 2],
                },
                None,
                None,
            )
            .unwrap();
        let movie = SequenceMovie::parse(&file).unwrap();
        let mut stream = Vec::new();
        assert!(movie.write_sync_fragmented(u64::MAX, &mut stream).is_err());
        assert!(stream.is_empty());
        assert!(movie.to_fragmented(u64::MAX).is_ok());
    }
}

#[test]
fn a_movie_without_visual_samples_has_no_common_random_access_points() {
    let mut mux = SequenceMuxer::metadata_only(1000).unwrap();
    mux.add_uri_track(
        "urn:test",
        1000,
        &[MetadataSample {
            bytes: b"a",
            duration: 1,
        }],
    )
    .unwrap();
    assert!(matches!(
        mux.finish_sync_fragmented(1),
        Err(ItemError::Missing(_))
    ));
}

#[test]
fn exceeding_the_fragment_budget_never_forces_a_dependent_cut() {
    let mut w = writer(1000);
    w.push_sample(KEY, 1, true).unwrap();
    for _ in 0..65536 {
        w.push_sample(INTER, 1, false).unwrap();
    }
    let file = w.finish(AV1, None).unwrap();
    let movie = SequenceMovie::parse(&file).unwrap();
    assert_eq!(movie.to_sync_fragmented(1), Err(ItemError::Limit));
}

#[test]
fn sdtp_preserves_dependency_bits_and_vetoes_unsafe_starts() {
    let mut w = writer(1000);
    for i in 0..8 {
        w.push_sample(KEY, 10, i == 0).unwrap();
    }
    let mut file = w.finish(AV1, None).unwrap();
    // A single stss entry has exactly the space for eight sdtp entries.
    // With stss gone all samples are declared sync, even the dependent ones.
    let pos = file.windows(4).position(|b| b == b"stss").unwrap();
    file[pos..pos + 4].copy_from_slice(b"sdtp");
    let values = [0x20, 0x10, 0x20, 0x60, 0x20, 0xe0, 0xa8, 0x21];
    file[pos + 8..pos + 16].copy_from_slice(&values);
    let movie = SequenceMovie::parse(&file).unwrap();
    let data = movie.to_sync_fragmented(1).unwrap();
    assert_eq!(chunks(&data, 1), [0, 6, 7]);
    let mut got = Vec::new();
    for (pos, _) in data.windows(4).enumerate().filter(|(_, b)| *b == b"trun") {
        let count = u32::from_be_bytes(data[pos + 8..pos + 12].try_into().unwrap());
        for i in 0..count as usize {
            let flags = pos + 24 + 12 * i;
            got.push(u32::from_be_bytes(data[flags..flags + 4].try_into().unwrap()) >> 20);
        }
    }
    assert_eq!(got, values.map(u32::from));
    let recut = SequenceMovie::parse(&data)
        .unwrap()
        .to_sync_fragmented(1)
        .unwrap();
    assert_eq!(recut, data);
    file[pos + 9] = 0x30;
    assert!(
        SequenceMovie::parse(&file)
            .unwrap()
            .to_fragmented(1)
            .is_err()
    );
}

#[test]
fn cra_without_leading_pictures_is_a_restart_but_even_late_rasl_and_radl_veto_it() {
    for leading in 6..=9 {
        let mut w = writer(1000);
        for kind in [20, 1, 21, 1, leading, 21, 1, 21] {
            w.push_sample(&nal(kind), 10, kind >= 19).unwrap();
        }
        let file = w
            .finish(SequenceConfig::Heic(&hevc_config()), None)
            .unwrap();
        let movie = SequenceMovie::parse(&file).unwrap();
        let data = movie.to_sync_fragmented(1).unwrap();
        assert_eq!(chunks(&data, 1), [0, 5, 7]);
        let raw = movie.to_fragmented(20).unwrap();
        let after = SequenceMovie::parse(&raw)
            .unwrap()
            .to_sync_fragmented(1)
            .unwrap();
        assert_eq!(after, data);
    }
}

#[test]
fn window_and_writer_share_cra_restart_and_dependency_checks() {
    use heif_core::FragmentWindow;
    let mut w = writer(1000);
    for kind in [20, 1, 1, 21, 1, 1, 21, 1, 1] {
        w.push_sample(&nal(kind), 10, kind >= 19).unwrap();
    }
    let file = w
        .finish(SequenceConfig::Heic(&hevc_config()), None)
        .unwrap();
    let data = SequenceMovie::parse(&file)
        .unwrap()
        .to_sync_fragmented(1)
        .unwrap();
    assert_eq!(chunks(&data, 1), [0, 3, 6]);
    let mut window = FragmentWindow::new(data.len());
    let n = window.push(&data).unwrap();
    // Raw and decoded reads cannot be mixed within a partially consumed
    // group. A checkpoint after the last packet is valid before release.
    for i in 0..3 {
        assert_eq!(window.next_packet().unwrap().sample_index, i);
        assert!(window.visual_group(0).is_err());
        assert!(window.discard_group().is_err());
    }
    let boundary = window.checkpoint().unwrap();
    assert_eq!(boundary.offset(), n as u64);
    let m = window.push(&data[n..]).unwrap();
    let (base, track) = window.visual_group(1).unwrap();
    assert_eq!(base, 30);
    assert_eq!(track.samples()[0].bytes, nal(21));
    assert_eq!(track.samples()[2].pts, 20);
    drop(track);
    window.discard_group().unwrap();
    window.push(&data[n + m..]).unwrap();
    assert_eq!(window.visual_group(1).unwrap().0, 60);
    window.restore(&boundary).unwrap();
    assert_eq!(window.push(&data[n..]).unwrap(), m);
    assert_eq!(window.visual_group(1).unwrap().0, 30);
    assert_eq!(window.next_packet().unwrap().sample_index, 3);
    assert!(window.visual_group(1).is_err());
    // Keep PTS monotone but insert a late leading picture, or contradict
    // the sync flag using trun.sample_depends_on. Neither is a clean cut.
    for kind in [6, 8, 9, 0] {
        let mut mutated = data.clone();
        let second = &mut mutated[n..n + m];
        if kind != 0 {
            let pos = second.windows(4).position(|v| v == b"mdat").unwrap() + 4;
            second[pos + 2 * 7 + 4] = kind << 1;
        } else {
            let pos = second.windows(4).position(|v| v == b"trun").unwrap();
            second[pos + 24] = 1;
        }
        let mut w = FragmentWindow::new(data.len());
        assert_eq!(w.push(&mutated).unwrap(), n);
        w.discard_group().unwrap();
        assert_eq!(w.push(&mutated[n..]).unwrap(), m);
        assert!(w.visual_group(1).is_err());
        assert_eq!(w.next_packet().unwrap().sample_index, 3);
    }
}

#[test]
fn vfr_cut_preserves_last_display_duration_across_hidden_packets_and_switches() {
    use heif_core::FragmentWindow;
    for switch in [false, true] {
        let mut w = writer(1000);
        w.push_sample(&nal(20), 10, true).unwrap();
        w.push_non_output_sample(&nal(1), 5, false).unwrap();
        for _ in 0..3 {
            w.push_sample(&nal(20), 10, true).unwrap();
        }
        let c = hevc_config();
        let mut other = c.clone();
        other[1] = 2;
        let file = if switch {
            w.finish_with_descriptions(
                SequenceDescriptions {
                    configs: &[SequenceConfig::Heic(&c), SequenceConfig::Heic(&other)],
                    indices: &[1, 1, 2, 2, 2],
                },
                None,
                None,
            )
            .unwrap()
        } else {
            w.finish(SequenceConfig::Heic(&c), None).unwrap()
        };
        let mut fragments = SequenceMovie::parse(&file)
            .unwrap()
            .to_fragmented(100)
            .unwrap();
        let trun = fragments
            .windows(4)
            .enumerate()
            .filter(|(_, b)| *b == b"trun")
            .nth(usize::from(switch))
            .unwrap()
            .0;
        let offset = trun + 28 + if switch { 0 } else { 32 };
        // The first picture after the hidden packet has PTS 13, DTS 15.
        // A cut at that DTS would incorrectly shorten frame 0 to 10 ticks.
        assert_eq!(&fragments[offset..offset + 4], &(-5i32).to_be_bytes());
        fragments[offset..offset + 4].copy_from_slice(&(-2i32).to_be_bytes());
        let movie = SequenceMovie::parse(&fragments).unwrap();
        let expected = movie.samples(1).unwrap();
        assert_eq!(
            expected.iter().map(|s| s.duration).collect::<Vec<_>>(),
            [13, 0, 7, 10, 10]
        );
        let output = movie.to_sync_fragmented(1).unwrap();
        let mut window = FragmentWindow::new(output.len());
        let mut input = output.as_slice();
        for (dts, n) in [(0, 3), (25, 1), (35, 1)] {
            let used = window.push(input).unwrap();
            input = &input[used..];
            let (base, track) = window.visual_group(1).unwrap();
            assert_eq!(base, dts);
            assert_eq!(track.samples().len(), n);
            for s in track.samples() {
                let original = expected.iter().find(|p| p.dts == base + s.dts).unwrap();
                assert_eq!(
                    (s.duration, s.description_index),
                    (original.duration, original.description_index)
                );
            }
            drop(track);
            window.discard_group().unwrap();
        }
        assert!(input.is_empty());
    }
}

#[test]
fn unsigned_player_export_preserves_reordered_edits_and_physical_payload() {
    use heif_core::{SequenceEdit, SequenceEditList};
    for edited in [false, true] {
        let mut w = SequenceWriter::with_optional_color(
            48,
            36,
            1000,
            SequencePlays::Finite(if edited { 2 } else { 1 }),
            None,
        )
        .unwrap();
        w.set_ctts_version(CttsVersion::V1);
        if edited {
            let edits = [
                SequenceEdit {
                    duration: 2,
                    media_time: None,
                    rate: 65536,
                },
                SequenceEdit::reverse(4, 60, 65536).unwrap(),
                SequenceEdit {
                    duration: 12,
                    media_time: Some(10),
                    rate: 32768,
                },
            ];
            w.set_edits(SequenceEditList::new(500, &edits, Some(8)).unwrap());
        }
        for (rank, kind) in [(0, 20), (3, 19), (1, 20), (2, 1), (4, 19), (5, 21), (6, 20)] {
            w.push_sample_at(&nal(kind), 10, kind >= 19, rank).unwrap();
        }
        let file = w
            .finish(SequenceConfig::Heic(&hevc_config()), None)
            .unwrap();
        let movie = SequenceMovie::parse(&file).unwrap();
        let raw = movie.to_fragmented(10).unwrap();
        let from_flat = movie.to_player_fragmented(10).unwrap();
        let mut from_fragments = Vec::new();
        SequenceMovie::parse(&raw)
            .unwrap()
            .write_player_fragmented(10, &mut from_fragments)
            .unwrap();
        assert_eq!(from_flat, from_fragments);
        assert_eq!(
            SequenceMovie::parse(&from_fragments)
                .unwrap()
                .to_player_fragmented(10)
                .unwrap(),
            from_flat
        );
        let starts = chunks(&from_flat, 1);
        assert_eq!(starts, chunks(&movie.to_sync_fragmented(10).unwrap(), 1));
        // Ten movie ticks are twenty media ticks with the 500 Hz edits.
        assert_eq!(
            starts,
            if edited {
                vec![0, 4, 6]
            } else {
                vec![0, 4, 5, 6]
            }
        );
        assert!(raw.windows(5).any(|s| s == b"trun\x01"));
        assert!(!from_flat.windows(5).any(|s| s == b"trun\x01"));
        assert!(from_flat.windows(5).any(|s| s == b"trun\x00"));
        let before = HeicTrack::parse(&file).unwrap();
        let after = HeicTrack::parse(&from_flat).unwrap();
        assert_eq!(before.frame_count(), after.frame_count());
        assert_eq!(
            before.presentation_duration(),
            after.presentation_duration()
        );
        assert_eq!(
            before.presentation_timescale(),
            after.presentation_timescale()
        );
        assert_eq!(before.plays, after.plays);
        for (a, b) in before.samples().iter().zip(after.samples()) {
            assert_eq!(
                (a.dts, a.pts, a.duration, a.bytes),
                (b.dts, b.pts, b.duration, b.bytes)
            );
        }
        for i in 0..before.frame_count() {
            assert_eq!(before.frame_is_reverse(i), after.frame_is_reverse(i));
            for pass in 0..2 {
                assert_eq!(
                    before.pass_frame_timing(pass, i),
                    after.pass_frame_timing(pass, i)
                );
            }
        }
    }
}
