// SPDX-License-Identifier: LGPL-3.0-or-later
use heif_core::{
    AvifTrack, CttsVersion, HeicTrack, ItemError, Nclx, SequenceConfig, SequencePlays,
    SequenceWriter,
};

const COLOR: Nclx = Nclx {
    primaries: 1,
    transfer: 13,
    matrix: 6,
    full_range: true,
};
const AV1: SequenceConfig<'_> = SequenceConfig::Avif(&[0x81, 0, 12, 0]);
const MONO: SequenceConfig<'_> = SequenceConfig::Avif(&[0x81, 0, 28, 0]);

fn writer(plays: SequencePlays) -> SequenceWriter {
    SequenceWriter::new(48, 36, 1000, plays, COLOR).unwrap()
}

#[test]
fn interleaved_chunks_preserve_raw_sample_data_and_per_track_sync() {
    let mut w = writer(SequencePlays::Finite(2));
    // A delayed picture encoder may lag behind its coverage encoder.
    w.push_alpha(b"first mask", true).unwrap();
    w.push_alpha(b"second mask", true).unwrap();
    w.push_sample(b"first", 3, true).unwrap();
    w.push_sample(b"second", 3, false).unwrap();
    w.push_alpha(b"third mask", false).unwrap();
    w.push_sample(b"third", 5, true).unwrap();
    let file = w.finish(AV1, Some(MONO)).unwrap();
    let track = AvifTrack::parse(&file).unwrap();
    assert_eq!((track.width, track.height), (48, 36));
    assert_eq!((track.duration, track.movie_duration), (11, 22));
    assert_eq!(track.plays, SequencePlays::Finite(2));
    assert_eq!(track.color, Some(COLOR));
    assert_eq!(track.samples()[1].bytes, b"second");
    assert!(!track.samples()[1].is_sync);
    let alpha = track.alpha_track().unwrap();
    assert_eq!(alpha.samples()[1].bytes, b"second mask");
    assert!(alpha.samples()[1].is_sync);
    assert!(!alpha.samples()[2].is_sync);
    assert_eq!(track.frame_timing(2), alpha.frame_timing(2));
    assert_eq!(track.frame_timing(2).unwrap().pts, 6);
}

#[test]
fn duration_sentinels_and_long_edits_do_not_truncate() {
    let max = u32::MAX;
    for (dt, plays) in [
        (max, SequencePlays::Finite(1)),
        (max, SequencePlays::Finite(2)),
        (max, SequencePlays::Infinite),
        (1, SequencePlays::Finite(u64::from(max))),
        (3, SequencePlays::Finite(u64::from(max) + 2)),
    ] {
        let mut w = writer(plays);
        w.push_sample(b"a", dt, true).unwrap();
        let bytes = w.finish(AV1, None).unwrap();
        let track = AvifTrack::parse(&bytes).unwrap();
        assert_eq!(track.duration, u64::from(dt));
        assert_eq!(track.plays, plays);
    }
    for ticks in [1, 2] {
        let mut w = writer(SequencePlays::Finite(u64::MAX));
        w.push_sample(b"a", ticks, true).unwrap();
        assert_eq!(w.finish(AV1, None), Err(ItemError::Limit));
    }
}

#[test]
fn incomplete_or_inconsistent_tracks_cannot_be_published() {
    assert!(SequenceWriter::new(1, 1, 0, SequencePlays::Infinite, COLOR).is_err());
    let empty = || writer(SequencePlays::Finite(1));
    assert!(empty().finish(AV1, None).is_err());
    let ready = || {
        let mut w = empty();
        assert!(w.push_sample(&[], 1, true).is_err());
        assert!(w.push_sample(b"x", 0, true).is_err());
        assert!(w.push_sample(b"x", 1, false).is_err());
        assert!(w.push_alpha(b"x", false).is_err());
        w.push_sample(b"key", 1, true).unwrap();
        w
    };
    assert!(ready().finish(SequenceConfig::Heic(&[]), None).is_err());
    assert!(ready().finish(AV1, Some(MONO)).is_err());
    let with_alpha = || {
        let mut w = ready();
        w.push_alpha(b"mask", true).unwrap();
        w
    };
    assert!(with_alpha().finish(AV1, None).is_err());
    assert!(with_alpha().finish(AV1, Some(AV1)).is_err());
    assert!(
        with_alpha()
            .finish(AV1, Some(SequenceConfig::Heic(&[])))
            .is_err()
    );
    let mut w = with_alpha();
    w.push_sample(b"second", 2, false).unwrap();
    assert!(w.finish(AV1, Some(MONO)).is_err());
}

// Minimal VPS/SPS/PPS records for the container tests, not decodable pictures.
fn hevc_record(mono: bool) -> Vec<u8> {
    let mut config = vec![0; 23];
    config[0] = 1;
    config[1] = 1;
    config[16] = u8::from(!mono);
    config[21] = 3;
    config[22] = 3;
    for kind in 32..=34 {
        config.extend_from_slice(&[kind | 0x80, 0, 1, 0, 3, kind << 1, 1, 128]);
    }
    config
}

#[test]
fn only_explicit_av1_alpha_can_carry_coverage_in_yuv420() {
    let mut w = writer(SequencePlays::Finite(1));
    w.push_sample(b"image", 1, true).unwrap();
    w.push_alpha(b"mask", true).unwrap();
    // The writer stays monochrome-only. Reproduce the external layouts by
    // replacing just the second sample entry's av1C in a valid movie.
    let mut file = w.finish(AV1, Some(MONO)).unwrap();
    let i = file.windows(4).rposition(|s| s == b"av1C").unwrap() + 4;
    for (profile, flags) in [(31, 0x0c), (13, 0x4c), (0x40, 0x6c)] {
        file[i..i + 4].copy_from_slice(&[0x81, profile, flags, 0]);
        let t = AvifTrack::parse(&file).unwrap();
        assert_eq!(t.alpha_track().unwrap().av1_config[2], flags);
        let m = heif_core::SequenceMovie::parse(&file).unwrap();
        let visual = m.visual_track(t.id).unwrap();
        assert_eq!(visual.alpha_track().unwrap().samples()[0].bytes, b"mask");
    }
    for (profile, flags) in [(0x20, 0), (0x40, 8), (0, 0x6c), (0, 0x0f)] {
        file[i..i + 4].copy_from_slice(&[0x81, profile, flags, 0]);
        assert!(AvifTrack::parse(&file).is_err());
    }
    file[i..i + 4].copy_from_slice(&[0x81, 0, 12, 0]);
    let role = file.windows(5).position(|s| s == b"alpha").unwrap();
    for name in [b"depth", b"other"] {
        file[role..role + 5].copy_from_slice(name);
        assert!(AvifTrack::parse(&file).is_err());
    }

    let mut w = writer(SequencePlays::Finite(1));
    w.push_sample(b"image", 1, true).unwrap();
    w.push_alpha(b"mask", true).unwrap();
    let mut file = w
        .finish(
            SequenceConfig::Heic(&hevc_record(false)),
            Some(SequenceConfig::Heic(&hevc_record(true))),
        )
        .unwrap();
    let i = file.windows(4).rposition(|s| s == b"hvcC").unwrap() + 4;
    file[i + 16] = 1;
    assert!(HeicTrack::parse(&file).is_err());
    let m = heif_core::SequenceMovie::parse(&file).unwrap();
    assert!(m.visual_track(1).is_err());
}

