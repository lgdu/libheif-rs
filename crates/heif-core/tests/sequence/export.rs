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
    w.push_depth(&av1(true, 1), true).unwrap();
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
