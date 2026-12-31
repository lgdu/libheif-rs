// SPDX-License-Identifier: LGPL-3.0-or-later
use heif_core::{FragmentStatus::*, FragmentWindow, ItemError, SequenceLimits};

#[path = "sequence/fragments.rs"]
mod fragments;
use fragments::{append, atom, init, patch, words};

fn segment(n: u32) -> Vec<u8> {
    let mut out = vec![];
    append(
        &mut out,
        n,
        (n - 1) * 6,
        &[words(b"trun", &[5, 2, 0, 0x0200_0000])],
        b"xy",
    );
    out
}

fn drain(w: &mut FragmentWindow) -> Vec<(usize, u64, Option<i64>, Vec<u8>)> {
    let mut packets = Vec::new();
    while let Some(p) = w.next_packet() {
        packets.push((p.sample_index, p.dts, p.pts, p.bytes.to_vec()));
    }
    packets
}

#[test]
fn exact_fit_backpressure_and_constant_storage() {
    let mut file = init(false, &[]);
    let prefix = file.len();
    let cap = prefix + segment(1).len();
    for n in 1..=2000 {
        file.extend(segment(n));
    }
    let mut w = FragmentWindow::with_limits(
        cap,
        SequenceLimits {
            max_index_bytes: 512,
            ..Default::default()
        },
    );
    let mut tail = &file[..];
    for i in 0..2000 {
        let used = w.push(tail).unwrap();
        tail = &tail[used..];
        assert_eq!(w.buffered_bytes(), cap);
        assert_eq!(w.status(), Ok(Ready));
        assert_eq!(w.push(tail), Ok(0));
        assert!(w.checkpoint().is_err());
        let a = w.next_packet().unwrap();
        assert_eq!(
            (a.sample_index, a.dts, a.is_sync, a.bytes),
            (i * 2, i as u64 * 6, true, &b"x"[..])
        );
        assert_eq!(w.push(tail), Ok(0));
        let b = w.next_packet().unwrap();
        assert_eq!(
            (b.sample_index, b.pts, b.is_sync, b.bytes),
            (i * 2 + 1, Some(i as i64 * 6 + 3), false, &b"y"[..])
        );
        assert!(w.next_packet().is_none());
        assert_eq!(w.buffered_bytes(), prefix);
        assert_eq!(w.position() as usize, file.len() - tail.len());
    }
    assert!(tail.is_empty());
    assert_eq!(w.finish(), Ok(Finished));
    assert_eq!(w.finish(), Ok(Finished));
    assert!(w.push(b"x").is_err());
    let mut short = FragmentWindow::new(cap - 1);
    assert_eq!(short.push(&file), Err(ItemError::Limit));
    assert_eq!(short.status(), Err(ItemError::Limit));
    assert!(short.next_packet().is_none());
}

#[test]
fn checkpoint_retries_bad_suffix_and_preserves_global_budgets() {
    let first = [init(false, &[]), segment(1)].concat();
    let mut w = FragmentWindow::with_limits(
        first.len(),
        SequenceLimits {
            max_sequence_frames: 4,
            ..Default::default()
        },
    );
    assert!(w.checkpoint().is_err());
    for b in &first {
        assert_eq!(w.push(&[*b]), Ok(1));
    }
    assert_eq!(drain(&mut w).len(), 2);
    let cp = w.checkpoint().unwrap();
    assert_eq!(cp.offset() as usize, first.len());
    assert!(FragmentWindow::new(first.len()).restore(&cp).is_err());
    let second = segment(2);
    let mut bad = second.clone();
    patch(&mut bad, b"mfhd", 1, 1);
    assert!(w.push(&bad).is_err());
    w.restore(&cp).unwrap();
    w.push(&second[..7]).unwrap();
    assert!(w.checkpoint().is_err());
    assert_eq!(w.finish(), Err(ItemError::Truncated));
    w.push(&second[7..]).unwrap();
    let expected = drain(&mut w);
    assert_eq!(expected[0], (2, 6, Some(6), b"x".to_vec()));
    assert_eq!(w.push(&segment(3)), Err(ItemError::Limit));
    for _ in 0..2 {
        w.restore(&cp).unwrap();
        assert_eq!(w.position(), cp.offset());
        w.push(&second).unwrap();
        assert_eq!(drain(&mut w), expected);
        assert_eq!(w.finish(), Ok(Finished));
    }
}