#[test]
fn variable_durations_follow_display_indices_across_two_permutations() {
    let mut w = writer(SequencePlays::Finite(2));
    let durations = [40, 17, 83, 31, 70];
    for (picture, alpha) in [0, 3, 1, 2, 4].into_iter().zip([0, 2, 1, 4, 3]) {
        w.push_sample_at(&[picture as u8], durations[picture], picture == 0, picture)
            .unwrap();
        w.push_alpha_at(&[alpha as u8], alpha == 0, alpha).unwrap();
    }
    let bytes = w
        .finish(
            SequenceConfig::Heic(&hevc_record(false)),
            Some(SequenceConfig::Heic(&hevc_record(true))),
        )
        .unwrap();
    assert_eq!(bytes.windows(5).filter(|v| *v == b"ctts\x01").count(), 2);
    let t = heif_core::HeicTrack::parse(&bytes).unwrap();
    assert_eq!((t.duration, t.movie_duration), (241, 482));
    for track in [&t, t.alpha_track().unwrap()] {
        let mut pts = 0;
        for (rank, d) in durations.into_iter().enumerate() {
            let i = track.sample_in_output_order(rank).unwrap();
            let s = &track.samples()[i];
            assert_eq!(s.bytes, &[rank as u8]);
            assert_eq!(
                (s.pts, s.duration, s.decode_duration),
                (pts, d, durations[i])
            );
            assert_eq!(track.composition_time(i), Some(pts as i64));
            pts += u64::from(d);
        }
    }
    assert_eq!(t.composition_time(1), Some(140));
    assert_eq!(t.alpha_track().unwrap().composition_time(1), Some(57));
}

#[test]
fn unsigned_offsets_compensate_each_track_without_changing_playback() {
    for plays in [
        SequencePlays::Finite(1),
        SequencePlays::Finite(2),
        SequencePlays::Infinite,
    ] {
        let mut w = writer(plays);
        w.set_ctts_version(CttsVersion::V0);
        let dt = [40, 17, 83, 31, 70];
        for (i, a) in [0, 3, 1, 2, 4].into_iter().zip([0, 2, 1, 4, 3]) {
            w.push_sample_at(&[i as u8], dt[i], i == 0, i).unwrap();
            w.push_alpha_at(&[a as u8], a == 0, a).unwrap();
        }
        let bytes = w
            .finish(
                SequenceConfig::Heic(&hevc_record(false)),
                Some(SequenceConfig::Heic(&hevc_record(true))),
            )
            .unwrap();
        assert_eq!(bytes.windows(5).filter(|v| *v == b"ctts\0").count(), 2);
        let track = HeicTrack::parse(&bytes).unwrap();
        for (t, shift) in [(&track, 83), (track.alpha_track().unwrap(), 31)] {
            assert_eq!(t.plays, plays);
            assert_eq!(t.presentation_duration(), 241);
            let mut pts = 0;
            for (rank, duration) in dt.into_iter().enumerate() {
                let timing = t.frame_timing(rank).unwrap();
                let i = timing.sample_index;
                assert_eq!((timing.pts, timing.duration), (pts, duration));
                assert_eq!(t.samples()[i].bytes, &[rank as u8]);
                assert_eq!(t.composition_time(i), Some(pts as i64 + shift));
                pts += u64::from(duration);
            }
        }
    }
}

#[test]
fn unsigned_timing_uses_wide_media_start_and_checks_the_shifted_range() {
    // Offsets [0, d, d, -2d] require a shift of 2d, even for a short last slot.
    for d in [1 << 30, u32::MAX / 3, u32::MAX / 3 + 1] {
        let mut w = writer(SequencePlays::Finite(1));
        w.set_ctts_version(CttsVersion::V0);
        for i in [0, 2, 3, 1] {
            w.push_sample_at(b"x", [1, d, d, 10][i], i == 0, i).unwrap();
        }
        let result = w.finish(SequenceConfig::Heic(&hevc_record(false)), None);
        if d > u32::MAX / 3 {
            assert_eq!(result, Err(ItemError::Limit));
            continue;
        }
        let bytes = result.unwrap();
        assert!(bytes.windows(5).any(|s| s == b"elst\x01"));
        let t = HeicTrack::parse(&bytes).unwrap();
        assert_eq!(t.composition_time(0), Some(i64::from(d) * 2));
        assert_eq!(t.composition_time(1), Some(i64::from(d) * 3 + 1));
        assert_eq!(t.frame_timing(1).unwrap().pts, 1);
        assert_eq!(t.frame_timing(3).unwrap().duration, 10);
    }
    let mut w = writer(SequencePlays::Finite(1));
    w.set_ctts_version(CttsVersion::V0);
    w.push_sample(b"first", 30, true).unwrap();
    let bytes = w
        .finish(SequenceConfig::Heic(&hevc_record(false)), None)
        .unwrap();
    assert!(!bytes.windows(4).any(|s| s == b"ctts" || s == b"elst"));
}

