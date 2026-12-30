// SPDX-License-Identifier: LGPL-3.0-or-later
use super::*;
use heif_core::{
    DecoderBackend::*, SequenceConfig, SequenceDescriptions, SequenceWriter, VisualEntry,
};
use heif_pixels::{ENCODE_COLOR, EncodeMode, Format};

fn pixels(n: usize, mask: bool) -> PlanarImage {
    PlanarImage {
        width: 64,
        height: 64,
        source_color: ENCODE_COLOR,
        format: if mask { Format::I400 } else { Format::I420 },
        bytes: (0..if mask { 4096 } else { 6144 })
            .map(|i| (i * 5 + n * 37 + if mask { 79 } else { 0 }) as u8)
            .collect(),
    }
}

fn mixed() -> Vec<u8> {
    let mut av1 = heif_avif::SequenceEncoder::new(heif_avif::SequenceEncodingOptions {
        keyframe_interval: 3,
        color: EncodeMode::Lossless,
        ..Default::default()
    })
    .unwrap();
    let mut hevc = heif_heic::SequenceEncoder::new(heif_heic::SequenceEncodingOptions {
        keyframe_interval: 3,
        color: EncodeMode::Lossless,
        ..Default::default()
    })
    .unwrap();
    for n in 0..9 {
        let (c, a) = (pixels(n, false), pixels(n, true));
        av1.push_frame(&c, Some(&a), 30).unwrap();
        hevc.push_frame(&c, Some(&a), 30).unwrap();
    }
    let inputs = [hevc.finish().unwrap(), av1.finish().unwrap()];
    let tracks = inputs.each_ref().map(|b| MixedTrack::parse(b).unwrap());
    let pairs = tracks.each_ref().map(|t| [t, t.alpha_track().unwrap()]);
    let mut w = SequenceWriter::new(64, 64, 1000, SequencePlays::Finite(2), ENCODE_COLOR).unwrap();
    let ids = [1, 1, 1, 2, 2, 2, 1, 1, 1];
    for (i, id) in ids.iter().enumerate() {
        let [c, a] = pairs[*id as usize - 1].map(|t| t.samples()[i]);
        w.push_sample(c.bytes, 30, c.is_sync).unwrap();
        w.push_alpha(a.bytes, a.is_sync).unwrap();
    }
    let configs = [0, 1].map(|role| {
        pairs.map(|group| match group[role].sample_entry(0).unwrap() {
            VisualEntry::Av1(e) => SequenceConfig::Avif(e.av1_config),
            VisualEntry::Hevc(e) => SequenceConfig::Heic(e.hevc_config),
            _ => unreachable!(),
        })
    });
    let [c, a] = configs.each_ref().map(|configs| SequenceDescriptions {
        configs,
        indices: &ids,
    });
    w.finish_with_descriptions(c, Some(a), None).unwrap()
}

#[test]
fn retry_is_explicit_and_preserves_the_pass_even_after_a_second_failure() {
    let file = mixed();
    let mut d = SequenceDecoder::with_track(&file, 0, 1, 2).unwrap();
    let initial = d.video_backends();
    let verify = |f: SequenceFrame, i: usize| {
        assert_eq!(
            (
                f.play_index as usize,
                f.sample_index,
                f.index,
                f.pts,
                f.duration
            ),
            (i / 9, i % 9, i % 9, i as u64 * 30, 30)
        );
        assert!(f.image.bytes == pixels(i % 9, false).bytes);
        assert!(f.alpha.unwrap().bytes == pixels(i % 9, true).bytes);
    };
    assert!(d.retry_frame().is_err());
    for i in 0..18 {
        if i == 3 || i == 12 {
            // Inject a backend that has become unavailable *after* initial
            // validation. No test-only branch in the playback path.
            d.selection.video.av1 = Libde265;
            assert!(matches!(d.next(), Some(Err(DecodeError::Av1(_)))));
            assert!(d.next().is_none());
            assert!(matches!(d.retry_frame(), Err(DecodeError::Av1(_))));
            assert!(d.seek_frame(99).is_err());
            d.set_video_backends(initial).unwrap();
            verify(d.retry_frame().unwrap(), i);
            assert!(d.retry_frame().is_err());
            continue;
        }
        let before = d.video_backends();
        assert!(
            d.set_video_backends(DecoderBackends {
                av1: Dav1d,
                hevc: Dav1d
            })
            .is_err()
        );
        assert_eq!(d.video_backends(), before);
        #[cfg(all(feature = "libaom-decoder", feature = "ffmpeg"))]
        if i == 4 || i == 13 {
            d.set_video_backends(DecoderBackends {
                av1: Libaom,
                hevc: Ffmpeg,
            })
            .unwrap();
        } else if i == 5 || i == 16 {
            d.set_video_backends(DecoderBackends {
                av1: Ffmpeg,
                hevc: Libde265,
            })
            .unwrap();
        }
        verify(d.next().unwrap().unwrap(), i);
    }
    assert!(d.next().is_none());
    d.selection.video.av1 = Libde265;
    assert!(d.seek_frame(4).is_err());
    d.set_video_backends(initial).unwrap();
    verify(d.seek_timestamp(13 * 30 + 29).unwrap(), 13);
    assert!(d.retry_frame().is_err());
    verify(d.next().unwrap().unwrap(), 14);
}
