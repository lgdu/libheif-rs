// SPDX-License-Identifier: LGPL-3.0-or-later
use super::{AV1, MONO, hevc_record, writer};
use heif_core::{
    AvifTrack, HeicTrack, ItemError, PlayerExportOptions, SequenceConfig, SequenceDescriptions,
    SequenceEdit, SequenceEditList, SequencePlays, VisualHandler,
};

const EDITED: PlayerExportOptions = PlayerExportOptions {
    handler: VisualHandler::Video,
    max_plays: None,
    allow_edits: true,
    max_media_bytes: 1 << 20,
};

fn edit(start: Option<u64>, duration: u64) -> SequenceEdit {
    SequenceEdit {
        media_time: start,
        duration,
        rate: 65536,
    }
}

// Minimal headers exercise access-unit classification. Pixel tests use
// complete, unmodified packets from the public HEIC and AVIF samples.
fn av1(key: bool, i: u8) -> Vec<u8> {
    if key {
        vec![10, 1, 0, 50, 2, 16, i]
    } else {
        vec![50, 2, 48, i]
    }
}

fn movie(plays: SequencePlays, edits: &[SequenceEdit], tail: Option<u64>) -> Vec<u8> {
    let mut w = writer(plays);
    w.set_premultiplied(true);
    if !edits.is_empty() {
        w.set_edits(SequenceEditList::new(1000, edits, tail).unwrap());
    }
    for i in 0..10 {
        // 3 is color-only. 8 falsely declares a sync in both tracks.
        w.push_sample(
            &av1(i == 0 || i == 3 || i == 6, i),
            10,
            matches!(i, 0 | 3 | 6 | 8),
        )
        .unwrap();
        w.push_alpha(&av1(i == 0 || i == 6, 100 + i), matches!(i, 0 | 6 | 8))
            .unwrap();
    }
    w.finish(AV1, Some(MONO)).unwrap()
}

#[test]
fn finite_expansion_clips_tail_and_preserves_association() {
    let data = movie(SequencePlays::Finite(3), &[edit(Some(60), 30)], Some(14));
    let t = AvifTrack::parse(&data).unwrap();
    let out = t.export_for_player(Default::default()).unwrap();
    assert_eq!(
        (out.plays, out.frames, out.preroll, out.edits),
        (3, 8, 0, 0)
    );
    let x = AvifTrack::parse(&out.bytes).unwrap();
    assert_eq!(x.handler, *b"pict");
    assert_eq!(x.plays, SequencePlays::Finite(1));
    assert_eq!(x.duration, 74);
    assert!(x.is_premultiplied());
    assert_eq!(x.samples()[7].duration, 4);
    for (i, s) in x.samples().iter().enumerate() {
        assert_eq!(s.bytes, t.samples()[6 + i % 3].bytes);
        assert_eq!(
            x.alpha_track().unwrap().samples()[i].bytes,
            t.alpha_track().unwrap().samples()[6 + i % 3].bytes
        );
        assert_eq!(s.is_sync, i % 3 == 0);
    }
    let capped = t
        .export_for_player(PlayerExportOptions {
            max_plays: Some(2),
            ..EDITED
        })
        .unwrap();
    assert_eq!((capped.plays, capped.frames), (2, 6));
    let short = AvifTrack::parse(&capped.bytes).unwrap();
    assert_eq!(short.duration, 60);
    assert_eq!(short.handler, *b"vide");
}

#[test]
fn joint_restart_skips_false_and_unshared_sync_points() {
    for (start, preroll) in [(40, 4), (80, 2)] {
        let data = movie(SequencePlays::Finite(2), &[edit(Some(start), 20)], None);
        let t = AvifTrack::parse(&data).unwrap();
        assert!(t.export_for_player(Default::default()).is_err());
        let out = t.export_for_player(EDITED).unwrap();
        assert_eq!((out.frames, out.preroll, out.edits), (4, 2 * preroll, 2));
        let x = AvifTrack::parse(&out.bytes).unwrap();
        assert_eq!(x.samples().len(), 4 + 2 * preroll);
        for i in 0..4 {
            let f = x.frame_timing(i).unwrap();
            assert_eq!(f.pts, 10 * i as u64);
            assert_eq!(f.sample_index, i + preroll * (1 + i / 2));
            assert_eq!(
                x.samples()[f.sample_index].bytes,
                t.samples()[start as usize / 10 + i % 2].bytes
            );
            assert_eq!(x.alpha_track().unwrap().frame_timing(i), Some(f));
            assert!(!x.samples()[f.sample_index].is_sync);
        }
    }
}

#[test]
fn gaps_have_no_pixels_and_do_not_trigger_a_freeze() {
    let data = movie(
        SequencePlays::Finite(2),
        &[
            edit(None, 5),
            edit(Some(0), 20),
            edit(None, 10),
            edit(Some(20), 20),
            edit(None, 4),
        ],
        None,
    );
    let t = AvifTrack::parse(&data).unwrap();
    assert!(t.export_for_player(Default::default()).is_err());
    let out = t.export_for_player(EDITED).unwrap();
    assert_eq!((out.frames, out.preroll, out.edits), (8, 0, 9));
    let x = AvifTrack::parse(&out.bytes).unwrap();
    assert_eq!(x.presentation_duration(), 118);
    for i in 0..118 {
        assert_eq!(x.frame_at_pts(i).is_some(), matches!(i%59,5..25|35..55));
    }
}

#[test]
fn bound_repeats_and_charge_alpha_and_preroll_to_the_limit() {
    let data = movie(SequencePlays::Infinite, &[edit(Some(20), 10)], None);
    let t = AvifTrack::parse(&data).unwrap();
    assert!(t.export_for_player(EDITED).is_err());
    let request = |n, b| {
        t.export_for_player(PlayerExportOptions {
            max_plays: Some(n),
            max_media_bytes: b,
            ..EDITED
        })
    };
    assert!(request(0, 1024).is_err());
    assert!(matches!(request(u32::MAX, 1024), Err(ItemError::Limit)));
    let out = request(2, 1024).unwrap();
    assert_eq!((out.frames, out.preroll, out.media_bytes), (2, 4, 60));
    assert!(matches!(request(2, 59), Err(ItemError::Limit)));
    assert!(request(2, 60).is_ok());
}

