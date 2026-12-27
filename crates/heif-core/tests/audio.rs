// SPDX-License-Identifier: LGPL-3.0-or-later
use heif_core::{
    AudioDescription, AudioSample, ItemError, MetadataSample, SequenceEdit, SequenceMovie,
    SequenceMuxer,
};

const MONO: AudioDescription<'static> = AudioDescription::pcm_s16le(48_000, 1);
const PRIVATE: AudioDescription<'static> = AudioDescription {
    kind: *b"test",
    extensions: b"\0\0\0\x0bconfabc",
    ..MONO
};

fn edit(start: Option<u64>, duration: u64) -> SequenceEdit {
    SequenceEdit {
        media_time: start,
        duration,
        rate: 1 << 16,
    }
}

#[test]
fn authored_audio_clocks_description_runs_and_edits_survive_a_copy() {
    let mut m = SequenceMuxer::metadata_only(1_000).unwrap();
    let edits = [edit(None, 2), edit(Some(12), 2)];
    let entries = [MONO, AudioDescription::pcm_s16le(48_000, 2)];
    let input = [
        AudioSample::new(&[11; 128], 64),
        AudioSample {
            description_index: 2,
            ..AudioSample::new(&[22; 112], 28)
        },
        AudioSample::new(&[33; 40], 20),
    ];
    assert_eq!(
        m.add_audio_track_with_edits(48_000, &entries, &input, &edits)
            .unwrap(),
        1
    );
    let src = m.finish().unwrap();
    let movie = SequenceMovie::parse(&src).unwrap();
    let mut copy = SequenceMuxer::metadata_only(1_000).unwrap();
    assert_eq!(copy.copy_audio_track(&movie, 1).unwrap(), 1);
    let copied = copy.finish().unwrap();
    for bytes in [&src, &copied] {
        let movie = SequenceMovie::parse(bytes).unwrap();
        let t = movie.track(1).unwrap();
        assert_eq!(
            (t.handler, t.track_duration, t.duration),
            (*b"soun", 4, 112)
        );
        assert_eq!(movie.audio_descriptions(1).unwrap(), entries);
        assert_eq!(movie.audio_edits(1).unwrap(), edits);
        let packets = movie.samples(1).unwrap();
        assert_eq!(
            packets
                .into_iter()
                .map(AudioSample::from)
                .collect::<Vec<_>>(),
            input
        );
        let windows = movie.audio_windows(1).unwrap();
        assert_eq!(
            windows
                .iter()
                .map(|s| (s.pts, s.offset, s.duration))
                .collect::<Vec<_>>(),
            [(96, 12, 52), (148, 0, 28), (176, 0, 16)]
        );
    }
}

#[test]
fn private_descriptions_and_wide_media_duration_do_not_lose_sync_flags() {
    let mut m = SequenceMuxer::metadata_only(48_000).unwrap();
    let frames = [
        AudioSample::new(b"a", u32::MAX),
        AudioSample {
            is_sync: false,
            ..AudioSample::new(b"b", 2)
        },
    ];
    m.add_uri_track(
        "urn:test",
        1,
        &[MetadataSample {
            bytes: b"hello",
            duration: 1,
        }],
    )
    .unwrap();
    assert_eq!(m.add_audio_track(48_000, &[PRIVATE], &frames).unwrap(), 2);
    let b = m.finish().unwrap();
    let movie = SequenceMovie::parse(&b).unwrap();
    assert!(movie.audio_descriptions(1).is_err());
    assert_eq!(movie.audio_descriptions(2).unwrap(), [PRIVATE]);
    assert_eq!(movie.duration, u64::from(u32::MAX) + 2);
    assert!(!movie.samples(2).unwrap()[1].is_sync);
}

