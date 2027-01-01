// SPDX-License-Identifier: LGPL-3.0-or-later
//! Encode real x265 access units with different B pyramids. Export the
//! independently observed display numbers to the public v4 replay plugin.
use heif_core::{HeicTrack, SequencePlays};
use heif_heic::{HevcGopOptions, SequenceDecoder, SequenceEncoder, SequenceEncodingOptions};
use heif_pixels::{ENCODE_COLOR, EncodeMode, Format, PlanarImage};
use std::fs;
type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

fn image(i: usize, mask: bool) -> PlanarImage {
    let mut bytes = vec![];
    for y in 0..64 {
        for x in 0..64 {
            bytes.push(if mask {
                (x + 2 * y + 16 * i) as u8
            } else {
                (18 + (x * 5 + y * 9 + 20 * i) % 215) as u8
            });
        }
    }
    if !mask {
        bytes.extend([97 + i as u8; 1024]);
        bytes.extend([163 - i as u8; 1024]);
    }
    PlanarImage {
        width: 64,
        height: 64,
        format: if mask { Format::I400 } else { Format::I420 },
        bytes,
        source_color: ENCODE_COLOR,
    }
}

fn packets(t: &HeicTrack<'_>, path: &str) -> Result<Vec<u8>> {
    let entry = t.sample_entry(0).unwrap();
    assert_eq!(entry.nal_length_size, 4);
    let mut order = vec![255; 14];
    for i in 0..14 {
        let k = t.frame_timing(i).unwrap().sample_index;
        order[k] = i as u8;
    }
    assert_ne!(order, (0..14).collect::<Vec<_>>());
    let mut out = vec![];
    for (i, s) in t.samples().iter().enumerate() {
        assert_eq!(s.is_sync, i == 0);
        let mut units = vec![];
        if i == 0 {
            units.extend_from_slice(entry.config_nals());
        }
        let mut bytes = s.bytes;
        while !bytes.is_empty() {
            let n = u32::from_be_bytes(bytes[..4].try_into()?) as usize;
            units.push(&bytes[4..4 + n]);
            bytes = &bytes[4 + n..];
        }
        out.push(u8::try_from(units.len())?);
        for nal in units {
            out.extend(u16::try_from(nal.len())?.to_be_bytes());
            out.extend(nal);
            out.push(order[i]);
        }
    }
    fs::write(path, out)?;
    Ok(order)
}

#[path = "../p24/open_gop.rs"]
mod open_gop;

fn main() -> Result<()> {
    if std::env::args().nth(1).as_deref() == Some("--player") {
        return open_gop::player();
    }
    if std::env::args().nth(1).as_deref() == Some("--open") {
        return open_gop::run();
    }
    for flip in [false, true] {
        for cfr in [false, true] {
            let key = format!("joint-{}-{}", u8::from(flip), u8::from(cfr));
            let opts = SequenceEncodingOptions {
                keyframe_interval: 24,
                color: EncodeMode::Lossless,
                plays: SequencePlays::Finite(2),
                ..Default::default()
            };
            let mut a = HevcGopOptions {
                b_frames: 5,
                b_pyramid: true,
                ..Default::default()
            };
            let mut b = HevcGopOptions {
                b_frames: 2,
                ..Default::default()
            };
            if flip {
                std::mem::swap(&mut a, &mut b);
            }
            let mut enc = SequenceEncoder::with_track_gops(opts, a, b, Default::default())?;
            let duration = |i: usize| if cfr { 40 } else { 40 + (i as u32 % 4) };
            for i in 0..14 {
                enc.push_frame(&image(i, false), Some(&image(i, true)), duration(i))?;
            }
            let movie = enc.finish()?;
            fs::write(format!("{key}.heics"), &movie)?;
            let t = HeicTrack::parse(&movie)?;
            let color = packets(&t, &format!("{key}.color"))?;
            let alpha = packets(t.alpha_track().unwrap(), &format!("{key}.alpha"))?;
            assert_ne!(color, alpha);
            let mut dec = SequenceDecoder::with_playback(&movie, 1, 2)?.into_cursor();
            for i in (0..14).cycle().take(28) {
                let f = dec.next().unwrap()?;
                assert_eq!(f.duration, duration(i));
                assert!(f.image.bytes == image(i, false).bytes);
                assert!(f.alpha.unwrap().bytes == image(i, true).bytes);
            }
            assert!(dec.next().is_none());
            let ids = |v: Vec<u8>| {
                v.into_iter()
                    .map(|i| i.to_string())
                    .collect::<Vec<_>>()
                    .join(".")
            };
            println!("{key},{},{}", ids(color), ids(alpha));
        }
    }
    Ok(())
}