#[test]
fn hevc_idr_is_independent_but_cra_and_truncated_nals_are_not() {
    let record = hevc_record(false);
    for (nal, valid) in [
        (vec![40, 1, 128], true),
        (vec![38, 1, 128], true),
        (vec![42, 1, 128], false),
        (vec![40, 1, 0], false),
        (vec![40, 1], false),
    ] {
        let mut w = writer(SequencePlays::Finite(2));
        let mut bytes = vec![0, 0, 0, 3];
        bytes.extend(nal);
        w.push_sample(&bytes, 2, true).unwrap();
        let file = w.finish(SequenceConfig::Heic(&record), None).unwrap();
        let t = HeicTrack::parse(&file).unwrap();
        assert_eq!(t.export_for_player(EDITED).is_ok(), valid);
    }
}

#[test]
fn fixed_size_description_switches_survive_every_pass() {
    let mut w = writer(SequencePlays::Finite(2));
    for i in 0..4 {
        w.push_sample(&av1(i % 2 == 0, i), i as u32 + 1, i % 2 == 0)
            .unwrap();
    }
    let configs = [AV1, SequenceConfig::Avif(&[0x81, 1, 12, 0])];
    let file = w
        .finish_with_descriptions(
            SequenceDescriptions {
                configs: &configs,
                indices: &[1, 1, 2, 2],
            },
            None,
            None,
        )
        .unwrap();
    let out = AvifTrack::parse(&file)
        .unwrap()
        .export_for_player(Default::default())
        .unwrap();
    let t = AvifTrack::parse(&out.bytes).unwrap();
    assert_eq!(t.description_count(), 2);
    assert_eq!(
        t.samples()
            .iter()
            .map(|s| s.description_index)
            .collect::<Vec<_>>(),
        [1, 1, 2, 2, 1, 1, 2, 2]
    );
    assert_eq!(t.duration, 20);
}

#[test]
fn reject_unsafe_restarts_and_unrepresentable_inputs() {
    for bad in [
        vec![50, 1, 16],
        vec![10, 1, 0, 50, 1, 128],
        vec![34, 1, 0],
        vec![10, 7, 0],
    ] {
        let mut w = writer(SequencePlays::Finite(1));
        w.push_sample(&bad, 1, true).unwrap();
        let data = w.finish(AV1, None).unwrap();
        assert!(
            AvifTrack::parse(&data)
                .unwrap()
                .export_for_player(EDITED)
                .is_err()
        );
    }
    let reverse = SequenceEdit::reverse(10, 20, 65536).unwrap();
    let data = movie(SequencePlays::Finite(1), &[reverse], None);
    assert!(
        AvifTrack::parse(&data)
            .unwrap()
            .export_for_player(EDITED)
            .is_err()
    );
    let mut w = writer(SequencePlays::Finite(1));
    w.push_sample(&av1(true, 0), 10, true).unwrap();
    w.push_depth(&av1(false, 1), true).unwrap();
    let data = w.finish_with_depth(AV1, None, Some(MONO)).unwrap();
    assert!(
        AvifTrack::parse(&data)
            .unwrap()
            .export_for_player(EDITED)
            .is_err()
    );
}

#[test]
fn absence_of_track_color_does_not_override_codec_range() {
    let mut w =
        heif_core::SequenceWriter::with_optional_color(48, 36, 30, SequencePlays::Finite(2), None)
            .unwrap();
    w.push_sample(&av1(true, 0), 3, true).unwrap();
    let input = w.finish(AV1, None).unwrap();
    let source = AvifTrack::parse(&input).unwrap();
    assert_eq!(source.color, None);
    let result = source.export_for_player(Default::default()).unwrap();
    let exported = AvifTrack::parse(&result.bytes).unwrap();
    assert_eq!(exported.color, None);
    assert_eq!(exported.samples().len(), 2);
}

#[test]
fn independently_reordered_depth_alpha_and_color_keep_display_times() {
    use heif_core::{
        DepthCalibration, DepthRepresentation, DepthType, SequenceMovie, SequenceMuxer,
    };
    for version in [super::CttsVersion::V0, super::CttsVersion::V1] {
        let mut w = writer(SequencePlays::Finite(2));
        w.set_ctts_version(version);
        w.set_premultiplied(true);
        for (i, (&color, &depth)) in [0, 3, 1, 2].iter().zip(&[0, 2, 1, 3]).enumerate() {
            w.push_sample_at(&av1(i == 0, color as u8), 10 + color as u32, i == 0, color)
                .unwrap();
            w.push_alpha(&av1(i == 0, 10 + i as u8), i == 0).unwrap();
            w.push_depth_at(&av1(i == 0, 20 + depth as u8), i == 0, depth)
                .unwrap();
        }
        let mut mux = SequenceMuxer::new(1000).unwrap();
        let mono = Some(SequenceDescriptions::single(&MONO));
        w.finish_into(
            &mut mux,
            VisualHandler::Picture,
            SequenceDescriptions::single(&AV1),
            mono,
            mono,
        )
        .unwrap();
        let calibration = DepthCalibration {
            representation: DepthRepresentation {
                z_near: Some(1.),
                z_far: Some(8.),
                ..DepthRepresentation::new(DepthType::UniformZ)
            },
            intrinsics: None,
        };
        mux.add_depth_calibration(3, &calibration).unwrap();
        let data = mux.finish().unwrap();
        let t = AvifTrack::parse(&data).unwrap();
        let result = t.export_for_player(Default::default()).unwrap();
        assert_eq!((result.frames, result.edits, result.preroll), (8, 0, 0));
        let x = AvifTrack::parse(&result.bytes).unwrap();
        assert!(x.is_premultiplied());
        let movie = SequenceMovie::parse(&result.bytes).unwrap();
        assert_eq!(movie.depth_calibration(3).unwrap(), Some(calibration));
        let size = movie
            .tracks()
            .iter()
            .flat_map(|tr| movie.samples(tr.id).unwrap())
            .map(|s| s.bytes.len())
            .sum::<usize>();
        assert_eq!(size, result.media_bytes);
        assert!(matches!(
            t.export_for_player(PlayerExportOptions {
                max_media_bytes: size - 1,
                ..EDITED
            }),
            Err(ItemError::Limit)
        ));
        for (original, output) in [
            (&t, &x),
            (t.alpha_track().unwrap(), x.alpha_track().unwrap()),
            (t.depth_track().unwrap(), x.depth_track().unwrap()),
        ] {
            for i in 0..8 {
                let f = output.frame_timing(i).unwrap();
                assert_eq!(f.duration, 10 + i as u32 % 4);
                assert_eq!(
                    *output.samples()[f.sample_index].bytes.last().unwrap() % 10,
                    (i % 4) as u8
                );
                assert_eq!(output.samples()[i].bytes, original.samples()[i % 4].bytes);
            }
        }
    }
}

