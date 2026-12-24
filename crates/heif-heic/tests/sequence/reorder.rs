// SPDX-License-Identifier: LGPL-3.0-or-later
use super::{COLOR, COLOR_CONFIG, fixture, movie};
use heif_core::HeicTrack;
use heif_heic::{DecodeError, SequenceDecoder};

// Three self-generated 16x16 pictures with Y = 32, 96, 160 and neutral
// chroma. x265 qp=1:bframes=1:b-adapt=0:keyint=30:scenecut=0:info=0.
// Physical access units are IDR, P, B. No native encoder needed at test time.
const CONFIG: &[u8] = &[
    1, 1, 96, 0, 0, 0, 144, 0, 0, 0, 0, 0, 30, 240, 0, 252, 253, 248, 248, 0, 0, 15, 3, 160, 0, 1,
    0, 24, 64, 1, 12, 1, 255, 255, 1, 96, 0, 0, 3, 0, 144, 0, 0, 3, 0, 0, 3, 0, 30, 145, 48, 36,
    161, 0, 1, 0, 38, 66, 1, 1, 1, 96, 0, 0, 3, 0, 144, 0, 0, 3, 0, 0, 3, 0, 30, 160, 136, 69, 150,
    68, 234, 242, 185, 160, 32, 0, 0, 3, 0, 32, 0, 0, 3, 1, 129, 162, 0, 1, 0, 6, 68, 1, 193, 113,
    161, 18,
];
const SAMPLES: [&[u8]; 3] = [
    &[
        0, 0, 0, 13, 40, 1, 175, 6, 184, 146, 41, 107, 159, 243, 156, 11, 128,
    ],
    &[
        0, 0, 0, 16, 2, 1, 208, 17, 87, 132, 49, 131, 52, 81, 70, 123, 253, 173, 227, 224,
    ],
    &[0, 0, 0, 10, 0, 1, 224, 36, 191, 134, 11, 240, 243, 212],
];

fn find(file: &[u8], kind: &[u8; 4]) -> usize {
    file.windows(4).position(|s| s == kind).unwrap()
}

fn add(mut file: Vec<u8>, name: &[u8; 4], values: &[u32]) -> Vec<u8> {
    let size = 8 + 4 * values.len() as u32;
    for kind in [b"moov", b"trak", b"mdia", b"minf", b"stbl"] {
        let pos = find(&file, kind) - 4;
        let bytes = &mut file[pos..pos + 4];
        let old = u32::from_be_bytes(bytes[..].try_into().unwrap());
        bytes.copy_from_slice(&(old + size).to_be_bytes());
    }
    let at = find(&file, b"stts") - 4;
    let mut data = size.to_be_bytes().to_vec();
    data.extend(name);
    data.extend(values.iter().flat_map(|v| v.to_be_bytes()));
    file.splice(at..at, data);
    file
}

fn reordered() -> Vec<u8> {
    add(
        movie(SAMPLES, CONFIG),
        b"ctts",
        &[1 << 24, 3, 1, 0, 1, 3, 1, (-3i32) as u32],
    )
}

#[test]
fn decode_and_display_clocks_survive_permutation_and_flush() {
    let mut unsigned = add(movie(SAMPLES, CONFIG), b"ctts", &[0, 3, 1, 3, 1, 6, 1, 0]);
    unsigned = fixture::edits(unsigned, &[(11, 3)], true, 1);
    for (file, shift) in [(reordered(), 0), (unsigned, 3)] {
        let mut decoder = SequenceDecoder::new(&file).unwrap();
        let t = decoder.track();
        assert_eq!(
            t.samples()
                .iter()
                .map(|s| (s.dts, s.decode_duration, s.pts, s.duration))
                .collect::<Vec<_>>(),
            [(0, 3, 0, 3), (3, 3, 6, 5), (6, 5, 3, 3)]
        );
        for (rank, physical) in [0, 2, 1].into_iter().enumerate() {
            assert_eq!(t.output_index(physical), Some(rank));
            assert_eq!(t.sample_in_output_order(rank), Some(physical));
            assert_eq!(t.composition_time(physical), Some(shift + rank as i64 * 3));
            assert_eq!(t.sample_at_pts(rank as u64 * 3 + 2), Some(physical));
        }
        assert_eq!(t.sample_at_pts(10), Some(1));
        assert_eq!(t.sample_at_pts(11), None);
        assert_eq!(t.frame_at_pts(4), Some(1));
        assert_eq!(t.output_index(3), None);
        assert_eq!(t.sample_in_output_order(3), None);
        assert!(!t.frame_ends_edit(1));
        assert!(t.frame_ends_edit(2));
        for (i, sample) in [0, 2, 1].into_iter().enumerate() {
            let f = decoder.next().unwrap().unwrap();
            assert_eq!(
                (f.sample_index, f.pts, f.duration),
                (sample, 3 * i as u64, [3, 3, 5][i])
            );
            assert!(f.image.bytes[..256].iter().all(|&y| y == 32 + i as u8 * 64));
        }
        assert!(decoder.next().is_none());
    }
}

