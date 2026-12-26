// SPDX-License-Identifier: LGPL-3.0-or-later
use heif_core::{
    MixedTrack, SequenceConfig, SequenceDescriptions, SequenceEdit, SequenceEditList,
    SequencePlays, SequenceWriter, VisualEntry,
};
use heif_pixels::{ENCODE_COLOR, EncodeMode, Format, PlanarImage, PlanarInfo};
use heif_sequence::SequenceDecoder;

fn plane(width: u32, format: Format, seed: u8) -> PlanarImage {
    let length = PlanarInfo::required_bytes(width, 64, format).unwrap();
    let bytes = (0..length / format.bytes_per_sample())
        .flat_map(|i| {
            let value = (i * 7 + usize::from(seed) * 13) % (1 << format.bit_depth());
            (value as u16)
                .to_le_bytes()
                .into_iter()
                .take(format.bytes_per_sample())
        })
        .collect();
    PlanarImage {
        width,
        height: 64,
        format,
        source_color: ENCODE_COLOR,
        bytes,
    }
}

fn input(k: usize, i: u8) -> [PlanarImage; 3] {
    let (w, c, m) = if k == 0 {
        (64, Format::I420, Format::I400)
    } else {
        (96, Format::I420p10, Format::I400p10)
    };
    [plane(w, c, i), plane(w, m, i + 10), plane(w, m, i + 20)]
}

#[test]
fn reverse_switches_codec_size_and_precision_with_both_auxiliaries() {
    let mut a = heif_avif::SequenceEncoder::new(heif_avif::SequenceEncodingOptions {
        keyframe_interval: 2,
        color: EncodeMode::Lossless,
        ..Default::default()
    })
    .unwrap();
    let mut b = heif_heic::SequenceEncoder::new(heif_heic::SequenceEncodingOptions {
        keyframe_interval: 2,
        color: EncodeMode::Lossless,
        ..Default::default()
    })
    .unwrap();
    for i in 0..6 {
        let [x, y, z] = input(0, i);
        a.push_frame_with_depth(&x, Some(&y), Some(&z), 30).unwrap();
        let [x, y, z] = input(1, i);
        b.push_frame_with_depth(&x, Some(&y), Some(&z), 30).unwrap();
    }
    let sources = [a.finish().unwrap(), b.finish().unwrap()];
    let tracks = sources.each_ref().map(|s| MixedTrack::parse(s).unwrap());
    let groups = tracks
        .each_ref()
        .map(|t| [t, t.alpha_track().unwrap(), t.depth_track().unwrap()]);
    let ids = [1, 1, 2, 2, 1, 1];
    let mut w = SequenceWriter::new(96, 64, 1000, SequencePlays::Finite(1), ENCODE_COLOR).unwrap();
    w.set_premultiplied(true);
    w.set_edits(
        SequenceEditList::new(
            1000,
            &[SequenceEdit::reverse(180, 180, 65536).unwrap()],
            None,
        )
        .unwrap(),
    );
    for (i, &id) in ids.iter().enumerate() {
        let [x, y, z] = groups[id as usize - 1].map(|t| t.samples()[i]);
        w.push_sample(x.bytes, 30, x.is_sync).unwrap();
        w.push_alpha(y.bytes, y.is_sync).unwrap();
        w.push_depth(z.bytes, z.is_sync).unwrap();
    }
    let tables = [0, 1, 2].map(|i| {
        groups.map(|g| {
            let t = g[i];
            let c = match t.sample_entry(0).unwrap() {
                VisualEntry::Av1(e) => SequenceConfig::Avif(e.av1_config),
                VisualEntry::Hevc(e) => SequenceConfig::Heic(e.hevc_config),
                VisualEntry::Jpeg(e) => SequenceConfig::Jpeg(e.jpeg_config),
                VisualEntry::Uncompressed(e) => SequenceConfig::Uncompressed(&e.layout),
            };
            c.with_dimensions(t.width as u16, t.height as u16)
        })
    });
    let [x, y, z] = tables.each_ref().map(|configs| SequenceDescriptions {
        configs,
        indices: &ids,
    });
    let file = w.finish_with_descriptions(x, Some(y), Some(z)).unwrap();
    let mut decoders = vec![SequenceDecoder::new(&file).unwrap()];
    for av1 in heif_avif::available_decoders() {
        for hevc in heif_heic::available_decoders() {
            if av1.backend == heif_core::DecoderBackend::Dav1d
                && hevc.backend == heif_core::DecoderBackend::Libde265
            {
                continue;
            }
            let choice = heif_sequence::DecoderBackends {
                av1: av1.backend,
                hevc: hevc.backend,
            };
            decoders.push(SequenceDecoder::with_backends(&file, 0, 2, 1, choice).unwrap());
        }
    }
    for mut d in decoders {
        let verify = |i: usize, f: heif_sequence::SequenceFrame| {
            let j = 5 - i;
            assert_eq!(
                (f.index, f.sample_index, f.pts, f.duration),
                (i, j, 30 * i as u64, 30)
            );
            assert!(f.premultiplied);
            for (actual, expected) in [f.image, f.alpha.unwrap(), f.depth.unwrap()]
                .into_iter()
                .zip(input(ids[j] as usize - 1, j as u8))
            {
                assert_eq!(
                    (actual.width, actual.height, actual.format),
                    (expected.width, expected.height, expected.format)
                );
                assert!(actual.bytes == expected.bytes);
            }
        };
        for i in 0..6 {
            verify(i, d.next().unwrap().unwrap());
        }
        assert!(d.next().is_none());
        for i in [2, 0, 4, 1, 3, 5] {
            verify(i, d.seek_timestamp((i * 30 + 29) as u64).unwrap());
            assert!(d.seek_frame(6).is_err());
            if i < 5 {
                verify(i + 1, d.next().unwrap().unwrap());
            }
        }
    }
}
