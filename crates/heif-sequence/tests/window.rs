// SPDX-License-Identifier: LGPL-3.0-or-later
use heif_core::{FragmentStatus, FragmentWindow, SequenceMovie, VisualEntry};
use heif_pixels::{ENCODE_COLOR, EncodeMode, Format, PlanarImage};
use heif_sequence::SequenceDecoder;

fn picture(n: u8, alpha: bool) -> PlanarImage {
    let mut bytes = vec![n; 64 * 64];
    if !alpha {
        bytes.resize(64 * 64 * 3 / 2, 128);
    }
    PlanarImage {
        bytes,
        width: 64,
        height: 64,
        format: if alpha { Format::I400 } else { Format::I420 },
        source_color: ENCODE_COLOR,
    }
}

fn encode(av1: bool) -> Vec<u8> {
    macro_rules! movie {
        ($codec:ident) => {{
            let mut enc = $codec::SequenceEncoder::new($codec::SequenceEncodingOptions {
                color: EncodeMode::Lossless,
                keyframe_interval: 4,
                ..Default::default()
            })
            .unwrap();
            for i in 0..12 {
                enc.push_frame(
                    &picture(15 * i + 20, false),
                    Some(&picture(233 - 7 * i, true)),
                    40,
                )
                .unwrap();
            }
            enc.finish().unwrap()
        }};
    }
    if av1 {
        movie!(heif_avif)
    } else {
        movie!(heif_heic)
    }
}

#[test]
fn window_restart_and_auxiliary_output() {
    for av1 in [false, true] {
        let file = encode(av1);
        let full = SequenceMovie::parse(&file).unwrap();
        let bytes = full.to_sync_fragmented(160).unwrap();
        let mut window = FragmentWindow::new(bytes.len());
        let mut source = &bytes[..];
        let mut checkpoint = None;
        let mut groups = 0;
        let mut expected = SequenceDecoder::new(&file).unwrap();
        let mut decoded = 0;
        let mut saved = Vec::new();
        while !source.is_empty() {
            let used = window.push(&source[..source.len().min(79)]).unwrap();
            assert_ne!(used, 0);
            source = &source[used..];
            if !window.group_ready() {
                continue;
            }
            let tracks = window.tracks().unwrap();
            assert_eq!(tracks.len(), 2);
            for t in tracks {
                let desc = t.visual_description(1).unwrap();
                assert_eq!(
                    (desc.width, desc.height, desc.pixel_aspect_ratio),
                    (64, 64, (1, 1))
                );
                assert_eq!(matches!(desc.entry, VisualEntry::Av1(_)), av1);
                assert!(t.visual_description(0).is_err());
                assert!(t.visual_description(2).is_err());
            }
            let (base, dec) =
                SequenceDecoder::from_window(&window, 0, 1, Default::default()).unwrap();
            for frame in dec {
                let frame = frame.unwrap();
                let reference = expected.next().unwrap().unwrap();
                assert_eq!(
                    (base + frame.pts, frame.duration),
                    (reference.pts, reference.duration)
                );
                assert_eq!(frame.image.bytes, reference.image.bytes);
                let alpha = frame.alpha.unwrap().bytes;
                assert_eq!(alpha, reference.alpha.unwrap().bytes);
                if groups == 1 {
                    saved.push((frame.image.bytes, alpha));
                }
                decoded += 1;
            }
            window.discard_group().unwrap();
            groups += 1;
            if groups == 1 {
                checkpoint = Some(window.checkpoint().unwrap());
            }
        }
        assert_eq!(decoded, 12);
        assert!(expected.next().is_none());
        assert!(groups >= 2);
        assert_eq!(window.finish().unwrap(), FragmentStatus::Finished);
        let checkpoint = checkpoint.unwrap();
        window.restore(&checkpoint).unwrap();
        window.push(&bytes[checkpoint.offset() as usize..]).unwrap();
        let (_, again) = SequenceDecoder::from_window(&window, 0, 1, Default::default()).unwrap();
        assert_eq!(
            saved,
            again
                .map(|f| {
                    let f = f.unwrap();
                    (f.image.bytes, f.alpha.unwrap().bytes)
                })
                .collect::<Vec<_>>()
        );
        assert!(window.next_packet().is_some());
        assert!(window.visual_group(0).is_err());
        assert!(window.discard_group().is_err());
    }
}

