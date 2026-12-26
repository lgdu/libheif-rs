// SPDX-License-Identifier: LGPL-3.0-or-later
//! Shared AVC and VVC interop fixtures. Only used by the comparison workers.
use super::Result;
use heif_core::{DecoderBackend, SequencePlays};
use heif_pixels::{ENCODE_COLOR, Format::I420, PlanarImage, PlanarInfo};
use heif_sequence::SequenceDecoder;
use std::{
    fs::{self, File},
    io::Write,
};

pub fn dump(out: &mut File, img: &PlanarImage, dt: u32) -> Result<()> {
    for n in [
        img.width,
        img.height,
        img.format.chroma_id().into(),
        img.format.bit_depth().into(),
        dt,
    ] {
        out.write_all(&n.to_le_bytes())?;
    }
    out.write_all(&img.bytes)?;
    Ok(())
}

// A second description between two dependent runs forces a full drain on both
// boundaries. Preserve presentation indices as well as coded sample order.
pub fn join(data: &[u8], other: &[u8]) -> Result<Vec<u8>> {
    use heif_core::{
        MixedTrack, SequenceConfig, SequenceDescriptions, SequenceWriter, VisualEntry,
    };
    let a = MixedTrack::parse(data)?;
    let b = MixedTrack::parse(other)?;
    let configs = [&a, &b].map(|t| {
        let config = match t.sample_entry(0).unwrap() {
            VisualEntry::Vvc(e) => SequenceConfig::Vvc(e.vvc_config),
            VisualEntry::Avc(e) => SequenceConfig::Avc(e.avc_config),
            VisualEntry::Hevc(e) => SequenceConfig::Heic(e.hevc_config),
            _ => panic!("unexpected source"),
        };
        config.with_dimensions(t.width as u16, t.height as u16)
    });
    let mut writer = SequenceWriter::new(
        a.width.max(b.width) as u16,
        a.height.max(b.height) as u16,
        1000,
        SequencePlays::Finite(2),
        ENCODE_COLOR,
    )?;
    let mut ids = vec![];
    for (id, t) in [(1, &a), (2, &b), (1, &a)] {
        let start = ids.len();
        for (i, s) in t.samples().iter().enumerate() {
            writer.push_sample_at(
                s.bytes,
                s.duration,
                s.is_sync,
                start + t.output_index(i).unwrap(),
            )?;
            ids.push(id);
        }
    }
    Ok(writer.finish_with_descriptions(
        SequenceDescriptions {
            configs: &configs,
            indices: &ids,
        },
        None,
        None,
    )?)
}

pub fn decode_mixed(
    a: &[String],
    decoder: DecoderBackend,
    set: fn(&mut SequenceDecoder<'_>, DecoderBackend) -> Result<()>,
) -> Result<()> {
    use heif_sequence::DecoderBackends;
    let file = fs::read(&a[4])?;
    let mut d = SequenceDecoder::with_backends(
        &file,
        0,
        1,
        2,
        DecoderBackends {
            hevc: DecoderBackend::Ffmpeg,
            ..Default::default()
        },
    )?;
    set(&mut d, decoder)?;
    let frames = d.by_ref().collect::<std::result::Result<Vec<_>, _>>()?;
    assert!(!frames.is_empty() && d.track().description_count() == 2);
    let mut out = File::create(&a[5])?;
    for f in &frames {
        dump(&mut out, &f.image, f.duration)?;
    }
    for (i, f) in frames.iter().enumerate().rev() {
        for g in [
            d.seek_frame(i as u64)?,
            d.seek_timestamp(f.pts + u64::from(f.duration) - 1)?,
        ] {
            assert_eq!(
                (g.sample_index, g.pts, g.duration, g.image.format),
                (f.sample_index, f.pts, f.duration, f.image.format)
            );
            assert!(g.image.bytes == f.image.bytes);
        }
    }
    if decoder != DecoderBackend::Ffmpeg {
        // Start at frame 0, switch between compatible backends with packets pending.
        d.seek_frame(0)?;
        for (i, f) in frames.iter().enumerate().skip(1) {
            if i < 4 {
                set(
                    &mut d,
                    if i % 2 == 0 {
                        decoder
                    } else {
                        DecoderBackend::Ffmpeg
                    },
                )?;
            }
            let g = d.next().ok_or("early EOF")??;
            assert_eq!((f.pts, f.duration), (g.pts, g.duration));
            assert!(g.image.bytes == f.image.bytes);
        }
        assert!(d.next().is_none());
    }
    Ok(())
}

pub fn hevc(w: u32) -> Result<()> {
    let raw = fs::read("raw")?;
    let mut e = heif_heic::SequenceEncoder::new(heif_heic::SequenceEncodingOptions {
        color: heif_pixels::EncodeMode::Lossless,
        ..Default::default()
    })?;
    let n = PlanarInfo::required_bytes(w, 64, I420).ok_or("hevc layout")?;
    for (frame, dt) in raw.chunks_exact(n).zip([100, 250, 400]) {
        e.push_frame_with_depth(
            &PlanarImage {
                width: w,
                height: 64,
                format: I420,
                source_color: ENCODE_COLOR,
                bytes: frame.to_vec(),
            },
            None,
            None,
            dt,
        )?;
    }
    fs::write("hevc", e.finish()?)?;
    Ok(())
}
