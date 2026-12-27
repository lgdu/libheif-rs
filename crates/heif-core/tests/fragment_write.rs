// SPDX-License-Identifier: LGPL-3.0-or-later
use heif_core::{
    AudioDescription, AudioSample, AvifTrack, Boxes, CttsVersion, HeicTrack, ItemError,
    MetadataSample, PrimaryItem, SequenceConfig, SequenceDescriptions, SequenceEdit, SequenceMovie,
    SequenceMuxer, SequencePlays, SequenceWriter, SingleImage, VisualHandler,
};
use std::io;

const AV1: SequenceConfig<'_> = SequenceConfig::Avif(&[0x81, 0, 12, 0]);
const MONO: SequenceConfig<'_> = SequenceConfig::Avif(&[0x81, 0, 28, 0]);

fn writer() -> SequenceWriter {
    SequenceWriter::with_optional_color(48, 36, 1000, SequencePlays::Finite(2), None).unwrap()
}

fn roundtrip(file: &[u8], duration: u64, count: usize) -> Vec<u8> {
    let before = SequenceMovie::parse(file).unwrap();
    let bytes = before.to_fragmented(duration).unwrap();
    let mut stream = Vec::new();
    before.write_fragmented(duration, &mut stream).unwrap();
    assert_eq!(bytes, stream);
    let fragments = Boxes::new(&bytes)
        .map(Result::unwrap)
        .filter(|b| &b.kind == b"moof")
        .count();
    assert_eq!(fragments, count);
    let after = SequenceMovie::parse(&bytes).unwrap();
    assert!(after.is_fragmented());
    assert_eq!(after.to_fragmented(duration).unwrap(), bytes);
    assert_eq!(before.timescale, after.timescale);
    assert_eq!(before.duration, after.duration);
    assert_eq!(before.tracks().len(), after.tracks().len());
    for track in before.tracks() {
        let got = after.track(track.id).unwrap();
        assert_eq!(got.handler, track.handler);
        assert_eq!(got.timescale, track.timescale);
        assert_eq!(got.duration, track.duration);
        assert_eq!(got.track_duration, track.track_duration);
        assert_eq!(got.references(), track.references());
        let a = before.sample_iter(track.id).unwrap();
        let b = after.sample_iter(track.id).unwrap();
        assert_eq!(a.len(), b.len());
        for (x, y) in a.zip(b) {
            assert_eq!(x.bytes, y.bytes);
            assert_eq!(x.description_index, y.description_index);
            assert_eq!(x.is_sync, y.is_sync);
            assert_eq!((x.dts, x.decode_duration), (y.dts, y.decode_duration));
            assert_eq!((x.pts, x.duration), (y.pts, y.duration));
        }
    }
    bytes
}

#[test]
fn cover_alpha_metadata_and_audio_share_decode_windows_and_real_ids() {
    let cover = SingleImage::Avif {
        config: [0x81, 0, 12, 0],
        packet: b"cover",
    }
    .mux(16, 16)
    .unwrap();
    let mut w = writer();
    w.set_cover(&cover).unwrap();
    for (i, dt) in [20, 35, 25].into_iter().enumerate() {
        w.push_sample(&[i as u8], dt, i != 1).unwrap();
        w.push_alpha(&[255 - i as u8], true).unwrap();
    }
    let mut mux = SequenceMuxer::new(1000).unwrap();
    w.finish_into(
        &mut mux,
        VisualHandler::Picture,
        SequenceDescriptions::single(&AV1),
        Some(SequenceDescriptions::single(&MONO)),
        None,
    )
    .unwrap();
    mux.add_uri_track(
        "urn:caption",
        100,
        &[MetadataSample {
            bytes: b"one",
            duration: 8,
        }],
    )
    .unwrap();
    let audio = AudioDescription::pcm_s16le(8000, 1);
    mux.add_audio_track(8000, &[audio], &[AudioSample::new(&[0; 320], 160); 4])
        .unwrap();
    let file = mux.finish_with_track_ids(&[18, 7, 3, 77], true).unwrap();
    let bytes = roundtrip(&file, 40, 2);
    let brands = heif_core::FileType::parse(&bytes).unwrap();
    assert!(brands.compatible_brands().any(|b| &b == b"unif"));
    assert!(brands.compatible_brands().any(|b| &b == b"iso6"));
    assert_eq!(PrimaryItem::parse(&bytes).unwrap().data.as_ref(), b"cover");
    assert_eq!(bytes.windows(5).filter(|w| *w == b"cover").count(), 1);
    let visual = AvifTrack::parse(&bytes).unwrap();
    assert_eq!(visual.plays, SequencePlays::Finite(2));
    assert_eq!(visual.alpha_track().unwrap().id, 7);
    let movie = SequenceMovie::parse(&bytes).unwrap();
    assert_eq!(movie.audio_descriptions(77).unwrap(), [audio]);
}