#[test]
fn reordered_tracks_require_a_bijection_and_representable_offsets() {
    let new = || writer(SequencePlays::Finite(1));
    let hvcc = hevc_record(false);
    let h = SequenceConfig::Heic(&hvcc);
    let mut w = new();
    w.push_sample_at(b"0", 7, true, 0).unwrap();
    assert!(w.push_sample_at(b"again", 8, false, 0).is_err());
    assert!(w.push_sample_at(b"huge", 1, false, usize::MAX).is_err());
    w.push_sample_at(b"2", 9, false, 2).unwrap();
    assert!(w.finish(h, None).is_err());
    let mut w = new();
    for i in [0, 2, 1] {
        w.push_sample_at(b"x", 3, i == 0, i).unwrap();
    }
    let reordered = w.finish(AV1, None).unwrap();
    assert_eq!(
        AvifTrack::parse(&reordered)
            .unwrap()
            .sample_in_output_order(1),
        Some(2)
    );
    for indices in [[0, 1, 1], [0, 1, 3]] {
        let mut w = new();
        for i in indices {
            w.push_sample(b"p", 1, true).unwrap();
            w.push_alpha_at(b"a", true, i).unwrap();
        }
        assert!(
            w.finish(h, Some(SequenceConfig::Heic(&hevc_record(true))))
                .is_err()
        );
    }
    for durations in [[1, u32::MAX, 1, 1], [1, 1, i32::MAX as u32, 1]] {
        let mut w = new();
        for i in [0, 2, 3, 1] {
            w.push_sample_at(b"x", durations[i], i == 0, i).unwrap();
        }
        assert_eq!(w.finish(h, None), Err(ItemError::Limit));
    }
}

#[test]
fn standalone_cover_is_a_separate_item_and_never_counts_as_a_sample() {
    let cover = heif_core::SingleImage::Avif {
        config: [0x81, 0, 12, 0],
        packet: b"still",
    }
    .mux(16, 16)
    .unwrap();
    let mut w = writer(SequencePlays::Finite(1));
    assert!(w.set_cover(&cover[..cover.len() - 1]).is_err());
    w.set_cover(&cover).unwrap();
    assert!(w.set_cover(&cover).is_err());
    w.push_sample(b"movie", 7, true).unwrap();
    let file = w.finish(AV1, None).unwrap();
    let item = heif_core::PrimaryItem::parse(&file).unwrap();
    assert_eq!(item.data.as_ref(), b"still");
    let track = AvifTrack::parse(&file).unwrap();
    assert_eq!(track.samples().len(), 1);
    assert_eq!(track.duration, 7);
    assert_eq!(track.samples()[0].bytes, b"movie");
    let mut w = writer(SequencePlays::Infinite);
    w.set_cover(&cover).unwrap();
    w.push_sample(b"movie", 1, true).unwrap();
    assert!(
        w.finish(SequenceConfig::Heic(&hevc_record(false)), None)
            .is_err()
    );
    let mut w = writer(SequencePlays::Infinite);
    w.push_alpha(b"mask", true).unwrap();
    assert!(w.set_cover(&cover).is_err());
}

#[test]
fn auxiliary_track_references_preserve_roles_and_reject_wrong_targets() {
    let mut w = writer(SequencePlays::Finite(1));
    w.set_premultiplied(true);
    w.push_depth(b"distance", true).unwrap();
    w.push_alpha(b"mask", true).unwrap();
    w.push_sample(b"picture", 20, true).unwrap();
    let file = w.finish_with_depth(AV1, Some(MONO), Some(MONO)).unwrap();
    let track = AvifTrack::parse(&file).unwrap();
    assert!(track.is_premultiplied());
    assert_eq!(track.alpha_track().unwrap().samples()[0].bytes, b"mask");
    assert_eq!(track.depth_track().unwrap().samples()[0].bytes, b"distance");
    let pos = file.windows(4).position(|x| x == b"prem").unwrap() + 4;
    for id in [0u32, 1, 3, 8] {
        let mut bad = file.clone();
        bad[pos..pos + 4].copy_from_slice(&id.to_be_bytes());
        assert!(AvifTrack::parse(&bad).is_err());
    }
    let mut w = writer(SequencePlays::Finite(1));
    w.push_depth(b"z", true).unwrap();
    w.push_sample(b"p", 1, true).unwrap();
    let file = w.finish_with_depth(AV1, None, Some(MONO)).unwrap();
    let t = AvifTrack::parse(&file).unwrap();
    assert_eq!(t.depth_track().unwrap().id, 2);
    assert!(t.alpha_track().is_none() && !t.is_premultiplied());
}

#[test]
fn missing_mismatched_or_untyped_auxiliary_tracks_fail() {
    for (prem, n, cfg) in [
        (true, 1, Some(MONO)),
        (false, 2, Some(MONO)),
        (false, 0, Some(MONO)),
        (false, 1, None),
        (false, 1, Some(AV1)),
    ] {
        let mut w = writer(SequencePlays::Finite(1));
        w.set_premultiplied(prem);
        w.push_sample(b"p", 1, true).unwrap();
        for _ in 0..n {
            w.push_depth(b"z", true).unwrap();
        }
        assert!(w.finish_with_depth(AV1, None, cfg).is_err());
    }
}

#[test]
fn cover_locations_are_local_and_cannot_extend_into_movie_packets() {
    let cover = heif_core::SingleImage::Avif {
        config: [0x81, 0, 12, 0],
        packet: b"still",
    }
    .mux(16, 16)
    .unwrap();
    let pos = cover.windows(4).position(|x| x == b"iloc").unwrap();
    for field in [pos + 16, pos + 26] {
        let mut invalid = cover.clone();
        invalid[field..field + 4].fill(0);
        assert!(heif_core::SequenceCover::parse(&invalid).is_err());
    }
    let mut w = writer(SequencePlays::Finite(1));
    w.push_depth(b"z", true).unwrap();
    assert!(w.set_cover(&cover).is_err());
}