#[test]
fn dependent_fragments_join_only_within_the_budget() {
    let file = encode(true);
    let movie = SequenceMovie::parse(&file).unwrap();
    let data = movie.to_fragmented(40).unwrap();
    let mut window = FragmentWindow::new(data.len());
    let start = window.push(&data).unwrap();
    let mut limited = FragmentWindow::new(start);
    assert_eq!(limited.push(&data).unwrap(), start);
    assert!(limited.extend_group(&data[start..]).is_err());
    let mut pos = start;
    for _ in 0..3 {
        pos += window.extend_group(&data[pos..pos + 1]).unwrap();
        assert!(!window.group_ready());
        pos += window.extend_group(&data[pos..]).unwrap();
        assert!(window.group_ready());
    }
    let (_, dec) = SequenceDecoder::from_window(&window, 0, 1, Default::default()).unwrap();
    let frames = dec.collect::<Result<Vec<_>, _>>().unwrap();
    assert_eq!(frames.len(), 4);
    assert_eq!(frames[3].alpha.as_ref().unwrap().bytes[0], 212);
    window.discard_group().unwrap();
    pos += window.push(&data[pos..]).unwrap();
    window.discard_group().unwrap();
    window.push(&data[pos..]).unwrap();
    assert!(window.visual_group(0).is_err());
}

#[test]
fn restore_entire_gop_then_enter_in_the_middle() {
    use std::io::Cursor;
    for av1 in [false, true] {
        let file = encode(av1);
        let movie = SequenceMovie::parse(&file).unwrap();
        let data = movie.to_fragmented(40).unwrap();
        let frames = SequenceDecoder::new(&file)
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        let mut window = FragmentWindow::new(data.len());
        let mut pos = 0;
        let mut points = Vec::new();
        for i in 0..3 {
            for fragment in 0..4 {
                let n = if fragment == 0 {
                    window.push(&data[pos..])
                } else {
                    window.extend_group(&data[pos..])
                }
                .unwrap();
                assert_ne!(n, 0);
                pos += n;
            }
            let cp = window.visual_checkpoint(0).unwrap();
            assert_eq!(cp.presentation_range(), Some(160 * i..160 * (i + 1)));
            assert_eq!(cp.source_range().unwrap().end, pos as u64);
            assert!(cp.track_id().unwrap() > 0);
            points.push(cp);
            window.discard_group().unwrap();
            assert!(window.checkpoint().unwrap().presentation_range().is_none());
        }
        assert_eq!(pos, data.len());
        window.finish().unwrap();
        for cp in points.iter().rev() {
            let span = cp.source_range().unwrap();
            let mut short = Cursor::new(&data[..span.end as usize - 1]);
            assert!(window.restore_visual(cp, &mut short).is_err());
            assert!(!window.group_ready());
            let mut reader = Cursor::new(&data);
            window.restore_visual(cp, &mut reader).unwrap();
            assert_eq!(reader.position(), span.end);
            let times = cp.presentation_range().unwrap();
            for pts in [times.start - 1, times.end] {
                assert!(
                    SequenceDecoder::from_window_at(&window, 0, pts, 1, Default::default())
                        .is_err()
                );
            }
            for pts in [times.start, times.start + 99, times.end - 1] {
                let (base, decoder) =
                    SequenceDecoder::from_window_at(&window, 0, pts, 1, Default::default())
                        .unwrap();
                assert_eq!(base, times.start);
                let mut count = 0;
                for (i, frame) in decoder.enumerate() {
                    let f = frame.unwrap();
                    let expected = &frames[pts as usize / 40 + i];
                    assert_eq!(
                        (base as u64 + f.pts, f.duration),
                        (expected.pts, expected.duration)
                    );
                    assert_eq!(f.image.bytes, expected.image.bytes);
                    assert_eq!(
                        f.alpha.unwrap().bytes,
                        expected.alpha.as_ref().unwrap().bytes
                    );
                    count += 1;
                }
                assert_eq!(count, 4 - (pts - base) / 40);
            }
        }
        assert!(
            FragmentWindow::new(data.len())
                .restore_visual(&points[0], &mut Cursor::new(&data))
                .is_err()
        );
    }
}
