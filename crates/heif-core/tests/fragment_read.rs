// SPDX-License-Identifier: LGPL-3.0-or-later
//! Fragment layouts independent of the muxer, including FFmpeg's hybrid
//! and delay_moov conventions.
use heif_core::{Boxes, ItemError, SequenceLimits, SequenceMovie};

#[allow(dead_code)]
#[path = "sequence/fixture.rs"]
mod fixture;

fn atom(kind: &[u8; 4], data: &[u8]) -> Vec<u8> {
    [&((8 + data.len()) as u32).to_be_bytes()[..], kind, data].concat()
}

fn words(kind: &[u8; 4], values: &[u32]) -> Vec<u8> {
    atom(
        kind,
        &values
            .iter()
            .flat_map(|n| n.to_be_bytes())
            .collect::<Vec<_>>(),
    )
}

fn get<'a>(data: &'a [u8], kind: &[u8; 4]) -> &'a [u8] {
    Boxes::new(data)
        .map(Result::unwrap)
        .find(|b| b.kind == *kind)
        .unwrap()
        .payload
}

fn patch(data: &mut [u8], kind: &[u8; 4], field: usize, n: u32) {
    let pos = data.windows(4).position(|w| w == kind).unwrap() + 4 + 4 * field;
    data[pos..pos + 4].copy_from_slice(&n.to_be_bytes());
}

fn init(hybrid: bool, edits: &[u32]) -> Vec<u8> {
    let input = fixture::file([b"a", b"b", b"c"], &[0x81, 0, 12, 0], false, false);
    let moov = get(&input, b"moov");
    let trak = get(moov, b"trak");
    let mdia = get(trak, b"mdia");
    let minf = get(mdia, b"minf");
    let stbl = get(minf, b"stbl");
    let mut file = atom(b"ftyp", get(&input, b"ftyp"));
    let table = if hybrid {
        file = input[..input.windows(4).position(|w| w == b"moov").unwrap() - 4].to_vec();
        [stbl, &words(b"ctts", &[0, 2, 2, 0, 1, 6])].concat()
    } else {
        [
            atom(b"stsd", get(stbl, b"stsd")),
            words(b"stts", &[0, 0]),
            words(b"stsc", &[0, 0]),
            words(b"stco", &[0, 0]),
            words(b"stsz", &[0, 0, 0]),
        ]
        .concat()
    };
    let info = [
        atom(b"vmhd", get(minf, b"vmhd")),
        atom(b"dinf", get(minf, b"dinf")),
        atom(b"stbl", &table),
    ]
    .concat();
    let media = [
        atom(b"mdhd", get(mdia, b"mdhd")),
        atom(b"hdlr", get(mdia, b"hdlr")),
        atom(b"minf", &info),
    ]
    .concat();
    let mut track = atom(b"tkhd", get(trak, b"tkhd"));
    if !edits.is_empty() {
        track.extend(atom(b"edts", &words(b"elst", edits)));
    }
    track.extend(atom(b"mdia", &media));
    let trex = words(b"trex", &[0, 2, 1, 3, 1, 0x0101_0000]);
    let movie = [
        atom(b"mvhd", get(moov, b"mvhd")),
        atom(b"trak", &track),
        atom(b"mvex", &trex),
    ]
    .concat();
    file.extend(atom(b"moov", &movie));
    if !hybrid {
        for (kind, index) in [(b"mdhd", 4), (b"mvhd", 4), (b"tkhd", 5)] {
            patch(&mut file, kind, index, 0);
        }
    }
    file
}

// First run has a moof-relative data offset, later runs inherit the
// previous end. Each traf uses the selected track's trex by default.
fn append(file: &mut Vec<u8>, number: u32, dts: u32, runs: &[Vec<u8>], data: &[u8]) {
    let traf = [
        words(b"tfhd", &[0x20000, 2]),
        words(b"tfdt", &[1 << 24, 0, dts]),
        runs.concat(),
    ]
    .concat();
    let mut moof = atom(
        b"moof",
        &[words(b"mfhd", &[0, number]), atom(b"traf", &traf)].concat(),
    );
    let offset = moof.len() as u32 + 8;
    patch(&mut moof, b"trun", 2, offset);
    file.extend(moof);
    file.extend(atom(b"mdat", data));
}