#[test]
fn variable_speed_dwell_gaps_and_partial_pass_use_exact_boundaries() {
    use heif_core::{SequenceEdit, SequenceEditList};
    let mut w = writer(SequencePlays::Finite(3));
    for dt in [40, 40, 20] {
        w.push_sample(b"x", dt, true).unwrap()
    }
    let edits = [
        SequenceEdit {
            duration: 1,
            media_time: None,
            rate: 65536,
        },
        SequenceEdit {
            duration: 34,
            media_time: Some(5),
            rate: 98304,
        },
        SequenceEdit {
            duration: 7,
            media_time: Some(50),
            rate: 0,
        },
    ];
    w.set_edits(SequenceEditList::new(600, &edits, Some(18)).unwrap());
    let file = w.finish(AV1, None).unwrap();
    let t = AvifTrack::parse(&file).unwrap();
    assert_eq!(
        (t.movie_timescale, t.timescale, t.presentation_timescale()),
        (600, 1000, 3000)
    );
    assert_eq!(
        (
            t.track_duration,
            t.presentation_duration(),
            t.tail_duration()
        ),
        (102, 210, Some(90))
    );
    assert_eq!((t.pass_frame_count(0), t.pass_frame_count(2)), (4, 2));
    assert_eq!(t.pass_frame_timing(2, 1).unwrap().duration, 15);
    assert_eq!(t.pass_frame_timing(2, 0).unwrap().sample_end, 2);
    assert!(t.pass_frame_timing(2, 2).is_none());
    for (i, (n, pts, dt)) in [(0, 5, 70), (1, 75, 80), (2, 155, 20), (1, 175, 35)]
        .into_iter()
        .enumerate()
    {
        let f = t.frame_timing(i).unwrap();
        assert_eq!((f.sample_index, f.pts, f.duration), (n, pts, dt));
        for j in pts..pts + u64::from(dt) {
            assert_eq!(t.frame_at_pts(j), Some(i))
        }
    }
    assert_eq!(t.frame_at_pts(4), None);
    assert_eq!(t.frame_at_pts(210), None);
}

#[test]
fn invalid_rates_and_unrepresentable_clocks_are_rejected() {
    use heif_core::{SequenceEdit, SequenceEditList};
    let edit = SequenceEdit {
        duration: 8,
        media_time: Some(0),
        rate: 65536,
    };
    for (scale, rate, tail) in [
        (0, 65536, None),
        (1, u32::MAX, None),
        (1, 65536, Some(0)),
        (1, 65536, Some(8)),
    ] {
        assert!(SequenceEditList::new(scale, &[SequenceEdit { rate, ..edit }], tail).is_err());
    }
    for (scale, rate, tail) in [
        (u32::MAX, 65536, None),
        (1000, 131072, None),
        (1000, 65536, Some(2)),
    ] {
        let mut w = writer(SequencePlays::Infinite);
        w.push_sample(b"x", 8, true).unwrap();
        w.set_edits(SequenceEditList::new(scale, &[SequenceEdit { rate, ..edit }], tail).unwrap());
        assert!(w.finish(AV1, None).is_err());
    }
}

#[test]
fn sample_description_indices_are_one_based_and_switch_at_sync_only() {
    use heif_core::SequenceDescriptions;
    let second = SequenceConfig::Avif(&[0x81, 0, 0x4c, 0, 0x7a, 1, 0]);
    let movie = |indices: &[u32], sync| {
        let mut w = writer(SequencePlays::Finite(1));
        for flag in [true, sync, true] {
            w.push_sample(b"x", 1, flag).unwrap()
        }
        w.finish_with_descriptions(
            SequenceDescriptions {
                configs: &[AV1, second],
                indices,
            },
            None,
            None,
        )
    };
    for ids in [&[][..], &[1, 2], &[0, 1, 2], &[1, 3, 1]] {
        assert!(movie(ids, true).is_err())
    }
    assert!(movie(&[1, 2, 1], false).is_err());
    let mut bytes = movie(&[2, 1, 2], true).unwrap();
    let t = AvifTrack::parse(&bytes).unwrap();
    assert_eq!(t.description_count(), 2);
    assert_eq!(t.av1_config[2], 0x4c);
    assert_eq!(t.sample_entry(1).unwrap().av1_config[2], 12);
    assert!(t.sample_entry(3).is_none());
    assert_eq!(t.description_range(1), Some(1..2));
    assert_eq!(t.sync_decoder_input(2).unwrap().0, &[0x7a, 1, 0]);
    let offset = bytes.windows(4).position(|b| b == b"stsc").unwrap() + 20;
    bytes[offset..offset + 4].copy_from_slice(&3u32.to_be_bytes());
    assert!(AvifTrack::parse(&bytes).is_err());
}

mod multi {
    use super::*;
    use heif_core::{
        MetadataSample, SequenceDescriptions, SequenceMovie, SequenceMuxer, VisualHandler,
    };

    fn add(m: &mut SequenceMuxer, handler: VisualHandler, scale: u32, alpha: bool) -> u32 {
        let mut w = SequenceWriter::new(48, 36, scale, SequencePlays::Finite(1), COLOR).unwrap();
        w.push_sample(if alpha { b"a" } else { b"b" }, 30, true)
            .unwrap();
        if alpha {
            w.push_alpha(b"mask", true).unwrap();
            w.push_depth(b"z", true).unwrap();
            w.set_premultiplied(true);
        }
        w.finish_into(
            m,
            handler,
            SequenceDescriptions::single(&AV1),
            alpha.then(|| SequenceDescriptions::single(&MONO)),
            alpha.then(|| SequenceDescriptions::single(&MONO)),
        )
        .unwrap()
    }
    const SAMPLES: [MetadataSample<'static>; 2] = [
        MetadataSample {
            bytes: b"abc\0",
            duration: 31,
        },
        MetadataSample {
            bytes: b"\x00\xff",
            duration: 100,
        },
    ];