#[test]
fn absolute_offsets_after_compaction_and_split_extended_header() {
    let mut file = [init(false, &[]), segment(1)].concat();
    let mut w = FragmentWindow::new(file.len() + 64);
    let traf = [
        words(b"tfhd", &[0x39, 2, 0, 0, 7, 2, 0x0200_0000]),
        words(b"trun", &[1, 2, (-3i32) as u32]),
    ]
    .concat();
    let mut moof = atom(
        b"moof",
        &[words(b"mfhd", &[0, 2]), atom(b"traf", &traf)].concat(),
    );
    let end = (file.len() + moof.len() + 16 + 3) as u32;
    patch(&mut moof, b"tfhd", 3, end);
    file.extend(moof);
    file.extend(words(b"mdat", &[0, 20]));
    let size = file.len() - 16;
    file[size..size + 4].copy_from_slice(&1u32.to_be_bytes());
    file.extend(b"abcd");
    let mut packets = vec![];
    for b in file {
        assert_eq!(w.push(&[b]), Ok(1));
        packets.extend(drain(&mut w));
    }
    assert_eq!(
        packets[2..],
        [
            (2, 6, Some(6), b"ab".to_vec()),
            (3, 13, Some(13), b"cd".to_vec())
        ]
    );
    assert_eq!(w.finish(), Ok(Finished));
}

#[test]
fn hybrid_initial_samples_and_signed_offsets() {
    let mut file = init(true, &[]);
    append(
        &mut file,
        1,
        11,
        &[words(b"trun", &[0x0100_0801, 2, 0, (-5i32) as u32, 0])],
        b"de",
    );
    let mut w = FragmentWindow::new(file.len());
    let n = w.push(&file).unwrap();
    assert_eq!(n, file.len() - 10);
    let mut packets = drain(&mut w);
    assert!(w.checkpoint().is_err());
    assert_eq!(w.push(&file[n..]), Ok(10));
    packets.extend(drain(&mut w));
    assert_eq!(packets.iter().map(|p| p.3[0]).collect::<Vec<_>>(), b"abcde");
    assert_eq!(packets[3].2, Some(6));
    assert_eq!(w.finish(), Ok(Finished));
}

#[test]
fn open_ended_media_waits_for_eof_and_can_grow() {
    let mut file = [init(false, &[]), segment(1)].concat();
    let n = file.len();
    file[n - 10..n - 6].fill(0);
    let mut w = FragmentWindow::new(n);
    w.push(&file[..n - 1]).unwrap();
    assert_eq!(w.finish(), Err(ItemError::Truncated));
    w.push(&file[n - 1..]).unwrap();
    assert_eq!(w.status(), Ok(NeedMore));
    assert_eq!(w.finish(), Ok(Ready));
    assert_eq!(drain(&mut w).len(), 2);
    assert_eq!(w.status(), Ok(Finished));
}

#[test]
fn oversized_headers_are_rejected_before_payload() {
    let mut w = FragmentWindow::new(256);
    assert_eq!(
        w.push(&[0, 0, 1, 1, b'f', b't', b'y', b'p']),
        Err(ItemError::Limit)
    );
    let mut w = FragmentWindow::new(256);
    assert_eq!(w.push(&[0, 0, 0, 1, b'f', b't', b'y', b'p']), Ok(8));
    assert_eq!(w.push(&257u64.to_be_bytes()), Err(ItemError::Limit));
}

#[test]
fn preroll_alone_does_not_complete_an_undeclared_track() {
    let mut file = init(false, &[]);
    let i = file.windows(4).position(|s| s == b"av01").unwrap();
    file[i..i + 4].copy_from_slice(b"hvc1");
    append(
        &mut file,
        1,
        0,
        &[words(
            b"trun",
            &[0x0100_0805, 1, 0, 0x0200_0000, 0x8000_0000],
        )],
        b"x",
    );
    let mut w = FragmentWindow::new(file.len());
    w.push(&file).unwrap();
    assert_eq!(drain(&mut w)[0].2, None);
    assert_eq!(w.finish(), Err(ItemError::Truncated));
    let mut second = vec![];
    append(
        &mut second,
        2,
        3,
        &[words(b"trun", &[5, 1, 0, 0x0200_0000])],
        b"y",
    );
    w.push(&second).unwrap();
    assert_eq!(drain(&mut w)[0].2, Some(3));
    assert_eq!(w.finish(), Ok(Finished));
}