#[test]
fn description_changes_within_one_fragment_keep_the_original_indices() {
    let mut w = writer();
    for p in [1, 2, 3] {
        w.push_sample(&[p], 15, true).unwrap();
    }
    let file = w
        .finish_with_descriptions(
            SequenceDescriptions {
                configs: &[AV1, SequenceConfig::Avif(&[0x81, 0, 0x4c, 0])],
                indices: &[2, 1, 2],
            },
            None,
            None,
        )
        .unwrap();
    let bytes = roundtrip(&file, u64::MAX, 1);
    assert_eq!(AvifTrack::parse(&bytes).unwrap().description_count(), 2);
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

#[test]
fn reordered_hevc_keeps_both_versions_of_composition_time_across_fragments() {
    let config = hevc_config();
    for version in [CttsVersion::V0, CttsVersion::V1] {
        let mut w = writer();
        w.set_ctts_version(version);
        for i in [0, 3, 1, 2, 4] {
            w.push_sample_at(&[i as u8], [40, 17, 83, 31, 70][i], i == 0, i)
                .unwrap();
        }
        let file = w.finish(SequenceConfig::Heic(&config), None).unwrap();
        let bytes = roundtrip(&file, 40, 4);
        let original = HeicTrack::parse(&file).unwrap();
        let got = HeicTrack::parse(&bytes).unwrap();
        for i in 0..5 {
            assert_eq!(original.composition_time(i), got.composition_time(i));
            assert_eq!(original.frame_timing(i), got.frame_timing(i));
        }
    }
}

fn metadata(count: usize, duration: u32) -> SequenceMuxer {
    let mut mux = SequenceMuxer::metadata_only(1).unwrap();
    mux.add_uri_track(
        "urn:raw",
        1,
        &vec![
            MetadataSample {
                bytes: b"X",
                duration
            };
            count
        ],
    )
    .unwrap();
    mux
}

#[test]
fn long_clocks_skip_empty_windows_and_keep_wide_tfdt() {
    let file = metadata(3, u32::MAX).finish().unwrap();
    let bytes = roundtrip(&file, 1, 3);
    assert_eq!(metadata(3, u32::MAX).finish_fragmented(1).unwrap(), bytes);
}

#[test]
fn one_large_window_splits_at_the_record_budget() {
    let file = metadata(65537, 1).finish().unwrap();
    roundtrip(&file, 70000, 2);
}

#[test]
fn invalid_targets_and_stream_errors_are_distinct() {
    let file = metadata(3, 1).finish().unwrap();
    let movie = SequenceMovie::parse(&file).unwrap();
    assert!(matches!(movie.to_fragmented(0), Err(ItemError::Invalid(_))));
    let mut out = Vec::new();
    let error = movie.write_fragmented(0, &mut out).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::InvalidData);
    assert!(out.is_empty());
    assert_eq!(
        movie
            .write_fragmented(1, &mut [0; 16][..])
            .unwrap_err()
            .kind(),
        io::ErrorKind::WriteZero
    );
    let bytes = movie.to_fragmented(1).unwrap();
    let fragmented = SequenceMovie::parse(&bytes).unwrap();
    assert_eq!(fragmented.to_fragmented(1).unwrap(), bytes);
    let merged = roundtrip(&bytes, 3, 1);
    assert_eq!(merged, movie.to_fragmented(3).unwrap());
}

#[test]
fn hevc_hidden_samples_advance_tfdt_without_extending_the_presentation() {
    let mut w = writer();
    for i in [0, 1, 4, 3, 2] {
        let packet = [i as u8 + 1];
        if i == 1 || i == 3 {
            w.push_non_output_sample(&packet, 7, false).unwrap();
        } else {
            w.push_sample_at(&packet, 10, i == 0, i).unwrap();
        }
    }
    let file = w
        .finish(SequenceConfig::Heic(&hevc_config()), None)
        .unwrap();
    let bytes = roundtrip(&file, 10, 4);
    let got = HeicTrack::parse(&bytes).unwrap();
    for i in [1, 3] {
        assert_eq!(got.composition_time(i), None);
    }
    assert_eq!(got.presentation_duration(), 30);
    assert_eq!(got.plays, SequencePlays::Finite(2));
}

