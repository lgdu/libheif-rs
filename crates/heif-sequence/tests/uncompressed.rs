// SPDX-License-Identifier: LGPL-3.0-or-later
use heif_core::{
    MixedTrack, SequenceConfig, SequenceDescriptions, SequencePlays, SequenceWriter,
    UncompressedTrack, VisualEntry,
    uncompressed::{Layout, Sampling, SequenceEncoder},
};
use heif_pixels::{ENCODE_COLOR, EncodeMode, Format, PlanarImage};
use heif_sequence::SequenceDecoder;

#[test]
fn compressed_to_raw_and_back_across_two_passes() {
    let src = PlanarImage {
        width: 64,
        height: 64,
        format: Format::I420,
        source_color: ENCODE_COLOR,
        bytes: (0..6144).map(|n| (n * 37) as u8).collect(),
    };
    let mut a = heif_avif::SequenceEncoder::new(heif_avif::SequenceEncodingOptions {
        color: EncodeMode::Lossless,
        ..Default::default()
    })
    .unwrap();
    a.push_frame(&src, None, 10).unwrap();
    let mut b = heif_heic::SequenceEncoder::new(heif_heic::SequenceEncodingOptions {
        color: EncodeMode::Lossless,
        ..Default::default()
    })
    .unwrap();
    b.push_frame(&src, None, 10).unwrap();
    let sources = [a.finish().unwrap(), b.finish().unwrap()];
    let tracks = sources.each_ref().map(|s| MixedTrack::parse(s).unwrap());
    let l = Layout::yuv(10, Sampling::Yuv422);
    let mut wide = l.blank(48, 32).unwrap();
    for (n, plane) in wide.planes.iter_mut().enumerate() {
        for (i, word) in plane.chunks_exact_mut(2).enumerate() {
            word.copy_from_slice(&(((i + 97 * n) % 1024) as u16).to_le_bytes())
        }
    }
    let wire = wide.encode_packet().unwrap();
    let mut w = SequenceWriter::new(64, 64, 1000, SequencePlays::Finite(2), ENCODE_COLOR).unwrap();
    let ids = [1, 3, 2, 3, 1];
    for &id in &ids {
        let bytes = if id == 3 {
            &wire[..]
        } else {
            tracks[id as usize - 1].samples()[0].bytes
        };
        w.push_sample(bytes, 10, true).unwrap();
    }
    let [av1, hevc] = tracks
        .each_ref()
        .map(|track| match track.sample_entry(0).unwrap() {
            VisualEntry::Av1(e) => SequenceConfig::Avif(e.av1_config),
            VisualEntry::Hevc(e) => SequenceConfig::Heic(e.hevc_config),
            _ => unreachable!(),
        });
    let file = w
        .finish_with_descriptions(
            SequenceDescriptions {
                configs: &[av1, hevc, SequenceConfig::UncompressedSized(&l, 48, 32)],
                indices: &ids,
            },
            None,
            None,
        )
        .unwrap();
    assert!(UncompressedTrack::parse(&file).is_err());
    let mut d = SequenceDecoder::with_track(&file, 0, 1, 2).unwrap();
    let verify = |i: usize, f: heif_sequence::SequenceFrame| {
        assert_eq!(
            (f.sample_index, f.pts, f.duration),
            (i % 5, (10 * i) as u64, 10)
        );
        if ids[i % 5] == 3 {
            assert_eq!(f.image.format, Format::I422p10);
            assert_eq!(f.image.bytes, wide.planes.concat());
        } else {
            assert_eq!(f.image.format, Format::I420);
            assert_eq!(f.image.bytes, src.bytes);
        }
    };
    for i in 0..10 {
        verify(i, d.next().unwrap().unwrap())
    }
    assert!(d.next().is_none());
    for i in (0..10).rev() {
        verify(i, d.seek_frame(i as u64).unwrap());
        verify(i, d.seek_timestamp((10 * i + 9) as u64).unwrap());
    }
}

#[test]
fn native_access_keeps_extra_channels_and_precision() {
    for l in [Layout::rgb(8, true), Layout::rgb(16, false)] {
        let mut w =
            SequenceEncoder::new(6, 2, 30, SequencePlays::Finite(1), l.clone(), None).unwrap();
        let mut img = l.blank(6, 2).unwrap();
        img.planes.last_mut().unwrap().fill(0xb3);
        w.push_frame(&img, 1).unwrap();
        let bytes = w.finish().unwrap();
        assert_eq!(
            UncompressedTrack::parse(&bytes)
                .unwrap()
                .decode_sample(0)
                .unwrap(),
            img
        );
        assert!(
            SequenceDecoder::new(&bytes)
                .unwrap()
                .next()
                .unwrap()
                .is_err()
        );
    }
}
