// SPDX-License-Identifier: LGPL-3.0-or-later
use heif_core::{
    AudioDescription, AudioSample, AuxiliaryOptions, AuxiliaryStream, ItemError, MetadataSample,
    SampleMetadata, SequenceLimits, SequenceMovie, SequenceMuxer, TaiClockInfo, TaiTimestamp,
    TrackMetadata,
};

fn fixture(interleaved: bool, annotate: bool) -> Vec<u8> {
    let mut m = SequenceMuxer::metadata_only(1000).unwrap();
    for _ in 0..2 {
        m.add_uri_track(
            "urn:example:test",
            1000,
            &[b"A", b"B", b"C", b"D", b"E"].map(|bytes| MetadataSample {
                bytes,
                duration: 10,
            }),
        )
        .unwrap();
    }
    if annotate {
        let metadata = TrackMetadata {
            content_id: Some("track identifier".into()),
            clocks: vec![Some(TaiClockInfo {
                clock_drift_rate: -1,
                ..Default::default()
            })],
            samples: (0..5)
                .map(|i| SampleMetadata {
                    timestamp: (i == 0 || i == 4).then_some(TaiTimestamp {
                        tai_timestamp: 31 + i,
                        ..Default::default()
                    }),
                    content_id: (i == 1 || i == 3).then(|| format!("frame {i}")),
                })
                .collect(),
            extra: vec![AuxiliaryStream {
                kind: *b"test",
                parameter: 7,
                samples: vec![vec![1; 255], vec![], vec![2; 7], vec![4; 7], vec![]],
            }],
        };
        m.set_track_metadata(
            1,
            &metadata,
            AuxiliaryOptions {
                interleaved,
                ..Default::default()
            },
        )
        .unwrap();
    }
    m.finish().unwrap()
}

fn pos(file: &[u8], kind: &[u8; 4]) -> usize {
    file.windows(4).position(|s| s == kind).unwrap()
}

fn word(data: &[u8], at: usize) -> u32 {
    u32::from_be_bytes(data[at..at + 4].try_into().unwrap())
}

fn put(data: &mut [u8], at: usize, value: u32) {
    data[at..at + 4].copy_from_slice(&value.to_be_bytes());
}

fn grow(data: &mut [u8], kind: &[u8; 4], delta: u32) {
    let at = pos(data, kind) - 4;
    let new = word(data, at) + delta;
    put(data, at, new);
}

#[test]
fn fragment_relocates_all_auxiliary_streams_and_retains_absences() {
    for interleaved in [false, true] {
        let src = fixture(interleaved, true);
        let initial = SequenceMovie::parse(&src).unwrap();
        let expected = initial.track_metadata(1).unwrap();
        assert_eq!(expected.content_id.as_deref(), Some("track identifier"));
        assert_eq!(expected.samples[4].timestamp.unwrap().tai_timestamp, 35);
        let mut out = Vec::new();
        initial.write_fragmented(20, &mut out).unwrap();
        assert_eq!(out, initial.to_fragmented(20).unwrap());
        assert!(pos(&out, b"saiz") > pos(&out, b"moof"));
        let movie = SequenceMovie::parse(&out).unwrap();
        assert_eq!(movie.track_metadata(1).unwrap(), expected);
        for duration in [10, 30, 50] {
            let recut = movie.to_fragmented(duration).unwrap();
            assert_eq!(recut, initial.to_fragmented(duration).unwrap());
            assert_eq!(
                SequenceMovie::parse(&recut)
                    .unwrap()
                    .track_metadata(1)
                    .unwrap(),
                expected
            );
        }
        assert_eq!(
            movie.track(1).unwrap().auxiliary_types().unwrap(),
            [(*b"stai", 0), (*b"suid", 0), (*b"test", 7)]
        );
        assert!(
            movie
                .track(2)
                .unwrap()
                .auxiliary_types()
                .unwrap()
                .is_empty()
        );
        for id in [1, 2] {
            let samples: Vec<_> = movie.sample_iter(id).unwrap().map(|s| s.bytes).collect();
            assert_eq!(samples, [b"A", b"B", b"C", b"D", b"E"]);
        }
    }
}