#[test]
fn a_cut_must_keep_future_references_in_all_tracks() {
    let mut w = writer(SequencePlays::Finite(2));
    w.set_edits(SequenceEditList::new(1000, &[edit(Some(10), 10)], None).unwrap());
    // The color permutation closes at 3 but the depth permutation needs 4.
    for (i, (&c, &d)) in [0, 2, 1, 3].iter().zip(&[0, 1, 3, 2]).enumerate() {
        w.push_sample_at(&av1(i == 0, c as u8), 10, i == 0, c)
            .unwrap();
        w.push_depth_at(&av1(i == 0, d as u8), i == 0, d).unwrap();
    }
    let data = w.finish_with_depth(AV1, None, Some(MONO)).unwrap();
    let t = AvifTrack::parse(&data).unwrap();
    assert!(t.export_for_player(Default::default()).is_err());
    let out = t.export_for_player(EDITED).unwrap();
    assert_eq!((out.frames, out.preroll, out.edits), (2, 6, 2));
    let x = AvifTrack::parse(&out.bytes).unwrap();
    for q in [&x, x.depth_track().unwrap()] {
        assert_eq!(q.samples().len(), 8);
        for i in 0..2 {
            let f = q.frame_timing(i).unwrap();
            assert_eq!(f.pts, i as u64 * 10);
            assert_eq!(q.samples()[f.sample_index].bytes.last(), Some(&1));
        }
    }
}

// Use a fixed-size placeholder to construct two opaque audio packets. This
// tests indexing without bundling a media file or requiring a codec in CI.
fn with_audio() -> Vec<u8> {
    use heif_core::{MetadataSample, SequenceMuxer};
    let mut m = SequenceMuxer::new(1000).unwrap();
    let mut w = writer(SequencePlays::Finite(2));
    w.push_sample(&av1(true, 1), 10, true).unwrap();
    w.push_depth(&av1(true, 2), true).unwrap();
    w.finish_into(
        &mut m,
        VisualHandler::Picture,
        SequenceDescriptions::single(&AV1),
        None,
        Some(SequenceDescriptions::single(&MONO)),
    )
    .unwrap();
    m.add_uri_track(
        "urn:example:audio:placeholder",
        48000,
        &[
            MetadataSample {
                bytes: b"xyz",
                duration: 480,
            },
            MetadataSample {
                bytes: b"test",
                duration: 480,
            },
        ],
    )
    .unwrap();
    let mut file = m.finish().unwrap();
    let pos = |tag: &[u8]| file.windows(4).rposition(|v| v == tag).unwrap();
    let (handler, entry) = (pos(b"hdlr") + 12, pos(b"urim"));
    let n = u32::from_be_bytes(file[entry - 4..entry].try_into().unwrap()) as usize;
    file[handler..handler + 4].copy_from_slice(b"soun");
    file[entry..entry + 4].copy_from_slice(b"mp4a");
    let fields = &mut file[entry + 4..entry + n - 4];
    fields.fill(0);
    fields[7] = 1;
    fields[17] = 1;
    fields[19] = 16;
    fields[24..26].copy_from_slice(&48000u16.to_be_bytes());
    let len = fields.len() as u32 - 28;
    fields[28..32].copy_from_slice(&len.to_be_bytes());
    fields[32..36].copy_from_slice(b"esds");
    file
}

#[test]
fn independent_audio_stays_on_its_own_clock_and_is_not_looped() {
    use heif_core::SequenceMovie;
    let file = with_audio();
    let t = AvifTrack::parse(&file).unwrap();
    let out = t.export_for_player(Default::default()).unwrap();
    assert_eq!(out.plays, 2);
    assert_eq!(out.media_bytes, 2 * 2 * av1(true, 1).len() + 7);
    let m = SequenceMovie::parse(&out.bytes).unwrap();
    let sound = m.track(3).unwrap();
    assert_eq!(
        (sound.handler, sound.timescale, sound.duration),
        (*b"soun", 48000, 960)
    );
    let audio = m.samples(3).unwrap();
    assert_eq!(audio.len(), 2);
    assert_eq!(audio[0].bytes, b"xyz");
    assert_eq!((audio[1].dts, audio[1].bytes), (480, &b"test"[..]));
    assert!(matches!(
        t.export_for_player(PlayerExportOptions {
            max_media_bytes: out.media_bytes - 1,
            ..EDITED
        }),
        Err(ItemError::Limit)
    ));
}

#[test]
fn unsupported_audio_is_not_silently_removed() {
    for (from, to) in [(b"mp4a", b"enca"), (b"esds", b"sinf")] {
        let mut file = with_audio();
        let i = file.windows(4).position(|s| s == from).unwrap();
        file[i..i + 4].copy_from_slice(to);
        let t = AvifTrack::parse(&file).unwrap();
        assert!(t.export_for_player(EDITED).is_err());
    }
}

