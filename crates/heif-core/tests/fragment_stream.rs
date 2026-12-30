// SPDX-License-Identifier: LGPL-3.0-or-later
use heif_core::{
    Boxes, FragmentReader, FragmentStatus as Status, ItemError as Error, SequenceConfig,
    SequenceLimits, SequenceMovie, SequencePlays, SequenceWriter,
};

fn file() -> Vec<u8> {
    let mut w =
        SequenceWriter::with_optional_color(48, 36, 1000, SequencePlays::Finite(2), None).unwrap();
    for (i, duration) in [20, 35, 25, 22].into_iter().enumerate() {
        w.push_sample(&[i as u8; 5], duration, i != 1).unwrap();
    }
    let flat = w
        .finish(SequenceConfig::Avif(&[0x81, 0, 12, 0]), None)
        .unwrap();
    SequenceMovie::parse(&flat)
        .unwrap()
        .to_fragmented(40)
        .unwrap()
}

fn ends(data: &[u8], kind: &[u8; 4]) -> Vec<usize> {
    Boxes::new(data)
        .map(Result::unwrap)
        .filter(|b| &b.kind == kind)
        .map(|b| b.payload_offset + b.payload.len())
        .collect()
}

fn take(r: &mut FragmentReader, count: &mut usize) {
    while let Some(packet) = r.next_packet() {
        assert_eq!(packet.sample_index, *count);
        assert_eq!(packet.track_id, 1);
        assert_eq!(packet.description_index, 1);
        assert_eq!(packet.timescale, 1000);
        assert_eq!(packet.bytes, [*count as u8; 5]);
        assert_eq!(packet.fragment, Some([1, 1, 2, 3][*count]));
        assert_eq!(packet.is_sync, *count != 1);
        assert_eq!(packet.dts, [0, 20, 55, 80][*count]);
        assert_eq!(packet.pts, Some(packet.dts as i64));
        assert_eq!(packet.decode_duration, [20, 35, 25, 22][*count]);
        *count += 1;
    }
}

#[test]
fn retry_every_short_prefix_without_replaying_a_packet() {
    let bytes = file();
    let media = ends(&bytes, b"mdat");
    assert_eq!(media.len(), 3);
    for cut in 0..bytes.len() {
        let mut reader = FragmentReader::new(bytes.len());
        let status = reader.push(&bytes[..cut]).unwrap();
        assert_eq!(
            status,
            if cut < media[0] {
                Status::NeedMore
            } else {
                Status::Ready
            }
        );
        let mut count = 0;
        take(&mut reader, &mut count);
        assert_eq!(count, [0, 2, 3][media.partition_point(|&n| n <= cut)]);
        assert_eq!(reader.finish().unwrap_err(), Error::Truncated, "{cut}");
        assert_eq!(reader.push(&bytes[cut..]), Ok(Status::Ready));
        let movie = reader.finish().unwrap();
        assert_eq!(movie.samples(1).unwrap().len(), 4);
        take(&mut reader, &mut count);
        assert_eq!(count, 4);
        assert_eq!(reader.status(), Ok(Status::Finished));
        assert!(reader.finish().is_ok());
        assert!(reader.push(&[1]).is_err());
        assert_eq!(reader.bytes(), bytes);
    }
}

#[test]
fn bytewise_input_extended_header_and_final_open_ended_media() {
    let mut bytes = file();
    let end = ends(&bytes, b"ftyp")[0];
    bytes.splice(
        end..end,
        [0, 0, 0, 1, b'f', b'r', b'e', b'e', 0, 0, 0, 0, 0, 0, 0, 16],
    );
    let last = bytes.windows(4).rposition(|w| w == b"mdat").unwrap();
    bytes[last - 4..last].fill(0);
    let mut r = FragmentReader::new(bytes.len());
    let mut count = 0;
    for b in &bytes[..bytes.len() - 1] {
        r.push(&[*b]).unwrap();
        take(&mut r, &mut count);
    }
    assert_eq!(count, 3);
    assert_eq!(r.finish().unwrap_err(), Error::Truncated);
    assert_eq!(
        r.push(bytes.last_chunk::<1>().unwrap()),
        Ok(Status::NeedMore)
    );
    r.finish().unwrap();
    take(&mut r, &mut count);
    assert_eq!(count, 4);
    assert_eq!(r.status(), Ok(Status::Finished));
}

