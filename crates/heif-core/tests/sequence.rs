// SPDX-License-Identifier: LGPL-3.0-or-later
#[path = "sequence/fixture.rs"]
mod fixture;

use heif_core::{AvifTrack, ItemError, PrimaryItem};

const CONFIG: &[u8] = &[0x81, 0, 12, 0];

#[test]
fn media_ticks_and_borrowed_extents_do_not_depend_on_a_primary_item() {
    for wide in [false, true] {
        for fixed in [false, true] {
            let packets: [&[u8]; 3] = if fixed {
                [b"ab", b"cd", b"ef"]
            } else {
                [b"a", b"bc", b"def"]
            };
            let file = fixture::file(packets, CONFIG, wide, fixed);
            assert!(PrimaryItem::parse(&file).is_err());
            let t = AvifTrack::parse(&file).unwrap();
            assert_eq!((t.id, t.width, t.height), (2, 16, 16));
            assert_eq!((t.movie_timescale, t.movie_duration), (1000, 1000));
            assert_eq!((t.timescale, t.duration), (11, 11));
            assert_eq!(t.av1_config, CONFIG);
            assert!(t.color.unwrap().full_range);
            assert_eq!(t.samples().len(), 3);
            for (i, s) in t.samples().iter().enumerate() {
                assert_eq!(s.bytes, packets[i]);
                assert!(file.as_ptr_range().contains(&s.bytes.as_ptr()));
                assert_eq!((s.pts, s.duration), [(0, 3), (3, 3), (6, 5)][i]);
                assert_eq!(s.is_sync, fixed || i == 0);
            }
        }
    }
}

fn change(file: &mut [u8], kind: &[u8; 4], field: usize, value: u32) {
    let start = file.windows(4).position(|x| x == kind).unwrap() + 4 + field * 4;
    file[start..start + 4].copy_from_slice(&value.to_be_bytes());
}

#[test]
fn inconsistent_tables_are_rejected_before_releasing_any_packet() {
    let file = fixture::file([b"a", b"bc", b"def"], CONFIG, false, false);
    for (kind, field, value) in [
        (b"mdhd", 3, 0),
        (b"mdhd", 4, 10),
        (b"tkhd", 5, 999),
        (b"elst", 3, 1),
        (b"elst", 4, 32768),
        (b"url ", 0, 0),
        (b"stsd", 1, 2),
        (b"stts", 2, 0),
        (b"stts", 3, 0),
        (b"stts", 4, 2),
        (b"stts", 5, 6),
        (b"stss", 2, 2),
        (b"stss", 2, 4),
        (b"stsc", 2, 2),
        (b"stsc", 3, 0),
        (b"stsc", 4, 2),
        (b"stsc", 5, 1),
        (b"stsc", 6, u32::MAX),
        (b"stsz", 2, u32::MAX),
        (b"stsz", 3, 0),
        (b"stsz", 4, 3),
        (b"stco", 2, 8),
        (b"stco", 3, 28),
        (b"stco", 3, u32::MAX),
    ] {
        let mut bad = file.clone();
        change(&mut bad, kind, field, value);
        assert!(AvifTrack::parse(&bad).is_err(), "{kind:?} field {field}");
    }
    for len in 0..file.len() {
        assert!(AvifTrack::parse(&file[..len]).is_err(), "{len}");
    }
    let mut wide = fixture::file([b"a"; 3], CONFIG, true, true);
    change(&mut wide, b"co64", 2, 1);
    assert!(AvifTrack::parse(&wide).is_err());
}

#[test]
fn no_fallback_for_fragmented_edited_or_ambiguous_tracks() {
    let file = fixture::file([b"a"; 3], CONFIG, false, false);
    for kind in [b"ctts", b"stz2", b"cslg"] {
        let mut bad = file.clone();
        let offset = bad.windows(4).position(|s| s == b"stss").unwrap();
        bad[offset..offset + 4].copy_from_slice(kind);
        assert!(matches!(
            AvifTrack::parse(&bad),
            Err(ItemError::Unsupported(_))
        ));
    }
    let mut duplicate = file.clone();
    let moov = file.windows(4).position(|s| s == b"moov").unwrap() - 4;
    let trak = file.windows(4).position(|s| s == b"trak").unwrap() - 4;
    duplicate.extend(&file[trak..]);
    let length = (duplicate.len() - moov) as u32;
    duplicate[moov..moov + 4].copy_from_slice(&length.to_be_bytes());
    assert!(matches!(
        AvifTrack::parse(&duplicate),
        Err(ItemError::Unsupported(_))
    ));
    let mut fragmented = file;
    fragmented.extend(b"\0\0\0\x08moof");
    assert!(matches!(
        AvifTrack::parse(&fragmented),
        Err(ItemError::Unsupported(_))
    ));
}

#[test]
fn config_cannot_supply_a_display_picture() {
    for obu in [
        &[0x32, 1, 0][..],
        &[0x0a, 2, 1],
        &[0x0a, 128],
        &[0x0a, 0, 0x0a, 0],
    ] {
        let config = [CONFIG, obu].concat();
        assert!(AvifTrack::parse(&fixture::file([b"a"; 3], &config, false, true)).is_err());
    }
}