#[test]
fn independently_decodable_av1_uses_display_order_even_on_a_partial_cut() {
    let mut w = writer(SequencePlays::Finite(2));
    w.set_edits(SequenceEditList::new(1000, &[edit(Some(10), 20)], None).unwrap());
    for (i, rank) in [0, 3, 1, 2].into_iter().enumerate() {
        let mut bytes = av1(true, rank as u8);
        // Uneven sizes catch accounting by physical instead of output index.
        bytes.extend_from_slice(&[0x7a, rank as u8]);
        bytes.resize(bytes.len() + rank, 0);
        w.push_sample_at(&bytes, 10, true, rank).unwrap();
        w.push_alpha(&av1(true, i as u8), true).unwrap();
    }
    let bytes = w.finish(AV1, Some(MONO)).unwrap();
    let src = AvifTrack::parse(&bytes).unwrap();
    let out = src.export_for_player(Default::default()).unwrap();
    assert_eq!((out.frames, out.preroll, out.edits), (4, 0, 0));
    let t = AvifTrack::parse(&out.bytes).unwrap();
    assert!(!t.has_composition_offsets());
    let a = t.alpha_track().unwrap();
    let mut total = 0;
    for (i, &index) in [2, 3, 2, 3].iter().enumerate() {
        assert_eq!(t.samples()[i].bytes, src.samples()[index].bytes);
        assert_eq!(a.samples()[i].bytes, av1(true, 1 + i as u8 % 2));
        total += t.samples()[i].bytes.len() + a.samples()[i].bytes.len();
    }
    assert_eq!(out.media_bytes, total);
}

#[test]
fn a_single_prefix_edit_still_hides_the_final_reference() {
    let mut w = writer(SequencePlays::Finite(1));
    w.set_edits(SequenceEditList::new(1000, &[edit(Some(0), 20)], None).unwrap());
    for (i, rank) in [0, 2, 1].into_iter().enumerate() {
        w.push_sample_at(&av1(i == 0, rank as u8), 10, i == 0, rank)
            .unwrap();
    }
    let data = w.finish(AV1, None).unwrap();
    let src = AvifTrack::parse(&data).unwrap();
    assert!(src.export_for_player(Default::default()).is_err());
    let out = src.export_for_player(EDITED).unwrap();
    assert_eq!((out.frames, out.preroll, out.edits), (2, 1, 1));
    let t = AvifTrack::parse(&out.bytes).unwrap();
    assert_eq!(
        (t.samples().len(), t.frame_count(), t.pass_duration(0)),
        (3, 2, 20)
    );
    assert_eq!(t.frame_timing(1).unwrap().sample_index, 2);
}

fn visual_mux(scale: u32) -> heif_core::SequenceMuxer {
    let mut mux = heif_core::SequenceMuxer::new(scale).unwrap();
    let mut w = writer(SequencePlays::Finite(1));
    w.push_sample(&av1(true, 0), 10, true).unwrap();
    w.finish_into(
        &mut mux,
        VisualHandler::Video,
        SequenceDescriptions::single(&AV1),
        None,
        None,
    )
    .unwrap();
    mux
}

#[test]
fn audio_clip_offsets_include_encoder_priming_only_once() {
    use heif_core::SequenceMovie;
    let bytes = with_audio();
    let movie = SequenceMovie::parse(&bytes).unwrap();
    assert_eq!(movie.audio_edits(3).unwrap(), []);
    assert!(movie.audio_edits(1).is_err());
    let mut mux = visual_mux(48000);
    mux.copy_audio_track_with_edits(&movie, 3, &[edit(Some(111), 800)])
        .unwrap();
    let data = mux.finish().unwrap();
    let source = SequenceMovie::parse(&data).unwrap();
    let mut m = visual_mux(48000);
    m.copy_audio_clip(&source, 2, 400, 200).unwrap();
    let clip = m.finish().unwrap();
    let t = AvifTrack::parse(&clip).unwrap();
    assert!(t.export_for_player(Default::default()).is_err());
    let out = t.export_for_player(EDITED).unwrap();
    for b in [&clip, &out.bytes] {
        let read = SequenceMovie::parse(b).unwrap();
        assert_eq!(read.timescale, 48000);
        assert_eq!(read.audio_edits(2).unwrap(), [edit(Some(511), 200)]);
        assert_eq!(
            read.audio_windows(2).unwrap(),
            [heif_core::AudioWindow {
                sample_index: 1,
                description_index: 1,
                pts: 0,
                offset: 31,
                duration: 200
            }]
        );
        let sound = read.track(2).unwrap();
        assert_eq!((sound.track_duration, sound.duration), (200, 960));
        let samples = read.samples(2).unwrap();
        assert_eq!(
            (samples[0].bytes, samples[1].bytes),
            (&b"xyz"[..], &b"test"[..])
        );
    }
    assert!(visual_mux(1000).copy_audio_track(&source, 2).is_err());
}

#[test]
fn clips_cross_gaps_and_keep_clock_units_distinct() {
    use heif_core::SequenceMovie;
    let data = with_audio();
    let movie = SequenceMovie::parse(&data).unwrap();
    let mut m = visual_mux(1000);
    m.copy_audio_track_with_edits(
        &movie,
        3,
        &[edit(Some(100), 6), edit(None, 5), edit(Some(500), 7)],
    )
    .unwrap();
    let program = m.finish().unwrap();
    let source = SequenceMovie::parse(&program).unwrap();
    let mut mux = visual_mux(2000);
    assert!(mux.copy_audio_clip(&source, 2, 12, 10).is_err());
    assert!(mux.copy_audio_clip(&source, 2, 35, 2).is_err());
    assert_eq!(mux.copy_audio_clip(&source, 2, 5, 21).unwrap(), 2);
    let out = mux.finish().unwrap();
    let read = SequenceMovie::parse(&out).unwrap();
    assert_eq!(
        read.audio_edits(2).unwrap(),
        [edit(Some(220), 7), edit(None, 10), edit(Some(500), 4)]
    );
    assert_eq!(read.track(2).unwrap().track_duration, 21);
    let windows = read.audio_windows(2).unwrap();
    assert_eq!(
        windows
            .iter()
            .map(|w| (w.sample_index, w.offset, w.duration, w.pts))
            .collect::<Vec<_>>(),
        [(0, 220, 168, 0), (1, 20, 96, 408)]
    );
}