fn moofs(bytes: &[u8]) -> impl Iterator<Item = &[u8]> {
    Boxes::new(bytes)
        .map(Result::unwrap)
        .filter(|b| &b.kind == b"moof")
        .map(|b| b.payload)
}

fn child<'a>(bytes: &'a [u8], kind: &[u8; 4]) -> &'a [u8] {
    Boxes::new(bytes)
        .map(Result::unwrap)
        .find(|b| &b.kind == kind)
        .unwrap()
        .payload
}

#[test]
fn skewed_track_lengths_keep_priming_edits_and_omit_finished_tracks() {
    let mut w = writer();
    for i in 0..3 {
        w.push_sample(&[i], 17, i == 0).unwrap();
    }
    let mut mux = SequenceMuxer::new(1000).unwrap();
    w.finish_into(
        &mut mux,
        VisualHandler::Video,
        SequenceDescriptions::single(&AV1),
        None,
        None,
    )
    .unwrap();
    let edits = [
        SequenceEdit {
            duration: 4,
            media_time: None,
            rate: 1 << 16,
        },
        SequenceEdit {
            duration: 40,
            media_time: Some(240),
            rate: 1 << 16,
        },
    ];
    mux.add_audio_track_with_edits(
        48000,
        &[AudioDescription::pcm_s16le(48000, 1)],
        &[AudioSample::new(&[1; 960], 480); 5],
        &edits,
    )
    .unwrap();
    mux.add_audio_track(
        44100,
        &[AudioDescription::pcm_s16le(44100, 1)],
        &[AudioSample::new(&[2; 882], 441); 14],
    )
    .unwrap();
    let file = mux.finish().unwrap();
    let bytes = roundtrip(&file, 19, 7);
    let before = SequenceMovie::parse(&file).unwrap();
    let after = SequenceMovie::parse(&bytes).unwrap();
    assert_eq!(after.duration, 140);
    assert_eq!(after.audio_edits(2).unwrap(), edits);
    for id in [2, 3] {
        assert_eq!(
            before.audio_windows(id).unwrap(),
            after.audio_windows(id).unwrap()
        );
    }
    // Presentation repeats and the priming edit don't duplicate or drop
    // physical samples. The long audio track continues alone at the end.
    let ids = moofs(&bytes)
        .map(|moof| {
            Boxes::new(moof)
                .map(Result::unwrap)
                .filter(|b| &b.kind == b"traf")
                .map(|traf| {
                    u32::from_be_bytes(child(traf.payload, b"tfhd")[4..8].try_into().unwrap())
                })
                .collect::<Vec<_>>()
        })
        .collect::<Vec<_>>();
    assert_eq!(
        ids,
        [
            vec![1, 2, 3],
            vec![1, 2, 3],
            vec![2, 3],
            vec![3],
            vec![3],
            vec![3],
            vec![3]
        ]
    );
}

// The muxer's media precedes moov. Add sample groups to an otherwise
// ordinary single-track file without displacing packet data.
fn insert_table_data(file: &mut Vec<u8>, data: &[u8]) {
    let mut start = 0;
    let mut end = file.len();
    for kind in [b"moov", b"trak", b"mdia", b"minf", b"stbl"] {
        let entry = Boxes::new(&file[start..end])
            .map(Result::unwrap)
            .find(|b| &b.kind == kind)
            .unwrap();
        start += entry.payload_offset;
        end = start + entry.payload.len();
        let len = (8 + entry.payload.len() + data.len()) as u32;
        file[start - 8..start - 4].copy_from_slice(&len.to_be_bytes());
    }
    file.splice(end..end, data.iter().copied());
}