#[test]
fn complete_invalid_boxes_and_limit_failures_are_terminal() {
    let bytes = file();
    let mut r = FragmentReader::new(bytes.len() - 1);
    assert_eq!(r.push(&bytes), Err(Error::Limit));
    assert_eq!(r.push(&[]), Err(Error::Limit));
    for limits in [
        SequenceLimits {
            max_sequence_frames: 3,
            ..Default::default()
        },
        SequenceLimits {
            max_index_bytes: 1,
            ..Default::default()
        },
    ] {
        let mut r = FragmentReader::with_limits(bytes.len(), limits);
        assert_eq!(r.push(&bytes), Err(Error::Limit));
        assert!(r.next_packet().is_none());
    }
    let mut r = FragmentReader::new(1024);
    assert_eq!(
        r.push(&[0, 0, 0, 1, b'f', b't', b'y', b'p', 0, 0, 0, 0, 0, 1, 0, 0]),
        Err(Error::Limit)
    );
    let mut r = FragmentReader::new(1024);
    assert_eq!(r.push(b"\0\0\0\x07ftyp"), Err(Error::Invalid("box size")));
    let first = ends(&bytes, b"mdat")[0];
    for kind in [b"mfhd", b"tfdt", b"trun"] {
        let mut bad = bytes.clone();
        let p = bad[first..].windows(4).position(|w| w == kind).unwrap() + first;
        match kind {
            b"mfhd" => bad[p + 8..p + 12].copy_from_slice(&1u32.to_be_bytes()),
            b"tfdt" => bad[p + 8..p + 16].fill(0),
            _ => bad[p - 4..p].copy_from_slice(&9u32.to_be_bytes()),
        }
        let mut reader = FragmentReader::new(bad.len());
        reader.push(&bad[..first]).unwrap();
        let err = reader.push(&bad[first..]).unwrap_err();
        assert_ne!(err, Error::Truncated);
        assert_eq!(reader.finish().unwrap_err(), err);
        assert!(reader.next_packet().is_none());
    }
}

#[test]
fn bytes_in_a_nonmedia_box_cannot_satisfy_an_extent() {
    let mut bad = file();
    let m = bad.windows(4).position(|w| w == b"mdat").unwrap();
    bad[m..m + 4].copy_from_slice(b"free");
    let mut reader = FragmentReader::new(bad.len());
    assert!(matches!(reader.push(&bad), Err(Error::Invalid(_))));
    assert!(reader.next_packet().is_none());
}

#[path = "sequence/fragments.rs"]
mod fragments;

#[test]
fn packets_wait_for_all_media_boxes_in_a_fragment() {
    use fragments::{append, atom, init, words};
    let mut data = init(false, &[]);
    let start = data.len();
    append(
        &mut data,
        7,
        0,
        &[
            words(b"trun", &[5, 2, 0, 0x0200_0000]),
            words(b"trun", &[1, 1, 0]),
        ],
        b"ab",
    );
    let second = data.windows(4).rposition(|w| w == b"trun").unwrap() + 12;
    let next = (data.len() + 8 - start) as u32;
    data[second..second + 4].copy_from_slice(&next.to_be_bytes());
    let mut r = FragmentReader::new(2048);
    assert_eq!(r.push(&data), Ok(Status::NeedMore));
    assert_eq!(r.finish().unwrap_err(), Error::Truncated);
    assert!(r.next_packet().is_none());
    assert_eq!(r.push(&atom(b"mdat", b"c")), Ok(Status::Ready));
    for (i, b) in b"abc".iter().enumerate() {
        let packet = r.next_packet().unwrap();
        assert_eq!(packet.fragment, Some(7));
        assert_eq!(packet.bytes, [*b]);
        assert_eq!(packet.dts, 3 * i as u64);
    }
    assert_eq!(r.finish().unwrap().samples(2).unwrap().len(), 3);
}