#[test]
fn audio_edit_validation_is_atomic() {
    use heif_core::SequenceMovie;
    let bytes = with_audio();
    let movie = SequenceMovie::parse(&bytes).unwrap();
    let mut mux = visual_mux(48000);
    for e in [
        edit(Some(959), 2),
        edit(Some(0), 0),
        edit(None, 20),
        SequenceEdit {
            rate: 0,
            ..edit(Some(0), 1)
        },
        SequenceEdit {
            rate: 32768,
            ..edit(Some(0), 1)
        },
    ] {
        assert!(mux.copy_audio_track_with_edits(&movie, 3, &[e]).is_err());
    }
    assert!(mux.copy_audio_clip(&movie, 3, u64::MAX, 2).is_err());
    assert!(mux.copy_audio_clip(&movie, 3, 0, 0).is_err());
    assert_eq!(mux.copy_audio_clip(&movie, 3, 1, 959).unwrap(), 2);
    let mut out = mux.finish().unwrap();
    let at = out.windows(4).rposition(|s| s == b"elst").unwrap();
    out[at + 7] = 1;
    let file = SequenceMovie::parse(&out).unwrap();
    assert!(file.audio_edits(2).is_err());
    assert!(
        AvifTrack::parse(&out)
            .unwrap()
            .export_for_player(EDITED)
            .is_err()
    );
}

#[test]
fn audio_description_switch_survives_rechunking() {
    use heif_core::SequenceMovie;
    let mut file = with_audio();
    // The movie follows mdat. Grow the last track's stsd and stsc without
    // moving any packet. Change the second description's channel count.
    let pos = |tag: &[u8]| file.windows(4).rposition(|s| s == tag).unwrap();
    let (entry, stsd, stsc) = (pos(b"mp4a") - 4, pos(b"stsd") - 4, pos(b"stsc") - 4);
    let size = |i| u32::from_be_bytes(file[i..i + 4].try_into().unwrap()) as usize;
    let mut second = file[entry..entry + size(entry)].to_vec();
    second[25] = 2;
    let adds = [b"moov", b"trak", b"mdia", b"minf", b"stbl"].map(|tag| pos(tag) - 4);
    let add = |file: &mut [u8], i: usize, n: usize| {
        let len = u32::from_be_bytes(file[i..i + 4].try_into().unwrap());
        file[i..i + 4].copy_from_slice(&(len + n as u32).to_be_bytes());
    };
    for i in adds {
        add(&mut file, i, second.len() + 12);
    }
    add(&mut file, stsd, second.len());
    add(&mut file, stsc, 12);
    file[stsd + 15] = 2;
    file[stsc + 15] = 2;
    file.splice(stsc + 28..stsc + 28, [0, 0, 0, 2, 0, 0, 0, 1, 0, 0, 0, 2]);
    file.splice(entry + second.len()..entry + second.len(), second);
    let out = AvifTrack::parse(&file)
        .unwrap()
        .export_for_player(Default::default())
        .unwrap();
    let m = SequenceMovie::parse(&out.bytes).unwrap();
    assert_eq!(m.track(3).unwrap().descriptions().len(), 2);
    let samples = m.samples(3).unwrap();
    assert_eq!(
        (samples[0].description_index, samples[1].description_index),
        (1, 2)
    );
    let last = file.windows(4).rposition(|s| s == b"mp4a").unwrap();
    file[last..last + 4].copy_from_slice(b"enca");
    assert!(
        AvifTrack::parse(&file)
            .unwrap()
            .export_for_player(EDITED)
            .is_err()
    );
}

#[test]
fn nearest_edit_and_ceiled_header_require_a_matching_media_end() {
    use heif_core::SequenceMovie;
    let file = with_audio();
    let src = SequenceMovie::parse(&file).unwrap();
    let mut mux = visual_mux(1000);
    // 925 remaining audio ticks are 19.2708... ms. The same duration can
    // be represented as 19 ticks in the edit and 20 in the track header.
    mux.copy_audio_track_with_edits(&src, 3, &[edit(Some(35), 19)])
        .unwrap();
    let mut movie = mux.finish().unwrap();
    let idx = movie.windows(4).rposition(|v| v == b"tkhd").unwrap();
    let last = idx + if movie[idx + 4] == 0 { 27 } else { 39 };
    assert_eq!(movie[last], 19);
    let mv = movie.windows(4).position(|v| v == b"mvhd").unwrap();
    let movie_end = mv + if movie[mv + 4] == 0 { 23 } else { 35 };
    assert_eq!(movie[movie_end], 19);
    movie[movie_end] = 20;
    movie[last] = 20;
    let read = SequenceMovie::parse(&movie).unwrap();
    assert_eq!(read.audio_edits(2).unwrap(), [edit(Some(35), 19)]);
    let windows = read.audio_windows(2).unwrap();
    assert_eq!(windows.iter().map(|w| w.duration).sum::<u32>(), 925);
    let t = AvifTrack::parse(&movie).unwrap();
    let out = t.export_for_player(EDITED).unwrap();
    let normalized = SequenceMovie::parse(&out.bytes).unwrap();
    assert_eq!(normalized.audio_edits(2).unwrap(), [edit(Some(35), 925)]);
    assert_eq!(normalized.audio_windows(2).unwrap(), windows);
    movie[movie_end] = 21;
    movie[last] = 21;
    assert!(
        SequenceMovie::parse(&movie)
            .unwrap()
            .audio_edits(2)
            .is_err()
    );
}

