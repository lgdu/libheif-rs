// SPDX-License-Identifier: LGPL-3.0-or-later
use super::{AUX, AUX_CONFIG, COLOR, COLOR_CONFIG, TEN, TEN_CONFIG, change, fixture, movie};
use heif_heic::{SequenceDecoder, SequenceFrame};

fn same(a: &SequenceFrame, b: &SequenceFrame) {
    assert_eq!(
        (a.play_index, a.index, a.sample_index, a.pts, a.duration),
        (b.play_index, b.index, b.sample_index, b.pts, b.duration)
    );
    for (expected, actual) in [
        (Some(&a.image), Some(&b.image)),
        (a.alpha.as_ref(), b.alpha.as_ref()),
        (a.depth.as_ref(), b.depth.as_ref()),
    ] {
        assert_eq!(expected.is_some(), actual.is_some());
        if let (Some(x), Some(y)) = (expected, actual) {
            assert_eq!(
                (x.width, x.height, x.format, x.source_color),
                (y.width, y.height, y.format, y.source_color)
            );
            assert_eq!(x.bytes, y.bytes);
        }
    }
}

fn exercise(data: &[u8], passes: u32, starts: &[usize]) {
    let linear = SequenceDecoder::with_playback(data, 1, passes)
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    assert_eq!(linear.len(), starts.len());
    for threads in [1, 4] {
        let mut cursor = SequenceDecoder::with_playback(data, threads, passes)
            .unwrap()
            .into_cursor();
        assert_eq!(cursor.last_seek_start(), None);
        for (i, f) in linear.iter().enumerate().rev() {
            for query in [None, Some(f.pts), Some(f.pts + u64::from(f.duration) - 1)] {
                let got = match query {
                    None => cursor.seek_frame(i as u64),
                    Some(pts) => cursor.seek_timestamp(pts),
                }
                .unwrap();
                same(f, &got);
                assert_eq!(cursor.last_seek_start(), Some(starts[i]));
                if let Some(next) = linear.get(i + 1) {
                    same(next, &cursor.next().unwrap().unwrap());
                } else {
                    assert!(cursor.next().is_none());
                }
            }
        }
    }
}

fn inter_after_idr() -> Vec<u8> {
    let mut file = movie([COLOR[0], COLOR[0], COLOR[1]], COLOR_CONFIG);
    fixture::all_sync(&mut file, 0);
    file
}

#[test]
fn inter_picture_falls_back_to_latest_valid_anchor_instead_of_zero() {
    let file = inter_after_idr();
    let mut cursor = SequenceDecoder::new(&file).unwrap().into_cursor();
    assert_eq!(cursor.track().nearest_sync_sample(2), Some(2));
    assert_eq!(cursor.seek_frame(2).unwrap().image.bytes[0], 103);
    assert_eq!(cursor.last_seek_start(), Some(1));
    exercise(&file, 1, &[0, 1, 1]);
}

#[test]
fn common_sync_checks_both_auxiliary_roles_and_their_payloads() {
    let mut color = movie([TEN[0], TEN[0], TEN[1]], TEN_CONFIG);
    fixture::all_sync(&mut color, 0);
    let mut aux = movie([AUX[0], AUX[0], AUX[1]], AUX_CONFIG);
    fixture::all_sync(&mut aux, 0);
    let inter = movie(AUX, AUX_CONFIG);
    for (role, other) in [("1", "2"), ("2", "1")] {
        let add = |base, id, kind, t: &[u8]| {
            fixture::attach(base, id, &format!("urn:mpeg:hevc:2015:auxid:{kind}"), t)
        };
        let base = add(color.clone(), 7, other, &aux);
        let file = add(base.clone(), 8, role, &aux);
        exercise(&file, 1, &[0, 1, 1]);
        let file = add(base.clone(), 8, role, &inter);
        assert_eq!(
            SequenceDecoder::new(&file)
                .unwrap()
                .track()
                .nearest_sync_sample(2),
            Some(0)
        );
        exercise(&file, 1, &[0, 0, 0]);
        // Even unanimous sync flags cannot make the third track independent.
        let mut mislabeled = inter.clone();
        fixture::all_sync(&mut mislabeled, 0);
        let file = add(base, 8, role, &mislabeled);
        assert_eq!(
            SequenceDecoder::new(&file)
                .unwrap()
                .track()
                .nearest_sync_sample(2),
            Some(2)
        );
        exercise(&file, 1, &[0, 0, 0]);
    }
}

#[test]
fn thumbnail_is_indexed_but_does_not_constrain_full_size_seeks() {
    let mut file = fixture::attach(inter_after_idr(), 7, "unused", &movie(COLOR, COLOR_CONFIG));
    change(&mut file, b"auxi", b"free");
    change(&mut file, b"auxv", b"pict");
    change(&mut file, b"auxl", b"thmb");
    let decoder = SequenceDecoder::new(&file).unwrap();
    let t = decoder.track();
    let thumb = t.thumbnail_track().unwrap();
    assert_eq!((t.id, thumb.id), (2, 7));
    assert_eq!(thumb.nearest_sync_sample(2), Some(0));
    assert_eq!(t.nearest_sync_sample(2), Some(2));
    exercise(&file, 1, &[0, 1, 1]);
    let pos = file.windows(4).position(|x| x == b"thmb").unwrap() + 4;
    for id in [0u32, 7, 99] {
        let mut bad = file.clone();
        bad[pos..pos + 4].copy_from_slice(&id.to_be_bytes());
        assert!(SequenceDecoder::new(&bad).is_err());
    }
    let mut bad = file;
    let pos = bad.windows(4).position(|x| x == b"stts").unwrap() + 16;
    bad[pos..pos + 4].copy_from_slice(&2u32.to_be_bytes());
    bad[pos + 8..pos + 12].copy_from_slice(&7u32.to_be_bytes());
    assert!(SequenceDecoder::new(&bad).is_err());
}