fn ordinary() -> Vec<u8> {
    let mut file = init(false, &[]);
    append(
        &mut file,
        1,
        0,
        &[
            words(b"trun", &[5, 2, 0, 0x0200_0000]),
            words(b"trun", &[0, 1]),
        ],
        b"abc",
    );
    append(
        &mut file,
        2,
        9,
        &[words(b"trun", &[0x701, 1, 0, 2, 2, 0])],
        b"de",
    );
    file
}

#[test]
fn default_fields_implicit_continuation_sync_and_cursor() {
    let file = ordinary();
    let movie = SequenceMovie::parse(&file).unwrap();
    assert!(movie.is_fragmented());
    assert_eq!(movie.duration, 1000);
    let t = movie.avif_track(2).unwrap();
    assert_eq!(t.nearest_sync_sample(2), Some(0));
    assert_eq!(t.nearest_sync_sample(3), Some(3));
    assert_eq!(t.sample_at_pts(10), Some(3));
    assert!(matches!(
        movie.samples_with_limit(2, 1),
        Err(ItemError::Limit)
    ));
    let mut it = movie.sample_iter(2).unwrap();
    drop(movie);
    for (i, b) in [b"a".as_slice(), b"b", b"c", b"de"].into_iter().enumerate() {
        assert_eq!(it.len(), 4 - i);
        let s = it.next().unwrap();
        assert_eq!(s.bytes, b);
        assert_eq!(s.pts, i as u64 * 3);
        assert_eq!(s.is_sync, i == 0 || i == 3);
    }
    assert!(it.next().is_none());
    assert!(it.next().is_none());
}

#[test]
fn absolute_base_signed_offset_and_tfhd_defaults() {
    let mut file = init(false, &[]);
    let traf = [
        words(b"tfhd", &[0x39, 2, 0, 0, 7, 2, 0x0200_0000]),
        words(b"trun", &[1, 2, (-3i32) as u32]),
    ]
    .concat();
    let mut moof = atom(
        b"moof",
        &[words(b"mfhd", &[0, 1]), atom(b"traf", &traf)].concat(),
    );
    let end = (file.len() + moof.len() + 8 + 3) as u32;
    patch(&mut moof, b"tfhd", 3, end);
    file.extend(moof);
    file.extend(atom(b"mdat", b"xyzz"));
    let movie = SequenceMovie::parse(&file).unwrap();
    let s = movie.samples(2).unwrap();
    assert_eq!(
        (s[1].bytes, s[1].dts, s[1].duration, s[1].is_sync),
        (b"zz".as_slice(), 7, 7, true)
    );
}

#[test]
fn populated_moov_and_signed_offsets_have_one_presentation_order() {
    let mut file = init(true, &[]);
    append(
        &mut file,
        1,
        11,
        &[words(b"trun", &[0x0100_0801, 2, 0, (-5i32) as u32, 0])],
        b"de",
    );
    let movie = SequenceMovie::parse(&file).unwrap();
    let t = movie.avif_track(0).unwrap();
    assert_eq!(t.duration, 17);
    assert_eq!(t.frame_count(), 5);
    assert_eq!(t.sample_in_output_order(2), Some(3));
    assert_eq!(t.sample_in_output_order(3), Some(2));
    assert_eq!(t.composition_time(3), Some(6));
    assert_eq!(t.samples()[3].dts, 11);
    assert_eq!(
        movie
            .sample_iter(0)
            .unwrap()
            .flat_map(|s| s.bytes)
            .copied()
            .collect::<Vec<_>>(),
        b"abcde"
    );
    let limits = SequenceLimits {
        max_sequence_frames: 4,
        max_index_bytes: 0,
    };
    assert!(matches!(
        SequenceMovie::parse_with_limits(&file, limits),
        Err(ItemError::Limit)
    ));
}

#[test]
fn final_open_edit_starts_at_composition_origin_after_gap() {
    let mut file = init(false, &[0, 2, 250, u32::MAX, 65536, 0, 6, 65536]);
    append(
        &mut file,
        1,
        0,
        &[words(b"trun", &[0x805, 3, 0, 0, 6, 9, 3])],
        b"abc",
    );
    let movie = SequenceMovie::parse(&file).unwrap();
    let t = movie.avif_track(2).unwrap();
    assert_eq!(t.frame_count(), 3);
    assert_eq!(
        t.frame_timing(0).unwrap().pts * 4,
        u64::from(t.presentation_timescale())
    );
    assert_eq!(t.frame_timing(1).unwrap().sample_index, 2);
    assert_eq!(
        t.presentation_duration() * 44,
        47 * u64::from(t.presentation_timescale())
    );
    assert_eq!(movie.duration, 1069);
    for (field, n) in [(0, 1), (2, 0), (6, 7), (7, 0)] {
        let mut bad = file.clone();
        patch(&mut bad, b"elst", field, n);
        assert!(SequenceMovie::parse(&bad).is_err());
    }
}