#[test]
fn display_geometry_does_not_change_decoded_dimensions() {
    let mut file = init(false, &[]);
    patch(&mut file, b"tkhd", 19, (21 << 16) + 21845);
    let at = file.windows(4).position(|b| b == b"colr").unwrap();
    // Replace the existing colour extension by pasp and adjust ancestor sizes.
    let size = u32::from_be_bytes(file[at - 4..at].try_into().unwrap()) as usize;
    let spacing = words(b"pasp", &[4, 3]);
    for name in [
        b"moov", b"trak", b"mdia", b"minf", b"stbl", b"stsd", b"av01",
    ] {
        let i = file.windows(4).position(|b| b == name).unwrap();
        let old = u32::from_be_bytes(file[i - 4..i].try_into().unwrap());
        file[i - 4..i].copy_from_slice(&(old - size as u32 + 16).to_be_bytes());
    }
    file.splice(at - 4..at - 4 + size, spacing);
    let mut w = FragmentWindow::new(file.len());
    w.push(&file).unwrap();
    let tracks = w.tracks().unwrap();
    let t = &tracks[0];
    assert_eq!(t.display_size_16_16, ((21 << 16) + 21845, 16 << 16));
    assert_eq!((t.width, t.height), (16, 16));
    assert_eq!(t.visual_description(1).unwrap().pixel_aspect_ratio, (4, 3));
    for i in [0, 1] {
        let mut invalid = file.clone();
        patch(&mut invalid, b"pasp", i, 0);
        let mut w = FragmentWindow::new(file.len());
        w.push(&invalid).unwrap();
        assert!(w.tracks().unwrap()[0].visual_description(1).is_err());
    }
}

#[test]
fn group_waits_for_media_across_complete_intervening_boxes() {
    let first = [init(false, &[]), segment(1)].concat();
    let free = atom(b"free", &[]);
    let next = segment(2);
    let cap = first.len() + free.len() + next.len();
    for end in [false, true] {
        let mut w = FragmentWindow::new(cap);
        assert_eq!(w.push(&first), Ok(first.len()));
        assert!(w.group_ready());
        assert_eq!(w.extend_group(&free), Ok(free.len()));
        assert_eq!(w.extend_group(&[]), Ok(0));
        assert!(!w.group_ready());
        assert!(w.discard_group().is_err());
        if end {
            assert_eq!(w.finish(), Ok(Ready));
        } else {
            for b in &next {
                assert!(!w.group_ready());
                assert_eq!(w.extend_group(&[*b]), Ok(1));
            }
        }
        assert!(w.group_ready());
        assert_eq!(drain(&mut w).len(), if end { 2 } else { 4 });
        assert_eq!(w.finish(), Ok(Finished));
    }
    let mut w = FragmentWindow::new(cap - 1);
    w.push(&first).unwrap();
    w.extend_group(&free).unwrap();
    assert_eq!(w.extend_group(&next), Err(ItemError::Limit));
    assert!(!w.group_ready());
}

#[test]
fn reopen_packet_halfway_through_second_fragment() {
    use std::io::Cursor;
    let mut file = init(false, &[]);
    let init_end = file.len();
    file.extend(segment(1));
    let second = file.len();
    file.extend(segment(2));
    let third = file.len();
    file.extend(segment(3));
    let checkpoint = {
        let mut w = FragmentWindow::new(init_end + segment(1).len());
        assert_eq!(w.push(&file), Ok(second));
        drain(&mut w);
        assert!(w.packet_checkpoint().is_err());
        w.push(&file[second..]).unwrap();
        assert_eq!(w.next_packet().unwrap().sample_index, 2);
        assert!(!w.group_ready());
        w.packet_checkpoint().unwrap()
    };
    assert_eq!(
        checkpoint.ranges(),
        [0..init_end as u64, second as u64..third as u64]
    );
    assert_eq!(checkpoint.next_sample(), (2, 3));
    assert!(
        checkpoint
            .reopen(&mut Cursor::new(&file[..third - 1]))
            .is_err()
    );
    let mut changed = file.clone();
    patch(&mut changed, b"trex", 3, 4);
    assert!(checkpoint.reopen(&mut Cursor::new(changed)).is_err());
    let mut source = Cursor::new(&file);
    let mut w = checkpoint.reopen(&mut source).unwrap();
    assert_eq!(w.position(), third as u64);
    assert_eq!(source.position(), w.position());
    assert_eq!(w.push(&file[third..]), Ok(0));
    assert_eq!(drain(&mut w), [(3, 9, Some(9), vec![b'y'])]);
    w.push(&file[third..]).unwrap();
    assert_eq!(drain(&mut w).len(), 2);
    assert_eq!(w.finish(), Ok(Finished));
}