#[test]
fn invalid_audio_never_consumes_an_id_or_appends_media() {
    let mut m = SequenceMuxer::metadata_only(48_000).unwrap();
    let sample = AudioSample::new(&[1, 2], 1);
    let bad = |kind, extensions| AudioDescription {
        kind,
        extensions,
        ..MONO
    };
    for entry in [
        bad(*b"mp4a", b""),
        bad(*b"mp4a", b"\0\0\0\x0desds\0\0\0\0a\0\0\0\x0desds\0\0\0\0b"),
        bad(*b"Opus", b"\0\0\0\x0bdOpsabc"),
        bad(*b"enca", b""),
        bad(*b"av01", b""),
        bad(*b"test", b"\0\0\0\x08sinf"),
        bad(*b"test", b"bad"),
        AudioDescription::pcm_s16le(48_000, 0),
        AudioDescription::pcm_s16le(65_536, 1),
        AudioDescription {
            sample_size: 8,
            ..MONO
        },
    ] {
        assert!(m.add_audio_track(48_000, &[entry], &[sample]).is_err());
    }
    assert_eq!(
        m.add_audio_track(48_000, &[MONO; 257], &[sample]),
        Err(ItemError::Limit)
    );
    assert!(m.add_audio_track(48_000, &[], &[sample]).is_err());
    assert!(m.add_audio_track(48_000, &[MONO], &[]).is_err());
    assert!(m.add_audio_track(44_100, &[MONO], &[sample]).is_err());
    for packet in [
        AudioSample {
            description_index: 0,
            ..sample
        },
        AudioSample {
            description_index: 3,
            ..sample
        },
        AudioSample {
            description_index: 2,
            is_sync: false,
            ..sample
        },
        AudioSample::new(&[1, 2], 2),
        AudioSample::new(&[], 1),
        AudioSample::new(b"bad", 0),
    ] {
        assert!(
            m.add_audio_track(48_000, &[MONO, PRIVATE], &[sample, packet])
                .is_err()
        );
    }
    assert!(
        m.add_audio_track_with_edits(48_000, &[MONO], &[sample], &[edit(Some(1), 1)])
            .is_err()
    );
    assert_eq!(m.add_audio_track(48_000, &[MONO], &[sample]).unwrap(), 1);
    let mut fresh = SequenceMuxer::metadata_only(48_000).unwrap();
    fresh.add_audio_track(48_000, &[MONO], &[sample]).unwrap();
    assert_eq!(m.finish().unwrap(), fresh.finish().unwrap());
}

#[test]
fn foreign_audio_entries_cannot_import_nonlocal_or_encrypted_data() {
    let mut m = SequenceMuxer::metadata_only(48_000).unwrap();
    m.add_audio_track(48_000, &[PRIVATE], &[AudioSample::new(&[1], 10)])
        .unwrap();
    let original = m.finish().unwrap();
    for (tag, offset, value) in [
        (b"url ", 7, 0),
        (b"test", 13, 1),
        (b"test", 31, 1),
        (b"test", 21, 0),
    ] {
        let mut file = original.clone();
        let at = file.windows(4).position(|b| b == tag).unwrap();
        file[at + offset] = value;
        let movie = SequenceMovie::parse(&file).unwrap();
        assert!(movie.audio_descriptions(1).is_err());
        let mut m = SequenceMuxer::metadata_only(48_000).unwrap();
        assert!(m.copy_audio_track(&movie, 1).is_err());
    }
    let mut file = original;
    let at = file.windows(4).position(|b| b == b"conf").unwrap();
    file[at..at + 4].copy_from_slice(b"sinf");
    let movie = SequenceMovie::parse(&file).unwrap();
    assert!(movie.audio_descriptions(1).is_err());
}

#[test]
fn reversed_chunk_offsets_keep_decode_order_when_copying_audio() {
    let packets = [AudioSample::new(b"ab", 1), AudioSample::new(b"cd", 1)];
    let mut mux = SequenceMuxer::metadata_only(48_000).unwrap();
    mux.add_audio_track(48_000, &[MONO], &packets).unwrap();
    let mut data = mux.finish().unwrap();
    let offsets = data.windows(4).position(|b| b == b"stco").unwrap() + 12;
    data[offsets..offsets + 8].rotate_left(4);

    let movie = SequenceMovie::parse(&data).unwrap();
    let mut copy = SequenceMuxer::metadata_only(48_000).unwrap();
    copy.copy_audio_track(&movie, 1).unwrap();
    let result = copy.finish().unwrap();
    let output = SequenceMovie::parse(&result).unwrap();
    let samples: Vec<_> = output
        .sample_iter(1)
        .unwrap()
        .map(AudioSample::from)
        .collect();
    assert_eq!(samples, [packets[1], packets[0]]);
}

#[test]
fn opus_channel_mapping_and_known_configurations_must_agree() {
    let mut mux = SequenceMuxer::metadata_only(48_000).unwrap();
    let packet = AudioSample::new(&[0xf8, 0xff, 0xfe], 960);
    let opus = AudioDescription {
        kind: *b"Opus",
        extensions: b"\0\0\0\x13dOps\0\x01\x01\x38\0\0\xbb\x80\0\0\0",
        ..MONO
    };
    for invalid in [
        AudioDescription {
            kind: *b"sowt",
            ..opus
        },
        AudioDescription {
            channels: 2,
            ..opus
        },
        AudioDescription {
            sample_rate: 44100,
            ..opus
        },
        AudioDescription {
            extensions: b"\0\0\0\x16dOps\0\x01\x01\x38\0\0\xbb\x80\0\0\x01\x01\0\x02",
            ..opus
        },
    ] {
        assert!(mux.add_audio_track(48_000, &[invalid], &[packet]).is_err());
    }
    mux.add_audio_track(48_000, &[opus], &[packet]).unwrap();
    let file = mux.finish().unwrap();
    assert_eq!(
        SequenceMovie::parse(&file)
            .unwrap()
            .audio_descriptions(1)
            .unwrap(),
        [opus]
    );
}