#[test]
fn reject_invalid_pairs_offsets_overlaps_and_charge_side_index() {
    let file = fixture(true, true);
    let f = SequenceMovie::parse(&file)
        .unwrap()
        .to_fragmented(20)
        .unwrap();
    let sizes = pos(&f, b"saiz");
    let offsets = pos(&f, b"saio");
    let trun = pos(&f, b"trun");
    for (at, value) in [
        (sizes, 0),
        (sizes + 17, 3),
        (offsets + 16, 2),
        (offsets + 20, u32::MAX),
        (offsets + 20, word(&f, trun + 12)),
    ] {
        let mut invalid = f.clone();
        put(&mut invalid, at, value);
        assert!(SequenceMovie::parse(&invalid).is_err(), "{at}");
    }
    let plain = fixture(true, false);
    let plain = SequenceMovie::parse(&plain)
        .unwrap()
        .to_fragmented(20)
        .unwrap();
    let limits = |max_index_bytes| SequenceLimits {
        max_index_bytes,
        ..Default::default()
    };
    let bound = (1..32)
        .map(|n| n * 128)
        .find(|&n| SequenceMovie::parse_with_limits(&plain, limits(n)).is_ok())
        .unwrap();
    assert!(matches!(
        SequenceMovie::parse_with_limits(&f, limits(bound)),
        Err(ItemError::Limit)
    ));
}

fn grouped_audio(kind: &[u8; 4]) -> Vec<u8> {
    let mut mux = SequenceMuxer::metadata_only(1000).unwrap();
    mux.add_audio_track(
        48000,
        &[AudioDescription::pcm_s16le(48000, 1)],
        &[AudioSample::new(&[1; 960], 480); 5],
    )
    .unwrap();
    let mut file = mux.finish().unwrap();
    let mut group = b"\0\0\0\x1asgpd\x01\0\0\0".to_vec();
    group.extend(kind);
    group.extend([2u32, 1].into_iter().flat_map(u32::to_be_bytes));
    group.extend((-2i16).to_be_bytes());
    group.extend(b"\0\0\0\x24sbgp\0\0\0\0");
    group.extend(kind);
    group.extend([2u32, 3, 1, 2, 0].into_iter().flat_map(u32::to_be_bytes));
    let start = pos(&file, b"stbl") - 4;
    let end = start + word(&file, start) as usize;
    for kind in [b"moov", b"trak", b"mdia", b"minf", b"stbl"] {
        grow(&mut file, kind, group.len() as u32);
    }
    file.splice(end..end, group);
    file
}

#[test]
fn flatten_global_and_local_recovery_runs_without_losing_zero_or_absent_values() {
    for kind in [b"roll", b"prol"] {
        let file = grouped_audio(kind);
        let flat = SequenceMovie::parse(&file).unwrap();
        let mut fragments = flat.to_fragmented(20).unwrap();
        let movie = SequenceMovie::parse(&fragments).unwrap();
        assert_eq!(
            movie.recovery_distances(1).unwrap(),
            flat.recovery_distances(1).unwrap()
        );
        assert_eq!(
            movie.recovery_distances(1).unwrap(),
            Some((*kind, vec![Some(-2), Some(-2), Some(-2), None, None]))
        );

        // Add a local description to traf 1 and point that fragment at it.
        let mut local = file[pos(&file, b"sgpd") - 4..][..26].to_vec();
        local[24..].copy_from_slice(&0i16.to_be_bytes());
        let map = pos(&fragments, b"sbgp");
        let trun = pos(&fragments, b"trun");
        let offset = word(&fragments, trun + 12);
        put(&mut fragments, trun + 12, offset + 26);
        put(&mut fragments, map + 20, 0x10001);
        grow(&mut fragments, b"moof", 26);
        grow(&mut fragments, b"traf", 26);
        fragments.splice(map - 4..map - 4, local);
        let movie = SequenceMovie::parse(&fragments).unwrap();
        let expected = Some((*kind, vec![Some(0), Some(0), Some(-2), None, None]));
        assert_eq!(movie.recovery_distances(1).unwrap(), expected);
        let recut = movie.to_fragmented(30).unwrap();
        let after = SequenceMovie::parse(&recut).unwrap();
        assert_eq!(after.recovery_distances(1).unwrap(), expected);
        assert_eq!(after.audio_preroll(1, 1).unwrap(), Some(1..1));
        assert_eq!(after.audio_preroll(1, 2).unwrap(), Some(0..2));
        assert_eq!(after.audio_preroll(1, 3).unwrap(), None);
        let mut mux = SequenceMuxer::metadata_only(1000).unwrap();
        mux.copy_audio_track(&movie, 1).unwrap();
        let copied = mux.finish().unwrap();
        assert_eq!(
            SequenceMovie::parse(&copied)
                .unwrap()
                .recovery_distances(1)
                .unwrap(),
            expected
        );

        for index in [2, 0x10000, 0x10002, u32::MAX] {
            let mut invalid = fragments.clone();
            let map = pos(&invalid, b"sbgp");
            put(&mut invalid, map + 20, index);
            assert!(
                SequenceMovie::parse(&invalid)
                    .and_then(|m| m.recovery_distances(1))
                    .is_err()
            );
        }
    }
}