#[test]
fn padding_is_only_skipped_at_closed_boundaries() {
    let mut w = FragmentWindow::new(4096);
    let pad = atom(b"skip", &[7; 8]);
    assert!(w.skip_padding(&pad[..8]).is_err());
    let first = init(false, &[]);
    w.push(&first).unwrap();
    assert!(w.skip_padding(&pad).is_err());
    assert!(w.skip_padding(&atom(b"mdat", &[])).is_err());
    assert!(
        w.skip_padding(&[0, 0, 0, 0, b'f', b'r', b'e', b'e'])
            .is_err()
    );
    w.skip_padding(&pad[..8]).unwrap();
    assert_eq!(w.position(), first.len() as u64 + 16);
    w.push(&segment(1)).unwrap();
    assert!(w.skip_padding(&pad[..8]).is_err());
    assert_eq!(drain(&mut w).len(), 2);
    if usize::BITS > 32 {
        let n = (1u64 << 32) + 39;
        let header = [&b"\0\0\0\x01free"[..], &n.to_be_bytes()].concat();
        w.skip_padding(&header).unwrap();
        let pos = w.position();
        assert!(pos > u64::from(u32::MAX));
        let traf = [
            words(b"tfhd", &[1, 2, (pos >> 32) as u32, pos as u32]),
            words(b"tfdt", &[0, 6]),
            words(b"trun", &[5, 2, 0, 0x0200_0000]),
        ]
        .concat();
        let mut second = atom(
            b"moof",
            &[words(b"mfhd", &[0, 2]), atom(b"traf", &traf)].concat(),
        );
        let offset = second.len() as u32 + 8;
        patch(&mut second, b"trun", 2, offset);
        second.extend(atom(b"mdat", b"mn"));
        w.push(&second).unwrap();
        assert_eq!(w.packet_checkpoint().unwrap().ranges()[1].start, pos);
        assert_eq!(drain(&mut w)[1].3, b"n");
    }
    assert_eq!(w.finish(), Ok(Finished));
    assert!(w.skip_padding(&pad[..8]).is_err());
}

#[test]
fn combined_queue_budget_and_paused_suffix() {
    for hybrid in [false, true] {
        let mut bytes = init(hybrid, &[]);
        let previous = bytes.len();
        let mut media = segment(1);
        if hybrid {
            patch(&mut media, b"tfdt", 2, 11);
        }
        bytes.extend(&media);
        let len = bytes.len();
        let open = |budget| FragmentWindow::with_storage_budget(len, budget, Default::default());
        let feed = |w: &mut FragmentWindow, size: usize| -> Result<(), ItemError> {
            let mut at = 0;
            while at < bytes.len() {
                let input = &bytes[at..bytes.len().min(at + size)];
                let n = if w.status()? == Ready {
                    w.extend_group(input)?
                } else {
                    w.push(input)?
                };
                assert!(n != 0);
                at += n;
            }
            Ok(())
        };
        let mut w = open(usize::MAX);
        feed(&mut w, len).unwrap();
        let high = w.storage_bytes();
        assert!(high > len);
        let mut tight = open(high - 1);
        assert_eq!(feed(&mut tight, len), Err(ItemError::Limit));
        assert!(tight.storage_bytes() < high);
        assert!(tight.next_packet().is_none());
        let mut exact = open(high);
        feed(&mut exact, 13).unwrap();
        assert_eq!(exact.storage_bytes(), high);
        for _ in 0..12 {
            assert_eq!(exact.push(&media), Ok(0));
            assert_eq!(exact.storage_bytes(), high);
        }
        let point = exact.packet_checkpoint().unwrap();
        let mut replay = point.reopen(&mut std::io::Cursor::new(&bytes)).unwrap();
        assert!(replay.storage_bytes() <= high);
        assert_eq!(drain(&mut exact), drain(&mut replay));
        assert!(exact.storage_bytes() <= previous);
        let mut small = open(0);
        assert_eq!(small.push(&bytes), Err(ItemError::Limit));
        assert_eq!(small.storage_bytes(), 0);
    }
}