    #[test]
    fn independent_clocks_and_rebased_auxiliary_ids() {
        let mut m = SequenceMuxer::new(1000).unwrap();
        let a = add(&mut m, VisualHandler::Picture, 1000, false);
        let meta = m.add_uri_track("urn:test", 2000, &SAMPLES).unwrap();
        let b = add(&mut m, VisualHandler::Video, 1500, true);
        assert_eq!((a, meta, b), (1, 2, 3));
        m.add_reference(meta, *b"cdsc", b).unwrap();
        m.add_reference(a, *b"xref", meta).unwrap();
        m.add_reference(meta, *b"cdsc", a).unwrap();
        m.add_reference(b, *b"xref", meta).unwrap();
        let data = m.finish().unwrap();
        let dir = SequenceMovie::parse(&data).unwrap();
        assert_eq!((dir.duration, dir.timescale), (66, 1000));
        assert_eq!(dir.tracks().len(), 5);
        assert_eq!(dir.track(0).unwrap().id, a);
        assert!(dir.track(6).is_none());
        let t = dir.track(meta).unwrap();
        assert_eq!((t.handler, t.duration, t.timescale), (*b"meta", 131, 2000));
        assert!(t.entry(0).is_none());
        assert_eq!(t.entry(1).unwrap().uri, Some("urn:test"));
        assert_eq!(t.targets(*b"cdsc").collect::<Vec<_>>(), [b, a]);
        assert_eq!(
            dir.referring_tracks(meta, *b"xref").collect::<Vec<_>>(),
            [a, b]
        );
        let packets = dir.samples(meta).unwrap();
        assert_eq!((packets[1].dts, packets[1].bytes), (31, SAMPLES[1].bytes));
        assert_eq!(dir.samples(0).unwrap()[0].bytes, b"b");
        assert!(dir.samples(9).is_err());
        assert!(AvifTrack::parse(&data).is_err());
        assert!(AvifTrack::parse_track(&data, meta).is_err());
        assert!(
            AvifTrack::parse_track(&data, 0)
                .unwrap()
                .alpha_track()
                .is_none()
        );
        let t = AvifTrack::parse_track(&data, b).unwrap();
        assert_eq!((t.handler, t.track_duration), (*b"vide", 20));
        assert_eq!(t.samples()[0].bytes, b"a");
        assert!(t.is_premultiplied());
        assert_eq!(t.alpha_track().unwrap().id, 4);
        assert_eq!(t.depth_track().unwrap().id, 5);
        assert_eq!(
            AvifTrack::parse_track(&data, 4).unwrap().samples()[0].bytes,
            b"mask"
        );
        assert_eq!(dir.samples(5).unwrap()[0].bytes, b"z");
    }

    #[test]
    fn invalid_additions_do_not_consume_track_ids_or_change_data() {
        assert!(SequenceMuxer::new(0).is_err());
        let mut m = SequenceMuxer::new(1000).unwrap();
        assert!(m.add_uri_track("urn:a", 1000, &SAMPLES).is_err());
        let a = add(&mut m, VisualHandler::Video, 1000, false);
        for (uri, hz) in [("", 1000), ("urn:a\0x", 1000), ("urn:b", 0)] {
            assert!(m.add_uri_track(uri, hz, &SAMPLES).is_err());
        }
        for bad in [
            MetadataSample {
                bytes: b"",
                duration: 1,
            },
            MetadataSample {
                bytes: b"bad",
                duration: 0,
            },
        ] {
            assert!(m.add_uri_track("urn:a", 1000, &[SAMPLES[0], bad]).is_err());
        }
        let meta = m.add_uri_track("urn:b", 1000, &SAMPLES).unwrap();
        assert_eq!(meta, 2);
        m.add_reference(meta, *b"cdsc", a).unwrap();
        for (src, dest) in [(0, a), (a, 0), (a, a), (3, a), (meta, 4), (meta, meta)] {
            assert!(m.add_reference(src, *b"cdsc", dest).is_err());
        }
        let data = m.finish().unwrap();
        assert_eq!(AvifTrack::parse(&data).unwrap().handler, *b"vide");
        assert_eq!(
            SequenceMovie::parse(&data)
                .unwrap()
                .samples(meta)
                .unwrap()
                .len(),
            2
        );
        let mut bad = data.clone();
        let p = bad.windows(5).position(|b| b == b"urn:b").unwrap();
        bad[p + 5] = b'!';
        assert!(SequenceMovie::parse(&bad).is_err());
        for dest in [0u32, 2, 8] {
            let mut bad = data.clone();
            let p = bad.windows(4).position(|b| b == b"cdsc").unwrap() + 4;
            bad[p..p + 4].copy_from_slice(&dest.to_be_bytes());
            assert!(SequenceMovie::parse(&bad).is_err());
        }
        // The movie directory never resolves a payload. A bad metadata offset
        // fails at access time and cannot read a byte from the movie header.
        let mut bad = data;
        let p = bad.windows(4).rposition(|b| b == b"stco").unwrap() + 12;
        bad[p..p + 4].fill(0);
        let dir = SequenceMovie::parse(&bad).unwrap();
        assert!(dir.samples(meta).is_err());
        assert_eq!(dir.samples(a).unwrap()[0].bytes, b"b");
    }

    #[test]
    fn disabled_tracks_stay_listed_and_external_payloads_are_never_read() {
        let mut m = SequenceMuxer::new(1000).unwrap();
        let a = add(&mut m, VisualHandler::Picture, 1000, false);
        let b = add(&mut m, VisualHandler::Video, 1000, false);
        let md = m.add_uri_track("urn:test", 2000, &SAMPLES).unwrap();
        let mut data = m.finish().unwrap();
        let h = data.windows(4).position(|x| x == b"tkhd").unwrap();
        data[h + 7] &= !1;
        let dir = SequenceMovie::parse(&data).unwrap();
        assert!(!dir.track(a).unwrap().enabled);
        assert_eq!(dir.track(0).unwrap().id, b);
        assert_eq!(AvifTrack::parse(&data).unwrap().id, b);
        assert!(AvifTrack::parse_track(&data, a).is_err());
        let url = data.windows(4).rposition(|x| x == b"url ").unwrap();
        data[url + 7] = 0;
        let dir = SequenceMovie::parse(&data).unwrap();
        assert_eq!(
            dir.track(md).unwrap().entry(1).unwrap().uri,
            Some("urn:test")
        );
        assert!(dir.samples(md).is_err());
        assert_eq!(dir.samples(b).unwrap()[0].bytes, b"b");
    }

    #[test]
    fn reserve_auxiliary_semantics_and_bind_thumbnails() {
        for kind in [*b"prem", *b"auxl", *b"thmb"] {
            let mut m = SequenceMuxer::new(1000).unwrap();
            let a = add(&mut m, VisualHandler::Picture, 1000, false);
            let b = add(&mut m, VisualHandler::Picture, 1000, false);
            m.add_reference(b, kind, a).unwrap();
            if &kind == b"thmb" {
                let data = m.finish().unwrap();
                assert_eq!(
                    AvifTrack::parse(&data)
                        .unwrap()
                        .thumbnail_track()
                        .unwrap()
                        .id,
                    b
                );
                assert_eq!(AvifTrack::parse_track(&data, b).unwrap().id, b);
            } else {
                assert!(m.finish().is_err());
            }
        }
    }