#[test]
fn split_tiles_are_reframed_once_and_billed_at_the_new_boundary() {
    let seq = [10, 1, 0, 26, 1, 16, 34, 1, 4];
    let next = [26, 1, 48, 34, 1, 8];
    let tail = [34, 1, 9, 122, 1, 0];
    let mut w = writer(SequencePlays::Finite(2));
    w.push_sample(&[&seq[..], &next[..]].concat(), 10, true)
        .unwrap();
    w.push_sample(&tail, 15, true).unwrap();
    let bytes = w.finish(AV1, None).unwrap();
    let t = AvifTrack::parse(&bytes).unwrap();
    let out = t.export_for_player(Default::default()).unwrap();
    let x = AvifTrack::parse(&out.bytes).unwrap();
    assert_eq!((out.frames, out.media_bytes), (4, 42));
    for i in [0, 2] {
        assert_eq!(x.samples()[i].bytes, seq);
        assert_eq!(x.samples()[i + 1].bytes, [next, tail].concat());
        assert!(!x.samples()[i + 1].is_sync);
        assert_eq!(x.samples()[i + 1].duration, 15);
    }
    let mut w = writer(SequencePlays::Finite(1));
    w.set_edits(SequenceEditList::new(1000, &[edit(Some(0), 10)], None).unwrap());
    w.push_sample(&[&seq[..], &next[..]].concat(), 10, true)
        .unwrap();
    w.push_sample(&tail, 15, true).unwrap();
    let data = w.finish(AV1, None).unwrap();
    let t = AvifTrack::parse(&data).unwrap();
    let out = t
        .export_for_player(PlayerExportOptions {
            max_media_bytes: 9,
            ..EDITED
        })
        .unwrap();
    assert_eq!(out.media_bytes, seq.len());
    assert_eq!(
        AvifTrack::parse(&out.bytes).unwrap().samples()[0].bytes,
        seq
    );
}

#[test]
fn reject_ambiguous_tiles_and_continuations_across_descriptions() {
    for (switch, tail) in [
        (true, vec![34, 1, 4]),
        (false, vec![34, 1, 4, 26, 1, 0]),
        (false, vec![34, 0]),
    ] {
        let mut w = writer(SequencePlays::Finite(1));
        w.push_sample(
            &[10, 1, 0, 26, 1, 16, 34, 1, 1, 26, 1, 48, 34, 1, 2],
            10,
            true,
        )
        .unwrap();
        w.push_sample(&tail, 10, true).unwrap();
        let file = w
            .finish_with_descriptions(
                SequenceDescriptions {
                    configs: &[AV1, AV1],
                    indices: &[1, if switch { 2 } else { 1 }],
                },
                None,
                None,
            )
            .unwrap();
        assert!(
            AvifTrack::parse(&file)
                .unwrap()
                .export_for_player(EDITED)
                .is_err()
        );
    }
}

#[test]
fn resize_reorder_compacts_a_clipped_repeat_in_all_three_tracks() {
    let mut w = writer(SequencePlays::Finite(2));
    w.set_edits(SequenceEditList::new(1000, &[edit(Some(0), 60)], Some(45)).unwrap());
    for i in [0, 2, 1, 3, 5, 4] {
        w.push_sample_at(&av1(true, i as u8), 10, true, i).unwrap();
    }
    for i in 0..6 {
        w.push_alpha(&av1(true, i + 10), true).unwrap();
        w.push_depth(&av1(true, i + 20), true).unwrap();
    }
    let ids = [1, 1, 1, 2, 2, 2];
    let color = [AV1.with_dimensions(16, 16), AV1];
    let mono = [MONO.with_dimensions(16, 16), MONO];
    let aux = SequenceDescriptions {
        configs: &mono,
        indices: &ids,
    };
    let bytes = w
        .finish_with_descriptions(
            SequenceDescriptions {
                configs: &color,
                indices: &ids,
            },
            Some(aux),
            Some(aux),
        )
        .unwrap();
    let out = AvifTrack::parse(&bytes)
        .unwrap()
        .export_for_player(Default::default())
        .unwrap();
    assert_eq!((out.frames, out.edits, out.preroll), (11, 0, 0));
    let t = AvifTrack::parse(&out.bytes).unwrap();
    for (offset, tr) in [
        (0, &t),
        (10, t.alpha_track().unwrap()),
        (20, t.depth_track().unwrap()),
    ] {
        assert!(!tr.has_composition_offsets());
        for (i, s) in tr.samples().iter().enumerate() {
            assert_eq!(
                tr.sample_dimensions(i),
                Some(if i % 6 < 3 { (16, 16) } else { (48, 36) })
            );
            assert_eq!(s.bytes, av1(true, offset + (i % 6) as u8));
            assert_eq!(s.duration, if i == 10 { 5 } else { 10 });
        }
    }
}

#[test]
fn non_output_slots_survive_permutations_auxiliaries_and_repeats() {
    let config = hevc_record(false);
    let mono = hevc_record(true);
    let mut w = writer(SequencePlays::Finite(2));
    let packet = [0, 0, 0, 3, 40, 1, 128];
    for i in [0, 1, 4, 3, 2] {
        if i == 1 || i == 3 {
            w.push_non_output_sample(&packet, 7, false).unwrap();
        } else {
            w.push_sample_at(&packet, 10, i == 0, i).unwrap();
        }
    }
    for _ in 0..5 {
        w.push_alpha(&packet, true).unwrap();
    }
    let input = w
        .finish(
            SequenceConfig::Heic(&config),
            Some(SequenceConfig::Heic(&mono)),
        )
        .unwrap();
    let src = HeicTrack::parse(&input).unwrap();
    let out = src.export_for_player(Default::default()).unwrap();
    assert_eq!((out.frames, out.preroll, out.edits), (6, 4, 0));
    let x = HeicTrack::parse(&out.bytes).unwrap();
    assert_eq!(x.presentation_duration(), 60);
    for (i, index) in [0, 4, 2, 5, 9, 7].into_iter().enumerate() {
        assert_eq!(x.frame_timing(i).unwrap().sample_index, index);
        assert_eq!(x.sample_at_pts(i as u64 * 10 + 9), Some(index));
        assert_eq!(x.frame_at_pts(i as u64 * 10), Some(i));
        assert_eq!(x.run_frame_index(index), Some(i));
    }
    for track in [&x, x.alpha_track().unwrap()] {
        for i in [1, 3, 6, 8] {
            assert_eq!(track.composition_time(i), None);
            assert_eq!(track.run_frame_index(i), None);
            assert_eq!(track.samples()[i].decode_duration, 7);
        }
    }
}