#[test]
fn reordered_and_hidden_packets_retain_signed_physical_clocks() {
    let mut config = vec![0; 23];
    config[0] = 1;
    config[1] = 1;
    config[16] = 1;
    config[21] = 3;
    config[22] = 3;
    for kind in 32..=34 {
        config.extend([kind | 0x80, 0, 1, 0, 3, kind << 1, 1, 128]);
    }
    let mut w =
        SequenceWriter::with_optional_color(48, 36, 1000, SequencePlays::Finite(1), None).unwrap();
    for i in [0, 1, 4, 3, 2] {
        if i == 1 || i == 3 {
            w.push_non_output_sample(&[i as u8], 7, false).unwrap();
        } else {
            w.push_sample_at(&[i as u8], 10, i == 0, i).unwrap();
        }
    }
    let flat = w.finish(SequenceConfig::Heic(&config), None).unwrap();
    let bytes = SequenceMovie::parse(&flat)
        .unwrap()
        .to_fragmented(10)
        .unwrap();
    let mut r = FragmentReader::new(bytes.len());
    r.push(&bytes).unwrap();
    let expected = SequenceMovie::parse(&flat).unwrap().samples(1).unwrap();
    for s in expected {
        let p = r.next_packet().unwrap();
        assert_eq!(
            (p.bytes, p.dts, p.decode_duration),
            (s.bytes, s.dts, s.decode_duration)
        );
        assert_eq!(p.pts, (s.duration != 0).then_some(s.pts as i64));
    }
    assert_eq!(r.finish().unwrap().duration, 30);
}

#[test]
fn retry_between_fragments_with_only_movie_track_or_edit_timing() {
    use fragments::{append, init, patch, words};

    fn pair(mvhd: u32, mehd: u32, tkhd: u32, edits: &[u32]) -> (Vec<u8>, usize) {
        let mut data = init(false, edits);
        patch(&mut data, b"mvhd", 4, mvhd);
        patch(&mut data, b"tkhd", 5, tkhd);
        if mehd != 0 {
            let box_data = words(b"mehd", &[0, mehd]);
            // mvex is the last child of this fixture's moov.
            for kind in [b"moov", b"mvex"] {
                let start = data.windows(4).position(|w| w == kind).unwrap() - 4;
                let len = (data.len() + box_data.len() - start) as u32;
                data[start..start + 4].copy_from_slice(&len.to_be_bytes());
            }
            data.extend(box_data);
        }
        let run = [words(b"trun", &[5, 1, 0, 0])];
        append(&mut data, 1, 0, &run, b"a");
        let cut = data.len();
        append(&mut data, 2, 3, &run, b"b");
        (data, cut)
    }

    // Each fragment lasts 3/11 s. Only the complete track rounds to
    // 546 movie ticks. mdhd is deliberately left unspecified throughout.
    for (file, cut) in [
        pair(0, 546, 0, &[]),
        pair(546, 0, 0, &[]),
        pair(546, 0, 546, &[]),
        pair(0, 0, 0, &[0, 1, 100, 4, 65536]),
        pair(0, 0, 0, &[0, 1, 200, 2, 65536]),
    ] {
        let complete = SequenceMovie::parse(&file).unwrap();
        let mut reader = FragmentReader::new(file.len());
        reader.push(&file[..cut]).unwrap();
        assert_eq!(reader.next_packet().unwrap().bytes, b"a");
        assert_eq!(reader.finish().unwrap_err(), Error::Truncated);
        assert_eq!(reader.status(), Ok(Status::NeedMore));
        assert_eq!(reader.push(&file[cut..]), Ok(Status::Ready));
        let movie = reader.finish().unwrap();
        assert_eq!(movie.duration, complete.duration);
        assert_eq!(movie.avif_track(2).unwrap().samples().len(), 2);
        assert_eq!(reader.next_packet().unwrap().bytes, b"b");
        assert_eq!(reader.status(), Ok(Status::Finished));
    }

    // Longer input cannot fix incompatible declarations, a duration
    // already exceeded, or a malformed edit following a future interval.
    for (file, _) in [
        pair(546, 600, 0, &[]),
        pair(0, 545, 0, &[]),
        pair(0, 0, 0, &[0, 2, 100, 8, 65536, 0, 2, 65536]),
    ] {
        let mut reader = FragmentReader::new(file.len() + 1024);
        reader.push(&file).unwrap();
        assert!(matches!(reader.finish(), Err(Error::Invalid(_))));
        assert!(matches!(reader.status(), Err(Error::Invalid(_))));
    }
    let (file, _) = pair(0, 700, 0, &[]);
    let mut reader = FragmentReader::new(file.len());
    reader.push(&file).unwrap();
    assert!(matches!(reader.finish(), Err(Error::Invalid(_))));
}