    #[test]
    fn capacity_and_64_bit_movie_length() {
        let mut m = SequenceMuxer::new(1000).unwrap();
        add(&mut m, VisualHandler::Video, 1000, false);
        for id in 2..=32 {
            assert_eq!(
                m.add_uri_track(
                    "urn:wide",
                    1,
                    &[MetadataSample {
                        bytes: b"x",
                        duration: u32::MAX
                    }]
                )
                .unwrap(),
                id
            );
        }
        assert!(m.add_uri_track("urn:wide", 1, &SAMPLES).is_err());
        let data = m.finish().unwrap();
        let dir = SequenceMovie::parse(&data).unwrap();
        assert_eq!(dir.duration, u64::from(u32::MAX) * 1000);
        assert_eq!(dir.samples(32).unwrap()[0].duration, u32::MAX);
    }
}

#[test]
fn negative_edits_project_the_exclusive_end_and_short_last_pass() {
    use heif_core::{SequenceEdit, SequenceEditList};
    let reverse = SequenceEdit::reverse(40, 75, 98304).unwrap();
    assert_eq!(reverse.signed_rate(), -98304);
    assert!(SequenceEdit::reverse(1, 0, 65536).is_err());
    assert!(SequenceEdit::reverse(1, 1, 0).is_err());
    let mut w = writer(SequencePlays::Finite(2));
    for dt in [20, 30, 40] {
        w.push_sample(b"x", dt, true).unwrap();
    }
    w.set_edits(SequenceEditList::new(1000, &[reverse], Some(18)).unwrap());
    let file = w.finish(AV1, None).unwrap();
    let t = AvifTrack::parse(&file).unwrap();
    assert_eq!(t.presentation_timescale(), 3000);
    for (pass, expected) in [
        (0, &[(2, 50), (1, 60), (0, 10)][..]),
        (1, &[(2, 50), (1, 4)][..]),
    ] {
        let mut at = 0;
        assert_eq!(t.pass_frame_count(pass), expected.len());
        for (i, &(physical, duration)) in expected.iter().enumerate() {
            let f = t.pass_frame_timing(pass, i).unwrap();
            assert_eq!(
                (f.sample_index, f.pts, f.duration),
                (physical, at, duration)
            );
            assert!(t.frame_is_reverse(i));
            assert_eq!(t.pass_frame_at_pts(pass, at), Some(i));
            at += u64::from(duration);
            assert_eq!(t.pass_frame_at_pts(pass, at - 1), Some(i));
        }
        assert!(t.pass_frame_at_pts(pass, at).is_none());
    }
    for (end, duration) in [(91, 10), (90, 91), (10, 11)] {
        let mut w = writer(SequencePlays::Finite(1));
        w.push_sample(b"x", 90, true).unwrap();
        w.set_edits(
            SequenceEditList::new(
                1000,
                &[SequenceEdit::reverse(duration, end, 65536).unwrap()],
                None,
            )
            .unwrap(),
        );
        assert!(w.finish(AV1, None).is_err());
    }
}

#[test]
fn mixed_descriptions_are_isolated_by_codec_size_and_output_boundary() {
    use heif_core::{DecoderRun, MixedTrack, SequenceDescriptions};
    let h = hevc_record(false);
    let make = |size, order: [usize; 4], sync| {
        let mut w = writer(SequencePlays::Finite(1));
        for (i, display) in order.into_iter().enumerate() {
            w.push_sample_at(&[i as u8], 10, i == 0 || (i == 2 && sync), display)
                .unwrap();
        }
        w.finish_with_descriptions(
            SequenceDescriptions {
                configs: &[AV1, SequenceConfig::Heic(&h).with_dimensions(size, 24)],
                indices: &[1, 1, 2, 2],
            },
            None,
            None,
        )
    };
    let data = make(32, [1, 0, 2, 3], true).unwrap();
    assert_eq!(&data[8..12], b"msf1");
    let t = MixedTrack::parse(&data).unwrap();
    assert_eq!(t.sample_dimensions(1), Some((48, 36)));
    assert_eq!(t.sample_dimensions(2), Some((32, 24)));
    assert_eq!(t.sample_dimensions(4), None);
    assert!(AvifTrack::parse_track(&data, 1).is_err());
    assert!(HeicTrack::parse_track(&data, 1).is_err());
    let DecoderRun::Av1(a) = t.decoder_run(1).unwrap() else {
        panic!()
    };
    assert_eq!(a.frame_timing(0).unwrap().sample_index, 1);
    let DecoderRun::Hevc(b) = t.decoder_run(2).unwrap() else {
        panic!()
    };
    assert_eq!(
        (b.samples()[0].dts, b.samples()[0].pts, b.width, b.height),
        (0, 0, 32, 24)
    );
    assert_eq!(b.samples()[0].bytes.as_ptr(), t.samples()[2].bytes.as_ptr());
    assert!(t.decoder_run(4).is_err());
    assert!(make(32, [0, 2, 1, 3], true).is_err());
    assert!(make(32, [0, 1, 2, 3], false).is_err());
    assert!(make(0, [0, 1, 2, 3], true).is_err());
    assert!(make(49, [0, 1, 2, 3], true).is_err());
}