#[test]
fn auxiliary_tracks_bind_by_id_with_rationally_equal_timelines() {
    use heif_core::AvifTrackKind;
    let base = fixture::file([b"a"; 3], CONFIG, false, false);
    let alpha = fixture::aux(base, 8, "alpha", [b"b"; 3]);
    let mut file = fixture::aux(alpha, 4, "depth", [b"c"; 3]);
    // Same PTS and durations, but the first auxiliary uses twice the timescale.
    for (name, field, n) in [
        (b"mdhd", 3, 22),
        (b"mdhd", 4, 22),
        (b"stts", 3, 6),
        (b"stts", 5, 10),
    ] {
        change(&mut file, name, field, n);
    }
    let main = AvifTrack::parse(&file).unwrap();
    assert_eq!(main.kind, AvifTrackKind::Picture);
    assert_eq!(main.id, 2);
    let a = main.alpha_track().unwrap();
    let z = main.depth_track().unwrap();
    assert_eq!((a.id, a.kind), (8, AvifTrackKind::Alpha { master: 2 }));
    assert_eq!((z.id, z.kind), (4, AvifTrackKind::Depth { master: 2 }));
    assert_eq!((a.samples()[1].pts, z.samples()[1].pts), (3, 6));
    assert_eq!(a.samples()[0].bytes, b"b");
    assert_eq!(z.samples()[0].bytes, b"c");
    assert!(main.audio_track_ids().is_empty());
    change(&mut file, b"stts", 3, 7);
    change(&mut file, b"stts", 5, 8);
    assert!(matches!(
        AvifTrack::parse(&file),
        Err(ItemError::Invalid("auxiliary reference or timing"))
    ));
}

#[test]
fn ambiguous_and_dangling_auxiliaries_never_become_opaque() {
    let base = fixture::file([b"a"; 3], CONFIG, false, false);
    let mut file = fixture::aux(base.clone(), 3, "alpha", [b"b"; 3]);
    for extra in [
        fixture::aux(file.clone(), 4, "alpha", [b"c"; 3]),
        fixture::aux(base.clone(), 2, "depth", [b"c"; 3]),
        fixture::aux(base, 4, "unknown", [b"c"; 3]),
    ] {
        assert!(AvifTrack::parse(&extra).is_err());
    }
    for id in [0, 3, 55] {
        change(&mut file, b"auxl", 0, id);
        assert!(AvifTrack::parse(&file).is_err());
    }
}

#[test]
fn repeat_edits_are_bounded_and_do_not_expand_the_index() {
    use heif_core::SequencePlays;
    let mut file = fixture::file([b"a"; 3], CONFIG, false, false);
    for (length, expected) in [
        (3000, SequencePlays::Finite(3)),
        (u32::MAX, SequencePlays::Infinite),
    ] {
        fixture::repeat(&mut file, length);
        let t = AvifTrack::parse(&file).unwrap();
        assert_eq!(t.plays, expected);
        assert_eq!(t.samples().len(), 3);
        assert_eq!(t.duration, 11);
    }
    fixture::repeat(&mut file, 2500);
    assert!(AvifTrack::parse(&file).is_err());
    fixture::repeat(&mut file, u32::MAX);
    change(&mut file, b"elst", 2, 0);
    assert!(AvifTrack::parse(&file).is_err());
}

#[test]
fn time_lookup_uses_half_open_media_intervals_and_common_sync_points() {
    let mut base = fixture::file([b"a"; 3], CONFIG, false, false);
    fixture::all_sync(&mut base, 0);
    let file = fixture::aux(base, 3, "alpha", [b"b"; 3]);
    let mut file = fixture::aux(file, 4, "depth", [b"c"; 3]);
    let track = AvifTrack::parse(&file).unwrap();
    for (pts, index) in [(0, 0), (2, 0), (3, 1), (5, 1), (6, 2), (10, 2)] {
        assert_eq!(track.sample_at_pts(pts), Some(index));
    }
    for pts in [11, u64::MAX] {
        assert_eq!(track.sample_at_pts(pts), None);
    }
    assert!(track.samples()[2].is_sync);
    assert_eq!(track.nearest_sync_sample(2), Some(0));
    assert_eq!(track.nearest_sync_sample(3), None);
    assert_eq!(track.nearest_sync_sample(usize::MAX), None);
    fixture::all_sync(&mut file, 1);
    let track = AvifTrack::parse(&file).unwrap();
    assert_eq!(track.alpha_track().unwrap().nearest_sync_sample(2), Some(2));
    assert_eq!(track.nearest_sync_sample(2), Some(0));
    fixture::all_sync(&mut file, 0);
    assert_eq!(
        AvifTrack::parse(&file).unwrap().nearest_sync_sample(2),
        Some(2)
    );
}

#[test]
fn a_sync_flag_does_not_make_a_continuation_standalone() {
    let left = [26, 1, 0, 34, 1, 1, 26, 1, 0, 34, 1, 2];
    let right = [34, 1, 3, 122, 1, 0];
    let mut file = fixture::file([&left, &right, b"x"], CONFIG, false, false);
    fixture::all_sync(&mut file, 0);
    let track = AvifTrack::parse(&file).unwrap();
    assert_eq!(track.nearest_sync_sample(1), Some(1));
    assert_eq!(track.decoder_input(1).unwrap(), (&left[6..], &right[..]));
    assert!(track.sync_decoder_input(1).is_err());
    assert!(track.sync_decoder_input(usize::MAX).is_err());
}