#[test]
fn complete_initial_movie_may_end_before_the_first_moof() {
    use fragments::{atom, init, patch, words};
    let mut file = init(true, &[]);
    let pos = file.windows(4).position(|w| w == b"ctts").unwrap();
    file[pos..pos + 4].copy_from_slice(b"free");
    for (kind, index) in [(b"mdhd", 4), (b"mvhd", 4), (b"tkhd", 5)] {
        patch(&mut file, kind, index, 11);
    }
    file.extend(atom(b"mfra", &words(b"mfro", &[0, 24])));
    let mut reader = FragmentReader::new(file.len());
    assert_eq!(
        reader.push(&file[..file.len() - 1]).unwrap(),
        Status::NeedMore
    );
    assert!(matches!(reader.finish(), Err(Error::Truncated)));
    reader.push(&file[file.len() - 1..]).unwrap();
    assert!(reader.next_packet().is_none());
    let movie = reader.finish().unwrap();
    assert!(!movie.is_fragmented());
    let remuxed = movie.to_fragmented(6).unwrap();
    let packets = SequenceMovie::parse(&remuxed).unwrap().samples(2).unwrap();
    assert_eq!(packets.len(), 3);
    for (i, b) in b"abc".iter().enumerate() {
        assert_eq!(packets[i].bytes, &[*b]);
        let p = reader.next_packet().unwrap();
        assert_eq!(p.fragment, None);
        assert_eq!(p.sample_index, i);
        assert_eq!(p.dts, packets[i].dts);
        assert_eq!(p.bytes, packets[i].bytes);
    }
    reader.finish().unwrap();
    assert_eq!(reader.status().unwrap(), Status::Finished);
    let limits = SequenceLimits {
        max_sequence_frames: 2,
        ..Default::default()
    };
    assert!(matches!(
        SequenceMovie::parse_with_limits(&file, limits),
        Err(Error::Limit)
    ));
    assert!(matches!(
        FragmentReader::with_limits(file.len(), limits).push(&file),
        Err(Error::Limit)
    ));
    let empty = init(false, &[]);
    let mut missing = FragmentReader::new(8192);
    missing.push(&empty).unwrap();
    assert!(matches!(missing.finish(), Err(Error::Truncated)));
    assert!(SequenceMovie::parse(&empty).is_err());
    for (kind, index, n) in [(b"mdhd", 4, 12), (b"trex", 2, 5)] {
        let mut malformed = file.clone();
        patch(&mut malformed, kind, index, n);
        assert!(SequenceMovie::parse(&malformed).is_err());
    }
    patch(&mut file, b"mfro", 1, 44);
    assert!(
        SequenceMovie::parse(&file)
            .unwrap()
            .to_fragmented(6)
            .is_err()
    );
}
