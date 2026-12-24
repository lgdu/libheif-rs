// SPDX-License-Identifier: LGPL-3.0-or-later
use super::*;
use crate::{PlanarInfo, SequenceDecoder};
use heif_pixels::ENCODE_COLOR;

fn plane(width: u32, height: u32, format: Format, seed: u8) -> PlanarImage {
    let len = PlanarInfo::required_bytes(width, height, format).unwrap();
    let mask = (1u16 << format.bit_depth()) - 1;
    let mut bytes = Vec::with_capacity(len);
    for i in 0..len / format.bytes_per_sample() {
        let sample = ((i * 5 + usize::from(seed) * 7) as u16) & mask;
        bytes.extend_from_slice(&sample.to_le_bytes()[..format.bytes_per_sample()]);
    }
    PlanarImage {
        width,
        height,
        format,
        bytes,
        source_color: ENCODE_COLOR,
    }
}

fn lossless() -> SequenceEncodingOptions {
    SequenceEncodingOptions {
        color: EncodeMode::Lossless,
        ..Default::default()
    }
}

#[test]
fn invalid_settings_and_empty_movie_are_rejected() {
    let o = lossless();
    for bad in [
        SequenceEncodingOptions { timescale: 0, ..o },
        SequenceEncodingOptions {
            plays: SequencePlays::Finite(0),
            ..o
        },
        SequenceEncodingOptions {
            color: EncodeMode::Lossy(101),
            ..o
        },
        SequenceEncodingOptions {
            alpha: EncodeMode::Lossy(101),
            ..o
        },
        SequenceEncodingOptions {
            keyframe_interval: 0,
            ..o
        },
        SequenceEncodingOptions { threads: 0, ..o },
        SequenceEncodingOptions { threads: 65, ..o },
    ] {
        assert!(SequenceEncoder::new(bad).is_err());
    }
    let mut encoder = SequenceEncoder::new(o).unwrap();
    let mut image = plane(64, 64, Format::I420p10, 1);
    assert!(encoder.push_frame(&image, None, 0).is_err());
    image.bytes[1] = 4;
    assert!(encoder.push_frame(&image, None, 1).is_err());
    assert!(encoder.finish().is_err());
}

#[test]
fn layout_rejection_does_not_advance_either_encoder() {
    for (first, other) in [
        (Format::I420, Format::I420p10),
        (Format::I420p10, Format::I420),
    ] {
        let mut e = SequenceEncoder::new(lossless()).unwrap();
        let image = plane(64, 64, first, 7);
        let a = plane(64, 64, Format::I400, 17);
        let submitted = e.push_frame(&image, Some(&a), 3);
        #[cfg(not(heif_av1))]
        if matches!(submitted, Err(EncodeError::UnsupportedBitDepth(10))) {
            continue;
        }
        submitted.unwrap();
        let wrong = plane(64, 64, other, 7);
        assert_eq!(
            e.push_frame(&wrong, Some(&a), 9),
            Err(EncodeError::Invalid("sequence layout change"))
        );
        assert!(e.push_frame(&image, None, 9).is_err());
        assert!(e.push_frame(&image, Some(&image), 9).is_err());
        assert!(
            e.push_frame(&image, Some(&plane(64, 32, Format::I400, 1)), 9)
                .is_err()
        );
        assert!(
            e.push_frame(&image, Some(&plane(64, 64, Format::I400p10, 1)), 9)
                .is_err()
        );
        let mut bad = plane(64, 64, Format::I400, 1);
        bad.bytes.pop();
        assert!(e.push_frame(&image, Some(&bad), 9).is_err());
        let mut image2 = plane(64, 64, first, 11);
        image2.source_color.transfer = 16;
        assert!(e.push_frame(&image2, Some(&a), 9).is_err());
        image2.source_color = ENCODE_COLOR;
        e.push_frame(&image2, Some(&a), 5).unwrap();
        let data = e.finish().unwrap();
        let frames: Vec<_> = SequenceDecoder::new(&data)
            .unwrap()
            .map(Result::unwrap)
            .collect();
        assert_eq!(frames.len(), 2);
        assert_eq!((frames[1].pts, frames[1].duration), (3, 5));
        assert!(frames[1].image.bytes == image2.bytes);
        assert!(frames[1].alpha.as_ref().unwrap().bytes == a.bytes);
    }
}

#[test]
fn native_planes_roundtrip_intra_and_inter() {
    use Format::*;
    for format in [
        I400, I400p10, I400p12, I420, I420p10, I420p12, I422, I422p10, I422p12, I444, I444p10,
        I444p12,
    ] {
        let mut e = SequenceEncoder::new(SequenceEncodingOptions {
            keyframe_interval: 2,
            threads: 2,
            ..lossless()
        })
        .unwrap();
        let frames = [1, 2, 3].map(|i| plane(64, 64, format, i));
        let result = e.push_frame(&frames[0], None, 7);
        #[cfg(not(heif_av1))]
        if matches!(result, Err(EncodeError::UnsupportedBitDepth(_))) {
            continue;
        }
        result.unwrap_or_else(|err| panic!("{format:?}: {err}"));
        e.push_frame(&frames[1], None, 7).unwrap();
        e.push_frame(&frames[2], None, 12).unwrap();
        let bytes = e.finish().unwrap();
        let mut d = SequenceDecoder::new(&bytes).unwrap();
        assert_eq!(d.track().color, Some(ENCODE_COLOR));
        assert_eq!(
            d.track()
                .samples()
                .iter()
                .map(|s| s.is_sync)
                .collect::<Vec<_>>(),
            [true, false, true]
        );
        for image in frames {
            let got = d.next().unwrap().unwrap().image;
            assert_eq!(got.format, format);
            assert!(got.bytes == image.bytes, "{format:?}");
        }
        assert!(d.next().is_none());
    }
}