#[test]
fn wide_offsets_follow_each_trun_in_interleaved_fragment_media() {
    let mut mux = SequenceMuxer::metadata_only(1000).unwrap();
    mux.add_uri_track(
        "urn:example:test",
        1000,
        &[b"A", b"B", b"C", b"D", b"E"].map(|bytes| MetadataSample {
            bytes,
            duration: 10,
        }),
    )
    .unwrap();
    let fields = TrackMetadata {
        extra: vec![AuxiliaryStream {
            kind: *b"data",
            parameter: 3,
            samples: vec![vec![1], vec![2], vec![3, 6], vec![], vec![5]],
        }],
        ..Default::default()
    };
    mux.set_track_metadata(1, &fields, Default::default())
        .unwrap();
    let mut f = mux.finish_fragmented(20).unwrap();
    // Split the media run and alternate one byte of media and one byte
    // of annotations. 20 extra bytes for trun, 12 for the second wide offset.
    let trun = pos(&f, b"trun");
    let first = word(&f, trun + 12) + 32;
    put(&mut f, trun - 4, 32);
    put(&mut f, trun + 8, 1);
    put(&mut f, trun + 12, first);
    let mut second = f[trun - 4..trun + 16].to_vec();
    put(&mut second, 16, first + 2);
    f.splice(trun + 28..trun + 28, second);
    let saio = pos(&f, b"saio");
    f[saio + 4] = 1;
    put(&mut f, saio + 16, 2);
    f.splice(
        saio + 20..saio + 24,
        [first + 1, first + 3]
            .map(u64::from)
            .into_iter()
            .flat_map(u64::to_be_bytes),
    );
    grow(&mut f, b"moof", 32);
    grow(&mut f, b"traf", 32);
    grow(&mut f, b"saio", 12);
    let data = pos(&f, b"mdat") + 4;
    f[data..data + 4].copy_from_slice(b"A\x01B\x02");
    let movie = SequenceMovie::parse(&f).unwrap();
    assert_eq!(movie.track_metadata(1).unwrap().extra, fields.extra);
    // The following two moofs use separate 32-bit auxiliary offsets.
    // The absent annotation for D must not shift E onto the wrong sample.
    assert_eq!(movie.sample_chunk_starts(1).unwrap(), [0, 1, 2, 4]);
    let media = movie
        .sample_iter(1)
        .unwrap()
        .map(|s| s.bytes)
        .collect::<Vec<_>>();
    assert_eq!(media, [b"A", b"B", b"C", b"D", b"E"]);
    let mut window = heif_core::FragmentWindow::new(f.len());
    let mut n = 0;
    while window.position() < f.len() as u64 {
        let at = window.position() as usize;
        assert_ne!(window.push(&f[at..(at + 13).min(f.len())]).unwrap(), 0);
        while let Some(packet) = window.next_packet() {
            assert_eq!(packet.sample_index, n);
            assert_eq!(packet.bytes, media[n]);
            n += 1;
        }
    }
    assert_eq!(n, 5);
    let recut = movie.to_fragmented(10).unwrap();
    assert_eq!(
        SequenceMovie::parse(&recut)
            .unwrap()
            .track_metadata(1)
            .unwrap()
            .extra,
        fields.extra
    );

    put(&mut f, saio + 28, u32::MAX);
    assert!(SequenceMovie::parse(&f).is_err());
}

#[test]
fn hybrid_auxiliary_offsets_cannot_escape_their_address_space() {
    let mut prefix = fixture(true, true);
    let initial = SequenceMovie::parse(&prefix).unwrap();
    let expected = initial.track_metadata(1).unwrap();
    let mut tail = initial.to_fragmented(50).unwrap();
    let mvex = pos(&tail, b"mvex") - 4;
    let len = word(&tail, mvex);
    grow(&mut prefix, b"moov", len);
    prefix.extend(&tail[mvex..mvex + len as usize]);
    // Shift both tracks' decode clocks past the prefix.
    let first = pos(&tail, b"tfdt");
    let second = first + 4 + pos(&tail[first + 4..], b"tfdt");
    for at in [first, second] {
        put(&mut tail, at + 12, 50);
    }
    prefix.extend(&tail[pos(&tail, b"moof") - 4..]);
    let result = SequenceMovie::parse(&prefix)
        .unwrap()
        .track_metadata(1)
        .unwrap();
    assert_eq!(result.samples[..5], expected.samples);
    assert_eq!(result.samples[5..], expected.samples);
    assert_eq!(result.extra[0].samples[5..], expected.extra[0].samples);

    let recut = SequenceMovie::parse(&prefix)
        .unwrap()
        .to_fragmented(70)
        .unwrap();
    let after = SequenceMovie::parse(&recut).unwrap();
    assert_eq!(after.track_metadata(1).unwrap(), result);
    assert_eq!(after.sample_chunk_starts(1).unwrap(), [0, 7]);

    let saio = pos(&prefix, b"saio");
    let moof = pos(&prefix, b"moof");
    let next_media = moof + pos(&prefix[moof..], b"mdat") + 4;
    put(&mut prefix, saio + 20, next_media as u32);
    assert!(SequenceMovie::parse(&prefix).is_err());
}