#[test]
fn non_output_requires_a_visible_hevc_v1_program() {
    let h = hevc_record(false);
    let hevc = SequenceConfig::Heic(&h);
    for (config, unsigned, visible) in
        [(AV1, false, true), (hevc, true, true), (hevc, false, false)]
    {
        let mut w = writer(SequencePlays::Finite(1));
        if unsigned {
            w.set_ctts_version(heif_core::CttsVersion::V0);
        }
        w.push_non_output_sample(&[1], 10, true).unwrap();
        if visible {
            w.push_sample(&[2], 10, false).unwrap();
        }
        assert!(w.finish(config, None).is_err());
    }
}

#[test]
fn timed_calibration_lookup_and_capped_export_use_edited_frame_clock() {
    use heif_core::{
        CameraExtrinsics, DepthCalibration, DepthCalibrationSample, DepthRepresentation, DepthType,
        SequenceMovie, SequenceMuxer,
    };
    let mut w = writer(SequencePlays::Finite(2));
    w.set_edits(
        SequenceEditList::new(1000, &[edit(None, 5), edit(Some(0), 40)], Some(35)).unwrap(),
    );
    for i in 0..4 {
        w.push_sample(&av1(true, i), 10, true).unwrap();
        w.push_depth(&av1(true, i + 4), true).unwrap();
    }
    let mut mux = SequenceMuxer::new(1000).unwrap();
    w.finish_into(
        &mut mux,
        VisualHandler::Picture,
        SequenceDescriptions::single(&AV1),
        None,
        Some(SequenceDescriptions::single(&MONO)),
    )
    .unwrap();
    let make = |duration, i| DepthCalibrationSample {
        duration,
        calibration: DepthCalibration {
            representation: DepthRepresentation {
                z_near: Some(1.),
                z_far: Some(10. + f64::from(i)),
                ..DepthRepresentation::new(DepthType::UniformZ)
            },
            intrinsics: None,
        },
        extrinsics: Some(CameraExtrinsics {
            position: [Some(i), None, None],
            ..Default::default()
        }),
    };
    let samples = [make(2, 0), make(3, 1), make(3, 2)];
    assert!(mux.add_depth_calibration_track(2, 0, &samples).is_err());
    assert!(mux.add_depth_calibration_track(1, 100, &samples).is_err());
    assert!(
        mux.add_depth_calibration_track(2, 100, &samples[..2])
            .is_err()
    );
    assert!(
        mux.add_depth_calibration_track(2, 100, &[make(0, 0), make(8, 1)])
            .is_err()
    );
    assert_eq!(
        mux.add_depth_calibration_track(2, 100, &samples).unwrap(),
        3
    );
    assert!(
        mux.add_depth_calibration(2, &samples[0].calibration)
            .is_err()
    );
    let data = mux.finish().unwrap();
    let movie = SequenceMovie::parse(&data).unwrap();
    assert!(movie.depth_calibration(2).is_err());
    let times = movie.depth_calibration_timeline(2).unwrap().unwrap();
    let t = AvifTrack::parse(&data).unwrap();
    let d = t.depth_track().unwrap();
    assert_eq!(times.samples(), samples);
    assert_eq!(times.at_frame(d, 0, 1).unwrap(), Some(&samples[0]));
    assert_eq!(times.at_frame(d, 0, 2).unwrap(), Some(&samples[1]));
    assert_eq!(times.at_frame(d, 1, 0).unwrap(), Some(&samples[2]));
    assert_eq!(times.at_frame(d, 1, 3).unwrap(), None);
    assert!(times.at_frame(&t, 0, 0).is_err());
    assert_eq!(times.at_timestamp(1799, 90000).unwrap(), Some(&samples[0]));
    assert_eq!(times.at_timestamp(1800, 90000).unwrap(), Some(&samples[1]));
    assert_eq!(times.at_timestamp(7200, 90000).unwrap(), None);
    assert!(times.at_timestamp(0, 0).is_err());
    for cap in [1, 2] {
        let opts = PlayerExportOptions {
            max_plays: Some(cap),
            ..EDITED
        };
        let out = t.export_for_player(opts).unwrap();
        let movie = SequenceMovie::parse(&out.bytes).unwrap();
        let got = movie.depth_calibration_timeline(2).unwrap().unwrap();
        if cap == 1 {
            // 45 ms is not an integer at 100 Hz. Preserve the 20 ms cut.
            assert_eq!(got.timescale(), 200);
            assert_eq!(got.samples(), [make(4, 0), make(5, 1)]);
        } else {
            assert_eq!(got.samples(), samples);
        }
        let size = movie
            .tracks()
            .iter()
            .flat_map(|t| movie.samples(t.id).unwrap())
            .map(|s| s.bytes.len())
            .sum::<usize>();
        assert_eq!(size, out.media_bytes);
        assert!(
            t.export_for_player(PlayerExportOptions {
                max_media_bytes: size - 1,
                ..opts
            })
            .is_err()
        );
    }
    let raw = samples[1].to_sample().unwrap();
    for bytes in [
        [raw.clone(), raw.clone()].concat(),
        raw[..raw.len() - 1].to_vec(),
    ] {
        assert!(DepthCalibrationSample::from_sample(&bytes, 3).is_err());
    }
    let mut damaged = data;
    let offset = damaged.windows(4).position(|b| b == b"cmex").unwrap();
    damaged[offset + 4] = 1;
    assert!(
        SequenceMovie::parse(&damaged)
            .unwrap()
            .depth_calibration_timeline(2)
            .is_err()
    );
}