#[test]
fn depth_metadata_is_bound_to_its_own_auxiliary_and_movie_clock() {
    use heif_core::{
        DepthCalibration, DepthRepresentation, DepthType, SequenceDescriptions as Descs,
        SequenceMovie, SequenceMuxer, VisualHandler,
    };
    let mut mux = SequenceMuxer::new(2000).unwrap();
    let cal = DepthCalibration {
        representation: DepthRepresentation {
            z_near: Some(1.),
            z_far: Some(8.),
            ..DepthRepresentation::new(DepthType::UniformZ)
        },
        intrinsics: None,
    };
    for id in [1, 5] {
        let mut w = writer(SequencePlays::Finite(2));
        w.push_sample(b"a", 40, true).unwrap();
        w.push_alpha(b"b", true).unwrap();
        w.push_depth(b"c", true).unwrap();
        assert_eq!(
            w.finish_into(
                &mut mux,
                VisualHandler::Picture,
                Descs::single(&AV1),
                Some(Descs::single(&MONO)),
                Some(Descs::single(&MONO))
            )
            .unwrap(),
            id
        );
        assert!(mux.add_depth_calibration(id, &cal).is_err());
        assert!(mux.add_depth_calibration(id + 1, &cal).is_err());
        assert_eq!(mux.add_depth_calibration(id + 2, &cal).unwrap(), id + 3);
        assert!(mux.add_depth_calibration(id + 2, &cal).is_err());
        assert!(mux.add_reference(id + 3, *b"cdsc", id).is_err());
    }
    let bytes = mux.finish().unwrap();
    let movie = SequenceMovie::parse(&bytes).unwrap();
    for id in [1, 5] {
        assert_eq!(movie.depth_calibration(id + 2).unwrap(), Some(cal.clone()));
        assert!(movie.depth_calibration(id + 1).is_err());
        assert_eq!(movie.samples(id + 3).unwrap()[0].duration, 160);
    }
    let mut damaged = bytes;
    let i = damaged.windows(4).position(|b| b == b"auxC").unwrap();
    damaged[i] = b'X';
    let movie = SequenceMovie::parse(&damaged).unwrap();
    assert!(movie.depth_calibration(3).is_err());
    assert_eq!(movie.depth_calibration(7).unwrap(), Some(cal));
}

mod annotations {
    use super::*;
    use heif_core::{
        AuxiliaryOptions, AuxiliaryStream, MetadataSample, SampleMetadata, SequenceDescriptions,
        SequenceMovie, SequenceMuxer, TaiClockInfo, TaiTimestamp, TrackMetadata, VisualHandler,
    };

    fn fixture() -> SequenceMuxer {
        let mut mux = SequenceMuxer::new(1000).unwrap();
        let mut w = writer(SequencePlays::Finite(1));
        for i in [0, 2, 1] {
            w.push_sample_at(&[i as u8], 20, true, i).unwrap();
            w.push_alpha(&[i as u8 + 3], true).unwrap();
        }
        w.finish_into(
            &mut mux,
            VisualHandler::Picture,
            SequenceDescriptions {
                configs: &[AV1, SequenceConfig::Avif(&[0x81, 0, 0x4c, 0, 0x7a, 1, 0])],
                indices: &[1, 2, 2],
            },
            Some(SequenceDescriptions::single(&MONO)),
            None,
        )
        .unwrap();
        mux.add_uri_track(
            "urn:example:test",
            1000,
            &[MetadataSample {
                bytes: b"end",
                duration: 60,
            }],
        )
        .unwrap();
        mux
    }

    fn fields() -> TrackMetadata {
        TrackMetadata {
            content_id: Some("track".into()),
            clocks: vec![
                None,
                Some(TaiClockInfo {
                    clock_drift_rate: -1,
                    ..Default::default()
                }),
            ],
            samples: vec![
                SampleMetadata::default(),
                SampleMetadata {
                    timestamp: Some(TaiTimestamp {
                        tai_timestamp: 55,
                        ..Default::default()
                    }),
                    content_id: Some("two".into()),
                },
                SampleMetadata {
                    timestamp: None,
                    content_id: Some("one".into()),
                },
            ],
            extra: vec![AuxiliaryStream {
                kind: *b"test",
                parameter: 7,
                samples: vec![vec![], vec![0; 255], vec![1]],
            }],
        }
    }

    #[test]
    fn auxiliary_layouts_follow_physical_order_and_rebase_other_tracks() {
        for interleaved in [true, false] {
            let mut mux = fixture();
            mux.set_track_metadata(
                1,
                &fields(),
                AuxiliaryOptions {
                    interleaved,
                    ..Default::default()
                },
            )
            .unwrap();
            let file = mux.finish().unwrap();
            let movie = SequenceMovie::parse(&file).unwrap();
            assert_eq!(movie.track_metadata(1).unwrap(), fields());
            assert_eq!(
                movie.track(1).unwrap().auxiliary_types().unwrap(),
                [(*b"stai", 0), (*b"suid", 0), (*b"test", 7)]
            );
            let t = AvifTrack::parse(&file).unwrap();
            let m = movie.track_metadata(1).unwrap();
            let idx = t.sample_in_output_order(1).unwrap();
            assert_eq!(m.samples[idx].content_id.as_deref(), Some("one"));
            assert_eq!(movie.samples(3).unwrap()[0].bytes, b"end");
            for (i, v) in [0, 2, 1].into_iter().enumerate() {
                assert_eq!(movie.samples(1).unwrap()[i].bytes, &[v]);
                assert_eq!(movie.samples(2).unwrap()[i].bytes, &[v + 3]);
            }
        }
    }

