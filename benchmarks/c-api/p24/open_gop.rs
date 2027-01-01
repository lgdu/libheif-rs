// SPDX-License-Identifier: LGPL-3.0-or-later
//! One lane crosses an open CRA while its companion uses closed IDRs.
//! Verify the frame contents on both sides of every cut and at drain.
use super::*;
use heif_core::{CttsVersion, SequenceMovie, SequenceMuxer, VisualHandler};

fn encode(flip: bool, cfr: bool, ctts_version: CttsVersion) -> Result<Vec<u8>> {
    let opts = SequenceEncodingOptions {
        keyframe_interval: 8,
        color: EncodeMode::Lossless,
        ..Default::default()
    };
    let mut a = HevcGopOptions {
        b_frames: 5,
        open_gop: true,
        b_pyramid: true,
        ctts_version,
    };
    let mut b = HevcGopOptions {
        b_frames: 2,
        ctts_version,
        ..Default::default()
    };
    if flip {
        std::mem::swap(&mut a, &mut b);
    }
    let mut enc = SequenceEncoder::with_track_gops(
        opts,
        a,
        b,
        HevcGopOptions {
            ctts_version,
            ..Default::default()
        },
    )?;
    for i in 0..14 {
        enc.push_frame(&image(i, false), Some(&image(i, true)), dt(i, cfr))?;
    }
    let mut mux = SequenceMuxer::new(1000)?;
    enc.finish_into(&mut mux, VisualHandler::Video)?;
    Ok(mux.finish()?)
}

fn dt(i: usize, cfr: bool) -> u32 {
    40 + if cfr { 0 } else { i as u32 % 4 }
}

fn replay(data: &[u8], flip: bool, cfr: bool) -> Result<()> {
    let decoder = SequenceDecoder::new(data)?;
    let main = decoder.track();
    let alpha = main.alpha_track().unwrap();
    let order = |t: &HeicTrack| {
        (0..14)
            .map(|i| t.frame_timing(i).unwrap().sample_index)
            .collect::<Vec<_>>()
    };
    assert_ne!(order(main), order(alpha));
    for (lane, t) in [main, alpha].into_iter().enumerate() {
        let mut cra = false;
        let mut idr = false;
        for s in t.samples().iter().skip(1) {
            let mut bytes = s.bytes;
            while !bytes.is_empty() {
                let n = u32::from_be_bytes(bytes[..4].try_into()?) as usize;
                match (bytes[4] >> 1) & 0x3f {
                    21 => cra = true,
                    19 | 20 => idr = true,
                    _ => {}
                }
                bytes = &bytes[4 + n..];
            }
        }
        assert_eq!(
            (cra, idr),
            (lane == usize::from(flip), lane != usize::from(flip))
        );
    }
    let mut pts = vec![0_u64];
    for i in 0..14 {
        pts.push(pts[i] + u64::from(dt(i, cfr)));
    }
    let verify = |f: heif_heic::SequenceFrame, i: usize| {
        assert_eq!((f.pts, f.duration), (pts[i], dt(i, cfr)));
        assert!(f.image.bytes == image(i, false).bytes);
        assert!(f.alpha.unwrap().bytes == image(i, true).bytes);
    };
    let mut cur = decoder.into_cursor();
    for i in 0..14 {
        verify(cur.next().unwrap()?, i);
    }
    assert!(cur.next().is_none());
    for i in (0..14).rev() {
        verify(cur.seek_frame(i as u64)?, i);
        verify(cur.seek_timestamp(pts[i + 1] - 1)?, i);
        if i == 13 {
            assert!(cur.next().is_none());
        } else {
            verify(cur.next().unwrap()?, i + 1);
        }
    }
    Ok(())
}

pub(super) fn run() -> Result<()> {
    for (version, ctts) in [CttsVersion::V0, CttsVersion::V1].into_iter().enumerate() {
        for flip in [false, true] {
            for cfr in [false, true] {
                let data = encode(flip, cfr, ctts)?;
                let m = SequenceMovie::parse(&data)?;
                for (cut, bytes) in [
                    ("flat", data.clone()),
                    ("duration", m.to_fragmented(125)?),
                    ("sync", m.to_sync_fragmented(125)?),
                    ("joint", m.to_joint_sync_fragmented(125)?),
                ] {
                    replay(&bytes, flip, cfr)?;
                    let name = format!(
                        "open-{version}-{}-{}-{cut}.mp4",
                        u8::from(flip),
                        u8::from(cfr)
                    );
                    fs::write(&name, &bytes)?;
                    println!("{name}");
                }
            }
        }
    }
    Ok(())
}

// P25. Keep the P24 files, including their original signed truns, as controls.
pub(super) fn player() -> Result<()> {
    for v in [0, 1] {
        for flip in [0, 1] {
            for clock in [0, 1] {
                let mut previous = None;
                for cut in ["flat", "duration", "sync", "joint"] {
                    let file = fs::read(format!("open-{v}-{flip}-{clock}-{cut}.mp4"))?;
                    let input = SequenceMovie::parse(&file)?;
                    let bytes = input.to_player_fragmented(125)?;
                    let mut stream = Vec::new();
                    input.write_player_fragmented(125, &mut stream)?;
                    assert!(stream == bytes);
                    let output = SequenceMovie::parse(&bytes)?;
                    assert!(output.to_player_fragmented(125)? == bytes);
                    for lane in [1, 2] {
                        let a = input.samples(lane)?;
                        let b = output.samples(lane)?;
                        assert_eq!((a.len(), b.len()), (14, 14));
                        for (x, y) in a.iter().zip(b) {
                            assert_eq!((x.dts, x.pts, x.duration), (y.dts, y.pts, y.duration));
                            assert_eq!(
                                (x.decode_duration, x.is_sync),
                                (y.decode_duration, y.is_sync)
                            );
                            assert_eq!(x.description_index, y.description_index);
                            assert!(x.bytes == y.bytes);
                        }
                    }
                    replay(&bytes, flip == 1, clock == 1)?;
                    let name = format!("open-0-{flip}-{clock}-v{v}_{cut}.mp4");
                    fs::write(&name, &bytes)?;
                    if let Some(prev) = previous {
                        assert!(prev == bytes);
                    }
                    previous = Some(bytes);
                    println!("{name}");
                }
            }
        }
    }
    Ok(())
}