#[test]
fn combined_roll_and_prol_keep_separate_namespaces_and_require_the_longer_preroll() {
    let mut file = grouped_audio(b"roll");
    let other = grouped_audio(b"prol");
    let mut group = other[pos(&other, b"sgpd") - 4..].to_vec();
    group[24..26].copy_from_slice(&(-1i16).to_be_bytes());
    for kind in [b"moov", b"trak", b"mdia", b"minf", b"stbl"] {
        grow(&mut file, kind, group.len() as u32);
    }
    file.extend(group);
    let flat = SequenceMovie::parse(&file).unwrap();
    let expected = vec![
        (*b"prol", vec![Some(-1), Some(-1), Some(-1), None, None]),
        (*b"roll", vec![Some(-2), Some(-2), Some(-2), None, None]),
    ];
    assert_eq!(flat.recovery_groups(1).unwrap(), expected);
    assert!(flat.recovery_distances(1).is_err());
    assert!(flat.audio_preroll(1, 1).is_err());
    assert!(flat.audio_preroll(1, 5).is_err());
    let first = flat.to_fragmented(10).unwrap();
    let recut = SequenceMovie::parse(&first)
        .unwrap()
        .to_fragmented(20)
        .unwrap();
    let after = SequenceMovie::parse(&recut).unwrap();
    assert_eq!(after.recovery_groups(1).unwrap(), expected);
    assert_eq!(after.audio_preroll(1, 2).unwrap(), Some(0..2));
    let mut mux = SequenceMuxer::metadata_only(1000).unwrap();
    mux.copy_audio_track(&after, 1).unwrap();
    let copied = mux.finish().unwrap();
    assert_eq!(
        SequenceMovie::parse(&copied)
            .unwrap()
            .recovery_groups(1)
            .unwrap(),
        expected
    );
    let i = pos(&file, b"prol");
    file[i..i + 4].copy_from_slice(b"roll");
    let bad = SequenceMovie::parse(&file).unwrap();
    assert!(bad.to_fragmented(10).is_err());
}

#[test]
fn joint_fragmentation_merges_visual_cuts_requiring_audio_preroll() {
    use heif_core::{
        SequenceConfig, SequenceDescriptions, SequencePlays, SequenceWriter, VisualHandler,
    };
    let grouped = grouped_audio(b"roll");
    let audio = SequenceMovie::parse(&grouped).unwrap();
    let mut video =
        SequenceWriter::with_optional_color(48, 36, 1000, SequencePlays::Finite(1), None).unwrap();
    for _ in 0..5 {
        video
            .push_sample(&[0x0a, 1, 0, 0x32, 1, 0x10], 10, true)
            .unwrap();
    }
    let mut mux = SequenceMuxer::new(1000).unwrap();
    video
        .finish_into(
            &mut mux,
            VisualHandler::Video,
            SequenceDescriptions::single(&SequenceConfig::Avif(&[0x81, 0, 12, 0])),
            None,
            None,
        )
        .unwrap();
    mux.copy_audio_track(&audio, 1).unwrap();
    let file = mux.finish().unwrap();
    let source = SequenceMovie::parse(&file).unwrap();
    let visual = source.to_sync_fragmented(1).unwrap();
    let after = SequenceMovie::parse(&visual).unwrap();
    assert_eq!(after.sample_chunk_starts(1).unwrap(), [0, 1, 2, 3, 4]);
    let joint = after.to_joint_sync_fragmented(1).unwrap();
    let movie = SequenceMovie::parse(&joint).unwrap();
    // First three PCM packets are explicitly grouped, even though PCM
    // by itself does not require decoder history.
    assert_eq!(movie.sample_chunk_starts(1).unwrap(), [0, 3, 4]);
    assert_eq!(movie.sample_chunk_starts(2).unwrap(), [0, 3, 4]);
}