    #[test]
    fn rewrite_preserves_reorder_descriptions_alpha_and_custom_auxiliary_streams() {
        let mut mux = fixture();
        mux.set_track_metadata(
            1,
            &fields(),
            AuxiliaryOptions {
                interleaved: true,
                ..Default::default()
            },
        )
        .unwrap();
        let mut data = mux.finish().unwrap();
        // Widen the visual offsets. The original movie has its moov after mdat.
        let offset = |kind: &[u8]| data.windows(4).position(|w| w == kind).unwrap();
        let parents = [b"moov", b"trak", b"mdia", b"minf", b"stbl", b"stco"].map(|k| offset(k) - 4);
        let at = offset(b"stco");
        data[at..at + 4].copy_from_slice(b"co64");
        for i in (0..3).rev() {
            let p = at + 12 + 4 * i;
            data.splice(p..p, [0; 4]);
        }
        for p in parents {
            let n = u32::from_be_bytes(data[p..p + 4].try_into().unwrap());
            data[p..p + 4].copy_from_slice(&(n + 12).to_be_bytes());
        }
        let movie = SequenceMovie::parse(&data).unwrap();
        let mut meta = movie.track_metadata(1).unwrap();
        meta.samples[2].content_id = Some("revised".into());
        meta.clocks.swap(0, 1);
        meta.content_id = None;
        let bytes = movie.rewrite_annotations(&[(1, &meta)]).unwrap();
        let updated = SequenceMovie::parse(&bytes).unwrap();
        assert_eq!(updated.track_metadata(1).unwrap(), meta);
        assert!(bytes.windows(4).any(|k| k == b"co64"));
        for id in 1..=3 {
            let signature = |s: &heif_core::SequenceSample<'_>| {
                (
                    s.bytes.to_vec(),
                    s.pts,
                    s.dts,
                    s.duration,
                    s.description_index,
                    s.is_sync,
                )
            };
            assert_eq!(
                movie
                    .samples(id)
                    .unwrap()
                    .iter()
                    .map(signature)
                    .collect::<Vec<_>>(),
                updated
                    .samples(id)
                    .unwrap()
                    .iter()
                    .map(signature)
                    .collect::<Vec<_>>()
            );
        }
        assert_eq!(updated.rewrite_annotations(&[]).unwrap(), bytes);
        for changes in [
            vec![(0, &meta)],
            vec![(99, &meta)],
            vec![(1, &meta), (1, &meta)],
        ] {
            assert!(movie.rewrite_annotations(&changes).is_err());
        }
        meta.samples.pop();
        assert!(movie.rewrite_annotations(&[(1, &meta)]).is_err());
    }

    #[test]
    fn required_fields_and_invalid_packets_fail_before_replacing_metadata() {
        let mut mux = fixture();
        mux.set_track_metadata(1, &fields(), Default::default())
            .unwrap();
        for opts in [
            AuxiliaryOptions {
                require_content_ids: true,
                ..Default::default()
            },
            AuxiliaryOptions {
                require_timestamps: true,
                ..Default::default()
            },
        ] {
            assert!(mux.set_track_metadata(1, &fields(), opts).is_err());
        }
        for i in 0..6 {
            let mut m = fields();
            match i {
                0 => m.extra[0].samples[0] = vec![0; 256],
                1 => m.samples[0].content_id = Some("x".repeat(255)),
                2 => m.samples[0].content_id = Some("a\0b".into()),
                3 => m.clocks.truncate(1),
                4 => m.extra.push(m.extra[0].clone()),
                _ => m.samples.truncate(1),
            }
            assert!(mux.set_track_metadata(1, &m, Default::default()).is_err());
        }
        let f = mux.finish().unwrap();
        assert_eq!(
            SequenceMovie::parse(&f).unwrap().track_metadata(1).unwrap(),
            fields()
        );
    }

    #[test]
    fn short_fixed_table_and_64_bit_offsets() {
        let mut mux = fixture();
        let sample = SampleMetadata {
            timestamp: None,
            content_id: Some("same".into()),
        };
        let m = TrackMetadata {
            samples: vec![sample; 3],
            ..Default::default()
        };
        mux.set_track_metadata(1, &m, Default::default()).unwrap();
        let mut f = mux.finish().unwrap();
        let offset = |kind: &[u8]| f.windows(4).position(|b| b == kind).unwrap();
        let sizes = offset(b"saiz");
        let pos = offset(b"saio");
        let parents = [b"moov", b"trak", b"mdia", b"minf", b"stbl", b"saio"].map(|k| offset(k) - 4);
        assert_eq!(f[sizes + 16], 5);
        f[sizes + 20] = 1;
        f[pos + 4] = 1;
        f.splice(pos + 20..pos + 20, [0; 4]);
        for i in parents {
            let n = u32::from_be_bytes(f[i..i + 4].try_into().unwrap());
            f[i..i + 4].copy_from_slice(&(n + 4).to_be_bytes());
        }
        let movie = SequenceMovie::parse(&f).unwrap();
        let meta = movie.track_metadata(1).unwrap();
        let output = movie.rewrite_annotations(&[]).unwrap();
        assert_eq!(
            SequenceMovie::parse(&output)
                .unwrap()
                .track_metadata(1)
                .unwrap(),
            meta
        );
        assert_eq!(meta.samples[0], m.samples[0]);
        assert_eq!(
            meta.samples[1..],
            [SampleMetadata::default(), SampleMetadata::default()]
        );
    }

    #[test]
    fn reject_unpaired_out_of_bounds_and_malformed_sample_metadata() {
        let mut mux = fixture();
        mux.set_track_metadata(1, &fields(), Default::default())
            .unwrap();
        let file = mux.finish().unwrap();
        for (needle, offset, change) in [
            (&b"saiz"[..], 0, b'x'),
            (b"saio", 20, 255),
            (b"saio", 19, 2),
            (b"saiz", 20, 4),
            (b"saiz", 22, 8),
            (b"two\0", 3, b'!'),
            (b"two\0", 1, 0),
        ] {
            let mut f = file.clone();
            let at = f.windows(needle.len()).position(|v| v == needle).unwrap();
            f[at + offset] = change;
            let m = SequenceMovie::parse(&f).unwrap();
            assert!(m.track_metadata(1).is_err(), "{needle:?} at {offset}");
            assert!(m.samples(3).is_ok());
            assert!(m.rewrite_annotations(&[]).is_err());
        }
    }
}
#[path = "sequence/export.rs"]
mod export;

#[test]
fn hevc_sequence_brand_follows_compatible_profile() {
    for (profile, compat, brand) in [
        (1, 1, b"hevc"),
        (3, 3, b"hevc"),
        (2, 2, b"hevx"),
        (4, 4, b"hevx"),
        (5, 5, b"msf1"),
        (9, 9, b"msf1"),
        (11, 11, b"msf1"),
        (9, 1, b"hevc"),
        (11, 4, b"hevx"),
        (4, 3, b"hevc"),
    ] {
        let mut config = hevc_record(false);
        config[1] = profile;
        config[2..6].copy_from_slice(&(1u32 << (31 - compat)).to_be_bytes());
        let mut w = writer(SequencePlays::Finite(1));
        w.push_sample(&[0], 40, true).unwrap();
        let file = w.finish(SequenceConfig::Heic(&config), None).unwrap();
        assert_eq!(&file[8..12], brand);
        let brands = &file[16..u32::from_be_bytes(file[..4].try_into().unwrap()) as usize];
        for b in [b"msf1", b"hevc", b"hevx"] {
            assert_eq!(
                brands.chunks_exact(4).any(|c| c == b),
                b == b"msf1" || b == brand
            );
        }
    }
}
