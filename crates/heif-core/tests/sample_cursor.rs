// SPDX-License-Identifier: LGPL-3.0-or-later
use heif_core::{MetadataSample, SequenceMovie, SequenceMuxer};

fn file(n: usize) -> Vec<u8> {
    let samples: Vec<_> = (0..n)
        .map(|i| MetadataSample {
            bytes: if i % 2 == 0 { b"ab" } else { b"cd" },
            duration: 1 + (i % 3) as u32,
        })
        .collect();
    let mut mux = SequenceMuxer::metadata_only(1000).unwrap();
    mux.add_uri_track("urn:example:cursor", 1000, &samples)
        .unwrap();
    mux.finish().unwrap()
}

fn column<'a>(data: &'a mut [u8], name: &[u8; 4], offset: usize) -> &'a mut [u8] {
    let start = data.windows(4).position(|s| s == name).unwrap() + offset;
    &mut data[start..]
}

#[test]
fn validated_iterators_outlive_directory_and_exhaust_exactly() {
    let bytes = file(40_001);
    let fragmented = SequenceMovie::parse(&bytes)
        .unwrap()
        .to_fragmented(1000)
        .unwrap();
    for input in [&bytes, &fragmented] {
        let mut it = {
            let movie = SequenceMovie::parse(input).unwrap();
            let id = movie.tracks()[0].id;
            let chunks = movie.sample_chunk_starts(id).unwrap();
            assert_eq!(chunks.first(), Some(&0));
            assert!(chunks.windows(2).all(|p| p[0] < p[1]));
            if std::ptr::eq(input, &fragmented) {
                // A window is 1000 ticks, not 1000 variable-duration packets.
                let mut expected = Vec::new();
                let mut ticks = 0;
                for i in 0..40_001 {
                    if ticks >= expected.len() * 1000 {
                        expected.push(i);
                    }
                    ticks += 1 + i % 3;
                }
                assert_eq!(chunks, expected);
            }
            assert!(movie.sample_chunk_starts(u32::MAX).is_err());
            movie.sample_iter(movie.tracks()[0].id).unwrap()
        };
        let mut pts = 0;
        for i in 0..40_001 {
            assert_eq!(it.len(), 40_001 - i);
            let s = it.next().unwrap();
            assert_eq!(s.bytes, if i % 2 == 0 { b"ab" } else { b"cd" });
            assert_eq!((s.dts, s.pts), (pts, pts));
            assert_eq!(s.duration, 1 + (i % 3) as u32);
            assert!(s.is_sync);
            pts += u64::from(s.duration);
        }
        assert!(it.next().is_none() && it.next().is_none());
    }
}

#[test]
fn malformed_late_sample_never_exposes_first_packet() {
    for (name, pos, word) in [
        (b"stsz", 16 + 3 * 4, 0u32),
        (b"stco", 12 + 3 * 4, 1),
        (b"stts", 16 + 3 * 8, 0),
    ] {
        let mut data = file(4);
        column(&mut data, name, pos)[..4].copy_from_slice(&word.to_be_bytes());
        let m = SequenceMovie::parse(&data).unwrap();
        let id = m.tracks()[0].id;
        assert!(m.sample_iter(id).is_err());
        assert!(m.samples(id).is_err());
    }
}

#[test]
fn reversed_chunk_layout_preserves_decode_order_but_overlap_fails() {
    let mut data = file(4);
    column(&mut data, b"stco", 12)[..8].rotate_left(4);
    {
        let m = SequenceMovie::parse(&data).unwrap();
        let id = m.tracks()[0].id;
        let bytes: Vec<_> = m
            .sample_iter(id)
            .unwrap()
            .flat_map(|s| s.bytes)
            .copied()
            .collect();
        assert_eq!(bytes, b"cdababcd");
    }
    column(&mut data, b"stco", 12).copy_within(0..4, 4);
    let m = SequenceMovie::parse(&data).unwrap();
    assert!(m.sample_iter(m.tracks()[0].id).is_err());
}

#[test]
fn physical_iteration_checks_reordered_timing_before_emitting() {
    use heif_core::{SequenceConfig, SequencePlays, SequenceWriter};
    let mut w =
        SequenceWriter::with_optional_color(16, 16, 1000, SequencePlays::Finite(1), None).unwrap();
    for i in [0, 2, 1] {
        w.push_sample_at(&[i as u8], 30, i == 0, i).unwrap();
    }
    let data = w
        .finish(SequenceConfig::Avif(&[0x81, 0, 12, 0]), None)
        .unwrap();
    let movie = SequenceMovie::parse(&data).unwrap();
    let raw = movie.decode_packets(0).unwrap().collect::<Vec<_>>();
    assert_eq!(
        raw,
        movie
            .samples(0)
            .unwrap()
            .iter()
            .map(|s| (s.bytes, s.decode_duration))
            .collect::<Vec<_>>()
    );
    let mut bad = data;
    // Last packet now duplicates the second packet's presentation time.
    let runs = column(&mut bad, b"ctts", 12);
    let first = u32::from_be_bytes(runs[4..8].try_into().unwrap());
    runs[20..24].copy_from_slice(&first.to_be_bytes());
    let movie = SequenceMovie::parse(&bad).unwrap();
    assert!(movie.samples(0).is_err());
    assert!(movie.decode_packets(0).is_err());
}

#[test]
fn compact_and_wide_order_preserve_interval_edges_and_packet_order() {
    use heif_core::{SequenceConfig, SequencePlays, SequenceWriter};
    // The second packet moves 127 or 128 slots forward in presentation
    // order. Both clocks also cross the 64-bit bitmap word boundary.
    for (n, variable) in [(129, false), (130, false), (129, true)] {
        let mut writer =
            SequenceWriter::with_optional_color(16, 16, 1000, SequencePlays::Finite(1), None)
                .unwrap();
        let duration = |i: usize| 30 + u32::from(variable && i % 2 == 1);
        let order: Vec<_> = [0, n - 1].into_iter().chain(1..n - 1).collect();
        for &i in &order {
            writer
                .push_sample_at(&[i as u8], duration(i), i == 0, i)
                .unwrap();
        }
        let data = writer
            .finish(SequenceConfig::Avif(&[0x81, 0, 12, 0]), None)
            .unwrap();
        let movie = SequenceMovie::parse(&data).unwrap();
        let packets: Vec<_> = movie.decode_packets(0).unwrap().collect();
        let full = movie.samples(0).unwrap();
        let track = movie.visual_track(0).unwrap();
        assert_eq!(packets.len(), n);
        assert_eq!(full.len(), n);
        let mut tick = 0u64;
        for rank in 0..n {
            let physical = order.iter().position(|&i| i == rank).unwrap();
            let delta = duration(rank);
            assert_eq!(packets[physical].0, [rank as u8]);
            assert_eq!(packets[physical].1, full[physical].decode_duration);
            assert_eq!((full[physical].pts, full[physical].duration), (tick, delta));
            assert_eq!(track.sample_in_output_order(rank), Some(physical));
            assert_eq!(track.output_index(physical), Some(rank));
            assert_eq!(track.sample_at_pts(tick), Some(physical));
            tick += u64::from(delta);
            assert_eq!(track.sample_at_pts(tick - 1), Some(physical));
        }
        assert_eq!(track.sample_at_pts(tick), None);
    }
}