#[test]
fn split_audio_recovery_runs_exactly_at_fragment_boundaries() {
    let mut mux = SequenceMuxer::metadata_only(1000).unwrap();
    mux.add_audio_track(
        48000,
        &[AudioDescription::pcm_s16le(48000, 1)],
        &[AudioSample::new(&[1; 960], 480); 5],
    )
    .unwrap();
    let mut file = mux.finish().unwrap();
    let mut group = b"\0\0\0\x1asgpd\x01\0\0\0roll".to_vec();
    group.extend([2u32, 1].into_iter().flat_map(u32::to_be_bytes));
    group.extend((-1i16).to_be_bytes());
    group.extend(b"\0\0\0\x24sbgp\0\0\0\0roll");
    group.extend([2u32, 3, 1, 2, 0].into_iter().flat_map(u32::to_be_bytes));
    let mut invalid = file.clone();
    insert_table_data(&mut file, &group);
    let bytes = roundtrip(&file, 20, 3);
    assert_eq!(bytes.windows(4).filter(|b| *b == b"sgpd").count(), 1);
    let maps = moofs(&bytes)
        .map(|moof| {
            let sbgp = child(child(moof, b"traf"), b"sbgp");
            assert_eq!(&sbgp[..8], b"\0\0\0\0roll");
            sbgp[8..]
                .chunks_exact(4)
                .map(|n| u32::from_be_bytes(n.try_into().unwrap()))
                .collect::<Vec<_>>()
        })
        .collect::<Vec<_>>();
    assert_eq!(maps, [vec![1, 2, 1], vec![2, 1, 1, 1, 0], vec![1, 1, 0]]);
    *group.last_mut().unwrap() = 2; // only description 1 exists
    insert_table_data(&mut invalid, &group);
    let movie = SequenceMovie::parse(&invalid).unwrap();
    let mut out = Vec::new();
    assert!(movie.write_fragmented(20, &mut out).is_err());
    assert!(out.is_empty());
}

#[test]
fn explicit_identity_composition_is_distinct_from_no_timing_map() {
    let mut w = writer();
    for packet in [b"a", b"b"] {
        w.push_sample(packet, 10, true).unwrap();
    }
    let mut file = w.finish(AV1, None).unwrap();
    assert!(!AvifTrack::parse(&file).unwrap().has_composition_offsets());
    insert_table_data(
        &mut file,
        b"\0\0\0\x18ctts\0\0\0\0\0\0\0\x01\0\0\0\x02\0\0\0\0",
    );
    assert!(AvifTrack::parse(&file).unwrap().has_composition_offsets());
    let bytes = roundtrip(&file, 10, 2);
    assert!(AvifTrack::parse(&bytes).unwrap().has_composition_offsets());
}

#[test]
fn multi_extent_cover_gathers_only_referenced_bytes_across_media_boxes() {
    let cover = SingleImage::Avif {
        config: [0x81, 0, 12, 0],
        packet: b"covXX",
    }
    .mux(16, 16)
    .unwrap();
    let mut w = writer();
    w.set_cover(&cover).unwrap();
    w.push_sample(b"movie", 20, true).unwrap();
    let mut file = w.finish(AV1, None).unwrap();
    let pos = |data: &[u8], kind: &[u8; 4]| data.windows(4).position(|b| b == kind).unwrap();
    let get =
        |data: &[u8], i: usize| u32::from_be_bytes(data[i..i + 4].try_into().unwrap()) as usize;
    let put = |data: &mut [u8], i: usize, n: usize| {
        data[i..i + 4].copy_from_slice(&(n as u32).to_be_bytes())
    };
    let iloc = pos(&file, b"iloc");
    let base = file[iloc + 9] == 0x40;
    let count = iloc + 16 + 4 * usize::from(base);
    let offset = if base { count - 4 } else { count + 2 };
    let first = get(&file, offset) + 8;
    let mut second = file.len() + 8 + 8;
    if base {
        second -= first;
    }
    let stco = pos(&file, b"stco") + 12;
    for i in [iloc - 4, pos(&file, b"meta") - 4, offset, stco] {
        let n = get(&file, i);
        put(&mut file, i, n + 8);
    }
    file[count + 1] = 2;
    put(&mut file, count + 6, 3);
    file.splice(
        count + 10..count + 10,
        [second as u32, 2].into_iter().flat_map(u32::to_be_bytes),
    );
    file.extend(b"\0\0\0\x0amdater");
    let bytes = roundtrip(&file, 1, 1);
    assert_eq!(PrimaryItem::parse(&bytes).unwrap().data.as_ref(), b"cover");
    assert!(!bytes.windows(2).any(|v| v == b"XX"));
    assert_eq!(
        SequenceMovie::parse(&bytes).unwrap().samples(1).unwrap()[0].bytes,
        b"movie"
    );
    put(&mut file, count + 14, 3);
    assert!(
        SequenceMovie::parse(&file)
            .unwrap()
            .to_fragmented(1)
            .is_err()
    );
}
