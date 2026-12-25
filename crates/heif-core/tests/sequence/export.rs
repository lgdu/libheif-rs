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