#[test]
fn independent_frames_with_unequal_depth_alpha_loop() {
    let mut e = SequenceEncoder::new(SequenceEncodingOptions {
        keyframe_interval: 1,
        timescale: 90_000,
        plays: SequencePlays::Infinite,
        ..lossless()
    })
    .unwrap();
    let mut color = plane(64, 64, Format::I420p10, 10);
    color.source_color = Nclx {
        primaries: 9,
        transfer: 16,
        matrix: 9,
        full_range: false,
    };
    let alpha = plane(64, 64, Format::I400, 3);
    let result = e.push_frame(&color, Some(&alpha), 3003);
    #[cfg(not(heif_av1))]
    if matches!(result, Err(EncodeError::UnsupportedBitDepth(10))) {
        return;
    }
    result.unwrap();
    e.push_frame(&color, Some(&alpha), 3004).unwrap();
    let bytes = e.finish().unwrap();
    let mut d = SequenceDecoder::with_playback(&bytes, 2, 2).unwrap();
    assert_eq!(d.track().plays, SequencePlays::Infinite);
    assert_eq!(d.track().timescale, 90_000);
    assert_eq!(d.track().color, Some(color.source_color));
    assert!(d.track().samples().iter().all(|s| s.is_sync));
    assert!(
        d.track()
            .alpha_track()
            .unwrap()
            .samples()
            .iter()
            .all(|s| s.is_sync)
    );
    for pts in [0, 3003, 6007, 9010] {
        let f = d.next().unwrap().unwrap();
        assert_eq!(f.pts, pts);
        assert_eq!(f.image.source_color, color.source_color);
        assert!(f.image.bytes == color.bytes);
        assert!(f.alpha.unwrap().bytes == alpha.bytes);
    }
    assert!(d.next().is_none());
}

#[test]
fn defaults_keep_alpha_and_drain_a_single_frame() {
    let image = plane(64, 64, Format::I420, 0);
    let mask = plane(64, 64, Format::I400, 4);
    for alpha in [None, Some(&mask)] {
        let mut encoder = SequenceEncoder::new(Default::default()).unwrap();
        encoder.push_frame(&image, alpha, 1).unwrap();
        let file = encoder.finish().unwrap();
        let mut decoder = SequenceDecoder::new(&file).unwrap();
        assert_eq!(decoder.track().plays, SequencePlays::Finite(1));
        let frame = decoder.next().unwrap().unwrap();
        assert_eq!(
            frame.alpha.as_ref().map(|a| &a.bytes),
            alpha.map(|a| &a.bytes)
        );
        assert!(decoder.next().is_none());
    }
}

#[cfg(heif_av1)]
#[test]
fn only_confirmed_monochrome_alpha_accepts_provisional_libheif_flags() {
    let mut e = SequenceEncoder::new(lossless()).unwrap();
    let color = plane(65, 63, Format::I420, 8);
    let alpha = plane(65, 63, Format::I400, 9);
    e.push_frame(&color, Some(&alpha), 1).unwrap();
    let mut bytes = e.finish().unwrap();
    let pos = bytes.windows(4).rposition(|p| p == b"av1C").unwrap() + 4;
    bytes[pos..pos + 4].copy_from_slice(&[0x81, 13, 0x12, 0]);
    let frame = SequenceDecoder::new(&bytes)
        .unwrap()
        .next()
        .unwrap()
        .unwrap();
    assert!(frame.image.bytes == color.bytes);
    assert!(frame.alpha.unwrap().bytes == alpha.bytes);
    // Wrong bit depth, unrelated provisional flags or a missing sequence
    // header cannot be inferred from the Alpha reference.
    for flags in [0x52, 0x10, 0x13] {
        bytes[pos + 2] = flags;
        assert!(SequenceDecoder::new(&bytes).is_err());
    }
    bytes[pos + 2] = 0x12;
    let t = heif_core::AvifTrack::parse(&bytes).unwrap();
    let packet = t.alpha_track().unwrap().samples()[0].bytes;
    let offset = packet.as_ptr() as usize - bytes.as_ptr() as usize;
    let len = packet.len();
    bytes[offset..offset + len].fill(0);
    assert!(SequenceDecoder::new(&bytes).is_err());
}

#[cfg(not(heif_av1))]
#[test]
fn hevc_requires_whole_chroma_groups_and_minimum_coding_units() {
    let mut e = SequenceEncoder::new(lossless()).unwrap();
    for (w, h) in [(8, 8), (32, 31), (33, 32)] {
        assert!(
            e.push_frame(&plane(w, h, Format::I420, 2), None, 8)
                .is_err()
        );
    }
    let small = plane(16, 18, Format::I420, 3);
    e.push_frame(&small, None, 1).unwrap();
    let bytes = e.finish().unwrap();
    assert!(
        SequenceDecoder::new(&bytes)
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .image
            .bytes
            == small.bytes
    );
}

#[test]
fn mixed_frame_dimensions_are_recoverable() {
    let mut e = SequenceEncoder::new(lossless()).unwrap();
    let first = plane(128, 64, Format::I420, 1);
    e.push_frame(&first, None, 5).unwrap();
    for (w, h) in [(64, 64), (128, 128), (64, 128)] {
        assert!(
            e.push_frame(&plane(w, h, Format::I420, 2), None, 7)
                .is_err()
        );
    }
    e.push_frame(&first, None, 8).unwrap();
    let data = e.finish().unwrap();
    let decoder = SequenceDecoder::new(&data).unwrap();
    assert_eq!((decoder.frame_count(), decoder.track().duration), (2, 13));
}