#[test]
fn invalid_runs_and_resource_limits_are_rejected_before_output() {
    let file = ordinary();
    for (kind, field, value) in [
        (b"trex", 2, 0),
        (b"trex", 3, 0),
        (b"trex", 4, 0),
        (b"tfhd", 1, 99),
        (b"tfdt", 2, 1),
        (b"mfhd", 1, 2),
        (b"trun", 0, 0x405),
        (b"trun", 1, 0),
        (b"trun", 1, u32::MAX),
        (b"trun", 2, 0),
        (b"trun", 2, i32::MIN as u32),
        (b"trun", 3, 0x10000),
        (b"mdhd", 4, 100),
        (b"mvhd", 4, 1001),
    ] {
        let mut bad = file.clone();
        patch(&mut bad, kind, field, value);
        assert!(
            SequenceMovie::parse(&bad).is_err(),
            "{kind:?} {field} {value}"
        );
    }
    for (max_sequence_frames, max_index_bytes) in [(3, 0), (0, 1)] {
        let limits = SequenceLimits {
            max_sequence_frames,
            max_index_bytes,
        };
        assert!(matches!(
            SequenceMovie::parse_with_limits(&file, limits),
            Err(ItemError::Limit)
        ));
    }
}

#[test]
fn overlapping_runs_and_duplicate_composition_times_fail_closed() {
    let mut overlap = init(false, &[]);
    append(
        &mut overlap,
        1,
        0,
        &[words(b"trun", &[5, 2, 0, 0]), words(b"trun", &[1, 1, 0])],
        b"abc",
    );
    let a = overlap.windows(4).position(|w| w == b"trun").unwrap() + 12;
    let b = overlap.windows(4).rposition(|w| w == b"trun").unwrap() + 12;
    overlap.copy_within(a..a + 4, b);
    assert!(matches!(
        SequenceMovie::parse(&overlap),
        Err(ItemError::Invalid("overlapping fragment runs"))
    ));
    let mut duplicate = init(false, &[]);
    append(
        &mut duplicate,
        1,
        0,
        &[words(b"trun", &[0x805, 2, 0, 0, 3, 0])],
        b"ab",
    );
    let movie = SequenceMovie::parse(&duplicate).unwrap();
    assert!(movie.sample_iter(2).is_err());
    assert!(movie.avif_track(2).is_err());
}

#[test]
fn only_the_empty_pcm_timing_placeholder_is_ignored() {
    use heif_core::{AudioDescription, AudioSample, SequenceMuxer};

    let mut mux = SequenceMuxer::metadata_only(48_000).unwrap();
    mux.add_audio_track(
        48_000,
        &[AudioDescription::pcm_s16le(48_000, 1)],
        &[AudioSample::new(&[1; 16], 8); 2],
    )
    .unwrap();
    let mut file = mux.finish_fragmented(8).unwrap();
    // An empty stts with one zero-count, unit-duration entry is emitted
    // by FFmpeg when remuxing PCM with empty_moov.
    for kind in [b"moov", b"trak", b"mdia", b"minf", b"stbl", b"stts"] {
        let at = file.windows(4).position(|w| w == kind).unwrap() - 4;
        let length = u32::from_be_bytes(file[at..at + 4].try_into().unwrap());
        file[at..at + 4].copy_from_slice(&(length + 8).to_be_bytes());
    }
    patch(&mut file, b"stts", 1, 1);
    let at = file.windows(4).position(|w| w == b"stts").unwrap() + 12;
    file.splice(at..at, 1u64.to_be_bytes());
    let movie = SequenceMovie::parse(&file).unwrap();
    assert_eq!(movie.audio_windows(1).unwrap().len(), 2);
    assert_eq!(movie.track(1).unwrap().duration, 16);
    patch(&mut file, b"stts", 2, 1);
    assert!(SequenceMovie::parse(&file).is_err());
}

#[test]
fn zero_composition_offsets_preserve_declared_timing_mode() {
    let mut file = init(false, &[]);
    append(
        &mut file,
        1,
        0,
        &[words(b"trun", &[0x805, 2, 0, 0, 0, 0])],
        b"ab",
    );
    let movie = SequenceMovie::parse(&file).unwrap();
    assert!(movie.avif_track(2).unwrap().has_composition_offsets());
}