#[test]
fn seek_uses_edited_times_and_physical_anchors_across_passes() {
    let file = fixture::edits(
        inter_after_idr(),
        &[(2, -1), (5, 4), (1, 0), (2, 8)],
        true,
        3,
    );
    exercise(&file, 2, &[1, 1, 0, 1, 1, 1, 0, 1]);
    let mut cur = SequenceDecoder::with_playback(&file, 1, 2)
        .unwrap()
        .into_cursor();
    let f = cur.seek_timestamp(12).unwrap();
    assert_eq!(
        (f.play_index, f.index, f.sample_index, f.duration),
        (1, 0, 1, 2)
    );
    for invalid in [0, 1, 10, 11, 20, u64::MAX] {
        assert!(cur.seek_timestamp(invalid).is_err());
    }
    for invalid in [8, 9, u64::MAX] {
        assert!(cur.seek_frame(invalid).is_err());
    }
    assert_eq!(cur.last_seek_start(), Some(1));
    assert_eq!(cur.next().unwrap().unwrap().pts, 14);
    assert_eq!(cur.seek_frame(0).unwrap().pts, 2);
}

#[test]
fn conversion_preserves_position_and_infinite_loops_respect_the_cap() {
    let mut file = movie(COLOR, COLOR_CONFIG);
    fixture::repeat(&mut file, u32::MAX);
    exercise(&file, 2, &[0; 6]);
    let mut dec = SequenceDecoder::with_playback(&file, 1, 2).unwrap();
    assert_eq!(dec.next().unwrap().unwrap().index, 0);
    let mut cur = dec.into_cursor();
    assert_eq!(cur.next().unwrap().unwrap().index, 1);
    assert_eq!(cur.seek_timestamp(21).unwrap().sample_index, 2);
    assert!(cur.seek_frame(6).is_err() && cur.seek_timestamp(22).is_err());
    assert!(cur.next().is_none());
    assert_eq!(cur.seek_frame(3).unwrap().pts, 11);
}

#[test]
fn bad_input_is_not_masked_and_a_later_idr_recovers_after_an_error() {
    let mut file = movie([&COLOR[0][..6], COLOR[0], COLOR[1]], COLOR_CONFIG);
    fixture::all_sync(&mut file, 0);
    let mut cursor = SequenceDecoder::new(&file).unwrap().into_cursor();
    assert_eq!(cursor.seek_frame(2).unwrap().image.bytes[0], 103);
    assert_eq!(cursor.last_seek_start(), Some(1));
    assert!(cursor.seek_frame(0).is_err());
    assert_eq!(cursor.last_seek_start(), None);
    assert!(cursor.next().is_none());
    assert_eq!(cursor.seek_timestamp(3).unwrap().image.bytes[0], 60);
    assert_eq!(cursor.next().unwrap().unwrap().image.bytes[0], 103);
    assert!(cursor.next().is_none());
}

// Two declared closed groups. The second starts on a P picture, so the
// slice header must overrule both the sync and the direct-reference tables.
fn grouped(reference: u32) -> Vec<u8> {
    let mut file = movie(COLOR, COLOR_CONFIG);
    fixture::all_sync(&mut file, 0);
    let mut groups = Vec::new();
    let mut desc = b"\x01\0\0\0refs\0\0\0\0\0\0\0\x03".to_vec();
    for id in [1u32, 2] {
        desc.extend(5u32.to_be_bytes());
        desc.extend(id.to_be_bytes());
        desc.push(0);
    }
    desc.extend(9u32.to_be_bytes());
    desc.extend([0, 0, 0, 0, 1]);
    desc.extend(reference.to_be_bytes());
    let mut map = b"\0\0\0\0refs\0\0\0\x03".to_vec();
    for i in 1..=3u32 {
        map.extend(1u32.to_be_bytes());
        map.extend(i.to_be_bytes());
    }
    for (name, data) in [(b"sgpd", desc), (b"sbgp", map)] {
        groups.extend((data.len() as u32 + 8).to_be_bytes());
        groups.extend(name);
        groups.extend(data);
    }
    // In this fixture stbl is the final child in each ancestor.
    for name in [b"moov", b"trak", b"mdia", b"minf", b"stbl"] {
        let start = file.windows(4).position(|s| s == name).unwrap() - 4;
        let size = (file.len() - start + groups.len()) as u32;
        file[start..start + 4].copy_from_slice(&size.to_be_bytes());
    }
    file.extend(groups);
    file
}

#[test]
fn reference_metadata_alone_cannot_authorize_a_restart() {
    let file = grouped(2);
    let decoder = SequenceDecoder::new(&file).unwrap();
    assert!(decoder.track().independent_group_start(1));
    assert!(!decoder.track().independent_group_start(2));
    exercise(&file, 1, &[0; 3]);
    // A reference behind the current group, a missing ID or a forward
    // reference disables the optional index without changing linear reads.
    for id in [1, 0, 3] {
        let bad = grouped(id);
        let t = SequenceDecoder::new(&bad).unwrap();
        assert!(!t.track().independent_group_start(1));
        exercise(&bad, 1, &[0; 3]);
    }
}