#[test]
fn reverse_uses_each_tracks_display_rank_and_clips_the_second_pass() {
    let mut w = writer(SequencePlays::Finite(2));
    w.set_premultiplied(true);
    let reverse = SequenceEdit::reverse(40, 75, 98304).unwrap();
    w.set_edits(SequenceEditList::new(1000, &[reverse], Some(18)).unwrap());
    for (i, rank) in [0, 2, 1].into_iter().enumerate() {
        w.push_sample_at(&av1(true, rank as u8), [20, 30, 40][rank], true, rank)
            .unwrap();
        w.push_alpha(&av1(true, 10 + i as u8), true).unwrap();
        w.push_depth(&av1(true, 20 + i as u8), true).unwrap();
    }
    let data = w.finish_with_depth(AV1, Some(MONO), Some(MONO)).unwrap();
    let t = AvifTrack::parse(&data).unwrap();
    let export = t.export_for_player(Default::default()).unwrap();
    assert_eq!((export.frames, export.preroll, export.edits), (5, 0, 0));
    let out = AvifTrack::parse(&export.bytes).unwrap();
    assert!(out.is_premultiplied());
    assert_eq!((out.timescale, out.duration), (3000, 174));
    for (pos, (rank, dt)) in [(2, 50), (1, 60), (0, 10), (2, 50), (1, 4)]
        .into_iter()
        .enumerate()
    {
        assert_eq!(out.samples()[pos].duration, dt);
        assert_eq!(out.samples()[pos].bytes, av1(true, rank));
        assert_eq!(
            out.alpha_track().unwrap().samples()[pos].bytes,
            av1(true, 10 + rank)
        );
        assert_eq!(
            out.depth_track().unwrap().samples()[pos].bytes,
            av1(true, 20 + rank)
        );
    }
    assert!(
        t.export_for_player(PlayerExportOptions {
            max_media_bytes: export.media_bytes - 1,
            ..EDITED
        })
        .is_err()
    );
}

#[test]
fn reverse_checks_only_selected_idrs_and_all_auxiliaries() {
    let picture = hevc_record(false);
    let alpha = hevc_record(true);
    for (aux_kind, valid) in [(38, true), (42, false), (2, false)] {
        let mut w = writer(SequencePlays::Finite(1));
        let reverse = SequenceEdit::reverse(20, 40, 65536).unwrap();
        w.set_edits(
            SequenceEditList::new(1000, &[edit(Some(0), 20), edit(None, 5), reverse], None)
                .unwrap(),
        );
        for i in 0..4 {
            let packet = |kind| [0, 0, 0, 4, kind, 1, 128, i];
            w.push_sample(&packet(if i == 1 { 2 } else { 40 }), 10, i != 1)
                .unwrap();
            w.push_alpha(&packet(if i == 3 { aux_kind } else { 40 }), true)
                .unwrap();
        }
        let data = w
            .finish(
                SequenceConfig::Heic(&picture),
                Some(SequenceConfig::Heic(&alpha)),
            )
            .unwrap();
        let t = HeicTrack::parse(&data).unwrap();
        assert!(t.export_for_player(Default::default()).is_err());
        let result = t.export_for_player(EDITED);
        if !valid {
            assert!(matches!(result, Err(ItemError::Unsupported(_))));
            continue;
        }
        let export = result.unwrap();
        let out = HeicTrack::parse(&export.bytes).unwrap();
        assert_eq!(out.presentation_duration(), 45);
        assert_eq!(out.pass_frame_at_pts(0, 21), None);
        for (i, index) in [0, 1, 3, 2].into_iter().enumerate() {
            assert!(!out.frame_is_reverse(i));
            assert_eq!(out.samples()[i].bytes, t.samples()[index].bytes);
            assert_eq!(
                out.alpha_track().unwrap().samples()[i].bytes,
                t.alpha_track().unwrap().samples()[index].bytes
            );
        }
    }
}

#[test]
fn explicit_gap_materialization_includes_leading_trailing_and_clipped_gap() {
    let edits = [edit(None, 3), edit(Some(60), 10), edit(None, 9)];
    let file = movie(SequencePlays::Finite(2), &edits, Some(2));
    let t = AvifTrack::parse(&file).unwrap();
    // Sample 3 is only a restart on color. Sample 8 lies in both sync tables.
    for sample in [3, 8, 10, usize::MAX] {
        assert!(t.export_for_player_with_gap_frame(EDITED, sample).is_err());
    }
    let out = t
        .export_for_player_with_gap_frame(Default::default(), 0)
        .unwrap();
    assert_eq!((out.frames, out.edits, out.preroll), (4, 0, 0));
    let target = AvifTrack::parse(&out.bytes).unwrap();
    assert_eq!(target.presentation_duration(), 24);
    for (i, (src, dt)) in [(0, 3), (6, 10), (0, 9), (0, 2)].into_iter().enumerate() {
        assert_eq!(target.samples()[i].bytes, t.samples()[src].bytes);
        assert_eq!(target.samples()[i].duration, dt);
        assert_eq!(
            target.alpha_track().unwrap().samples()[i].bytes,
            t.alpha_track().unwrap().samples()[src].bytes
        );
    }
    assert!(matches!(
        t.export_for_player_with_gap_frame(
            PlayerExportOptions {
                max_media_bytes: out.media_bytes - 1,
                ..Default::default()
            },
            0
        ),
        Err(ItemError::Limit)
    ));
}