#[test]
fn clipped_b_frame_discards_future_reference_then_restarts() {
    let data = fixture::edits(reordered(), &[(2, 4), (1, -1), (3, 6), (2, 2)], true, 2);
    let mut cur = SequenceDecoder::with_playback(&data, 1, 2)
        .unwrap()
        .into_cursor();
    assert_eq!(cur.track().frame_timing(0).unwrap().sample_end, 3);
    assert_eq!(cur.track().frame_count(), 4);
    assert_eq!(cur.track().frame_at_pts(2), None);
    for base in [0, 8] {
        for (i, (physical, pts, len)) in [(2, 0, 2), (1, 3, 3), (0, 6, 1), (2, 7, 1)]
            .into_iter()
            .enumerate()
        {
            let f = cur.next().unwrap().unwrap();
            assert_eq!(
                (f.index, f.sample_index, f.pts, f.duration),
                (i, physical, base + pts, len)
            );
        }
    }
    assert!(cur.next().is_none());
    assert_eq!(cur.seek_timestamp(9).unwrap().sample_index, 2);
    assert!(cur.seek_timestamp(10).is_err());
    assert_eq!(cur.next().unwrap().unwrap().sample_index, 1);
    assert_eq!(cur.seek_frame(7).unwrap().sample_index, 2);
    assert!(cur.next().is_none());
}

#[test]
fn leading_non_output_sample_is_decoded_but_never_sought() {
    let mut data = add(
        movie(COLOR, COLOR_CONFIG),
        b"ctts",
        &[1 << 24, 2, 1, 1 << 31, 2, 0],
    );
    let mdhd = find(&data, b"mdhd") + 20;
    data[mdhd..mdhd + 4].copy_from_slice(&8u32.to_be_bytes());
    let file = fixture::edits(data, &[(12, 3)], false, 1);
    let mut cur = SequenceDecoder::new(&file).unwrap().into_cursor();
    let t = cur.track();
    assert_eq!(t.composition_time(0), None);
    assert_eq!(t.sample_at_pts(0), Some(1));
    assert_eq!(
        (t.frame_count(), t.duration, t.presentation_duration()),
        (2, 8, 12)
    );
    assert_eq!(cur.seek_timestamp(0).unwrap().sample_index, 1);
    assert_eq!(cur.last_seek_start(), Some(0));
    assert_eq!(cur.next().unwrap().unwrap().sample_index, 2);
    for tick in [8, 11, 12] {
        assert!(cur.seek_timestamp(tick).is_err());
    }
}

#[test]
fn malformed_composition_tables_and_false_output_order_are_rejected() {
    for bad in [
        &[0, 1, 0, 0][..],
        &[0, 1, 2, 0],
        &[0, 1, 4, 0],
        &[0, 2, 3, 0],
        &[2 << 24, 1, 3, 0],
        &[1, 1, 3, 0],
        &[0, 2, 1, 3, 2, 0],
        &[0, 2, 2, 0, 1, 5],
        &[1 << 24, 2, 1, 0, 2, 1 << 31],
        &[1 << 24, 1, 3, 1 << 31],
    ] {
        let data = add(movie(SAMPLES, CONFIG), b"ctts", bad);
        assert!(HeicTrack::parse(&data).is_err(), "{bad:?}");
    }
    for (kind, words) in [
        (b"ctts", &[0, 1, 3, 0][..]),
        (b"cslg", &[0, 3, 0, 3, 0, 11][..]),
        (b"cslg", &[0, 3, (-3i32) as u32, 3, 0, 10][..]),
        (b"cslg", &[1 << 24, 3, 0, 0, 0, 0][..]),
    ] {
        assert!(HeicTrack::parse(&add(reordered(), kind, words)).is_err());
    }
    // A plausible, sorted table cannot override the decoder's POC order.
    let data = movie(SAMPLES, CONFIG);
    let mut d = SequenceDecoder::new(&data).unwrap();
    d.next().unwrap().unwrap();
    assert!(matches!(
        d.next(),
        Some(Err(DecodeError::Invalid("HEVC output sample order")))
    ));
    assert!(d.next().is_none());
}

#[test]
fn unsigned_high_bit_is_a_real_offset_and_cslg_shift_is_not_an_edit() {
    let mut data = add(movie(COLOR, COLOR_CONFIG), b"ctts", &[0, 1, 3, 1 << 31]);
    super::change(&mut data, b"edts", b"free");
    let track = HeicTrack::parse(&data).unwrap();
    assert_eq!(track.composition_time(0), Some(1_i64 << 31));
    assert_eq!(track.frame_at_pts(0), Some(0));
    assert_eq!(track.frame_count(), 3);

    let shifted = add(reordered(), b"cslg", &[0, 3, (-3i32) as u32, 3, 0, 11]);
    let t = HeicTrack::parse(&shifted).unwrap();
    assert_eq!(t.composition_time(2), Some(3));
    assert_eq!(t.frame_timing(1).unwrap().pts, 3);
    assert_eq!(t.presentation_duration(), 11);
}

#[test]
fn early_cut_never_submits_unneeded_trailing_packets() {
    let mut packets = SAMPLES;
    packets[1] = &[0, 0, 0, 255];
    let file = add(
        movie(packets, CONFIG),
        b"ctts",
        &[1 << 24, 3, 1, 0, 1, 3, 1, (-3i32) as u32],
    );
    let first_only = fixture::edits(file.clone(), &[(2, 0)], false, 1);
    let mut decoder = SequenceDecoder::new(&first_only).unwrap();
    assert_eq!(decoder.track().frame_timing(0).unwrap().sample_end, 1);
    assert_eq!(decoder.next().unwrap().unwrap().image.bytes[0], 32);
    assert!(decoder.next().is_none());

    let needs_reference = fixture::edits(file, &[(1, 3)], false, 1);
    let mut decoder = SequenceDecoder::new(&needs_reference).unwrap();
    assert_eq!(decoder.track().frame_timing(0).unwrap().sample_end, 3);
    assert!(decoder.next().unwrap().is_err());
    assert!(decoder.next().is_none());
}
