// SPDX-License-Identifier: LGPL-3.0-or-later
//! Compressed callback input must keep the file's physical sample numbers
//! while the decoder sees local descriptions and possibly reordered frames.
use heif_core::{
    Boxes, DecoderRun, ItemError, PacketSource, ReaderPacketIndex, SequenceConfig,
    SequenceDescriptions, SequenceLimits, SequenceMovie, SequencePlays, SequenceWriter,
};
use std::{
    ops::Range,
    sync::{Arc, Mutex},
};

const AV1: SequenceConfig<'_> = SequenceConfig::Avif(&[0x81, 0, 12, 0]);
const MONO: SequenceConfig<'_> = SequenceConfig::Avif(&[0x81, 0, 28, 0]);
const KEY: &[u8] = &[0x0a, 1, 0, 0x32, 1, 0x10];
const INTER: &[u8] = &[0x32, 1, 0x30];

fn writer() -> SequenceWriter {
    SequenceWriter::with_optional_color(48, 36, 1000, SequencePlays::Finite(1), None).unwrap()
}

fn split(file: &[u8]) -> (Arc<Vec<u8>>, Vec<Range<usize>>) {
    let mut head = Vec::new();
    let mut ranges = Vec::new();
    let mut start = 0;
    for b in Boxes::new(file) {
        let b = b.unwrap();
        let end = b.payload_offset + b.payload.len();
        if b.kind == *b"mdat" {
            ranges.push(b.payload_offset..end);
        } else {
            head.extend_from_slice(&file[start..end]);
        }
        start = end;
    }
    (Arc::new(head), ranges)
}

#[derive(Debug)]
struct Source {
    file: Vec<u8>,
    calls: Mutex<Vec<(u32, usize)>>,
}
impl PacketSource for Source {
    fn load(&self, track: u32, index: usize) -> Result<Box<dyn AsRef<[u8]>>, ItemError> {
        self.calls.lock().unwrap().push((track, index));
        let movie = SequenceMovie::parse(&self.file)?;
        Ok(Box::new(
            movie.media_track(track)?.samples()[index].bytes.to_vec(),
        ))
    }
}

#[test]
fn refuse_out_of_bounds_packets_and_over_budget_tables_before_fetch() {
    let mut w = writer();
    for i in 0..6 {
        w.push_sample(KEY, 10 + i, true).unwrap();
    }
    let file = w.finish(AV1, None).unwrap();
    let (head, mut ranges) = split(&file);
    let index = |media: &[Range<usize>], frames, bytes| {
        ReaderPacketIndex::new(
            head.clone(),
            media,
            SequenceLimits {
                max_sequence_frames: frames,
                max_index_bytes: bytes,
            },
        )
    };
    let table = index(&ranges, 6, 0).unwrap();
    assert_eq!(table.count(1).unwrap(), 6);
    assert_eq!(table.packet(1, 5).unwrap().1, 15);
    assert!(table.packet(1, 6).is_err());
    assert!(matches!(index(&ranges, 5, 0), Err(ItemError::Limit)));
    assert!(matches!(index(&ranges, 0, 1), Err(ItemError::Limit)));
    assert!(index(&[ranges[0].clone(), ranges[0].clone()], 0, 0).is_err());
    let last = table.packet(1, 5).unwrap().0.clone();
    ranges.last_mut().unwrap().end = last.end - 1;
    assert!(index(&ranges, 0, 0).is_err());
    assert!(
        table
            .timing_view(&SequenceMovie::parse(&file).unwrap(), 1)
            .is_err()
    );
}

#[test]
fn split_tiles_and_new_descriptions_read_only_the_expected_packets() {
    let mut w = writer();
    let pair = [0x0a, 1, 0, 26, 1, 0x10, 34, 1, 1, 26, 1, 0x10, 34, 1, 2];
    let tail = [34, 1, 3];
    for data in [&pair[..], &tail, KEY, INTER] {
        w.push_sample(data, 10, data != INTER).unwrap();
    }
    let file = w
        .finish_with_descriptions(
            SequenceDescriptions {
                configs: &[AV1, SequenceConfig::Avif(&[0x81, 1, 12, 0])],
                indices: &[1, 1, 2, 2],
            },
            None,
            None,
        )
        .unwrap();
    let (head, ranges) = split(&file);
    let map = ReaderPacketIndex::new(head.clone(), &ranges, Default::default()).unwrap();
    let movie = SequenceMovie::parse(&head).unwrap();
    let input = Arc::new(Source {
        file,
        calls: Mutex::new(Vec::new()),
    });
    let t = map.streaming_track(&movie, 1, input.clone()).unwrap();
    assert!(t.samples().iter().all(|p| p.bytes.is_empty()));
    let DecoderRun::Av1(first) = t.decoder_run(0).unwrap() else {
        panic!()
    };
    let DecoderRun::Av1(next) = t.decoder_run(2).unwrap() else {
        panic!()
    };
    assert!(input.calls.lock().unwrap().is_empty());
    first
        .with_decoder_input(0, true, |config, data| {
            assert!(config.is_empty());
            assert_eq!(data, &pair[..9]);
        })
        .unwrap();
    first
        .with_decoder_input(1, false, |prefix, data| {
            assert_eq!(prefix, &pair[9..]);
            assert_eq!(data, tail);
        })
        .unwrap();
    assert!(first.with_decoder_input(1, true, |_, _| panic!()).is_err());
    assert_eq!(&*next.packet_data(0).unwrap(), KEY);
    assert_eq!(&*next.packet_data(1).unwrap(), INTER);
    assert_eq!(
        *input.calls.lock().unwrap(),
        [(1, 0), (1, 1), (1, 1), (1, 0), (1, 1), (1, 2), (1, 3)]
    );
}

#[test]
fn bind_each_auxiliary_lane_independently() {
    let mut w = writer();
    for _ in 0..3 {
        w.push_sample(KEY, 10, true).unwrap();
        w.push_alpha(KEY, true).unwrap();
        w.push_depth(KEY, true).unwrap();
    }
    let file = w
        .finish_with_descriptions(
            SequenceDescriptions::single(&AV1),
            Some(SequenceDescriptions::single(&MONO)),
            Some(SequenceDescriptions::single(&MONO)),
        )
        .unwrap();
    let (head, ranges) = split(&file);
    let map = ReaderPacketIndex::new(head.clone(), &ranges, Default::default()).unwrap();
    let movie = SequenceMovie::parse(&head).unwrap();
    let input = Arc::new(Source {
        file,
        calls: Mutex::new(Vec::new()),
    });
    let track = map.streaming_track(&movie, 1, input.clone()).unwrap();
    assert_eq!(&*track.depth_track().unwrap().packet_data(1).unwrap(), KEY);
    assert_eq!(&*track.alpha_track().unwrap().packet_data(2).unwrap(), KEY);
    assert_eq!(&*track.packet_data(0).unwrap(), KEY);
    assert_eq!(*input.calls.lock().unwrap(), [(3, 1), (2, 2), (1, 0)]);
}
