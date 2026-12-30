// SPDX-License-Identifier: LGPL-3.0-or-later
//! Exercise external, not re-encoded, video and audio samples.
use heif_core::{Boxes, FragmentReader, PlayerExportOptions, SequenceMovie, VisualHandler};
use heif_sequence::{SequenceDecoder, SequenceFrame};
use std::{
    fs,
    io::{self, Write},
    path::Path,
};
type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

fn equal(a: &SequenceFrame, b: &SequenceFrame) {
    assert_eq!(
        (a.index, a.sample_index, a.pts, a.duration),
        (b.index, b.sample_index, b.pts, b.duration)
    );
    assert_eq!(
        (a.image.width, a.image.height, a.image.format),
        (b.image.width, b.image.height, b.image.format)
    );
    assert!(a.image.bytes == b.image.bytes);
}
fn replay(data: &[u8], movie: &SequenceMovie<'_>) -> Result<usize> {
    let mut reader = FragmentReader::new(data.len());
    let samples = movie
        .tracks()
        .iter()
        .map(|t| Ok((t.id, movie.samples(t.id)?)))
        .collect::<Result<Vec<_>>>()?;
    let mut counts = vec![0; samples.len()];
    let mut n = 0;
    // Split every form of box and NAL header, and pause after each payload.
    for size in [1, 2, 31, 7, 4093, 53, 8192].into_iter().cycle() {
        let eof = n == data.len();
        if eof {
            assert_eq!(reader.finish()?.duration, movie.duration);
        } else {
            let end = (n + size).min(data.len());
            reader.push(&data[n..end])?;
            n = end;
        }
        while let Some(p) = reader.next_packet() {
            let j = samples.iter().position(|s| s.0 == p.track_id).unwrap();
            let expected = &samples[j].1[counts[j]];
            assert_eq!(counts[j], p.sample_index);
            assert_eq!(
                (
                    expected.description_index,
                    expected.dts,
                    expected.decode_duration,
                    expected.is_sync
                ),
                (p.description_index, p.dts, p.decode_duration, p.is_sync)
            );
            assert!(expected.bytes == p.bytes);
            counts[j] += 1;
        }
        if eof {
            break;
        }
    }
    for (j, (_, track)) in samples.iter().enumerate() {
        assert_eq!(counts[j], track.len())
    }
    Ok(counts.iter().sum())
}

fn run(data: &[u8], output: &Path) -> Result<()> {
    let m = SequenceMovie::parse(data)?;
    let video = m.tracks().iter().find(|t| &t.handler == b"vide").unwrap();
    let id = video.id;
    let mut sink = io::BufWriter::new(io::stdout().lock());
    let mut count = 0;
    for (i, t) in m.tracks().iter().enumerate() {
        for s in m.samples(t.id)? {
            writeln!(
                sink,
                "packet {i} {} {} {} {} {} {} {} {}",
                t.timescale,
                s.description_index,
                s.dts,
                s.pts,
                s.decode_duration,
                s.duration,
                u8::from(s.is_sync),
                s.bytes.len()
            )?;
            sink.write_all(s.bytes)?;
            count += 1;
        }
    }
    let extended = Boxes::new(data)
        .map(|b| b.unwrap())
        .find(|b| &b.kind == b"moov")
        .is_some_and(|b| Boxes::new(b.payload).any(|c| c.is_ok_and(|c| &c.kind == b"mvex")));
    if extended {
        assert_eq!(replay(data, &m)?, count);
    }
    let mut seq = SequenceDecoder::with_track(data, id, 1, 1)?;
    let scale = seq.timescale();
    let total = seq.track().frame_count();
    let mut parallel = SequenceDecoder::with_track(data, id, 4, 1)?;
    let mut targets = Vec::new();
    for index in 0..total {
        let frame = seq.next().unwrap()?;
        equal(&frame, &parallel.next().unwrap()?);
        let p = &frame.image;
        writeln!(
            sink,
            "frame {scale} {} {} {} {} {} {} {}",
            frame.sample_index,
            frame.pts,
            frame.duration,
            p.width,
            p.height,
            p.format.bit_depth(),
            p.bytes.len()
        )?;
        sink.write_all(&p.bytes)?;
        if [0, 1, total / 2, 3 * total / 4, total - 1].contains(&index) {
            targets.push(frame);
        }
    }
    assert!(seq.next().is_none() && parallel.next().is_none());
    for f in targets.iter().rev() {
        for d in [&mut seq, &mut parallel] {
            equal(f, &d.seek_frame(f.index as u64)?);
            equal(f, &d.seek_timestamp(f.pts)?);
            equal(f, &d.seek_timestamp(f.pts + u64::from(f.duration) - 1)?);
        }
    }
    writeln!(sink, "verified {count} {total} {}", targets.len() * 6)?;
    sink.flush()?;
    if output != Path::new("-") {
        let options = PlayerExportOptions {
            handler: VisualHandler::Video,
            allow_edits: true,
            ..Default::default()
        };
        let out = match &video.descriptions()[0].kind {
            b"av01" => m.avif_track(id)?.export_for_player(options)?,
            _ => m.heic_track(id)?.export_for_player(options)?,
        };
        fs::write(output.join("player.mp4"), out.bytes)?;
        let slice = (m.timescale / 5).max(1);
        for (name, frag) in [
            ("time", m.to_fragmented(u64::from(slice))?),
            ("sync", m.to_sync_fragmented(u64::from(slice))?),
        ] {
            let fm = SequenceMovie::parse(&frag)?;
            assert_eq!(replay(&frag, &fm)?, count);
            for track in m.tracks() {
                let original = m.samples(track.id)?;
                let remux = fm.samples(track.id)?;
                assert_eq!(original.len(), remux.len());
                for (s, r) in original.iter().zip(remux) {
                    assert_eq!(
                        (
                            s.dts,
                            s.pts,
                            s.decode_duration,
                            s.is_sync,
                            s.description_index
                        ),
                        (
                            r.dts,
                            r.pts,
                            r.decode_duration,
                            r.is_sync,
                            r.description_index
                        )
                    );
                    assert!(s.bytes == r.bytes);
                }
            }
            if video.descriptions().len() > 1 {
                let mut switched = SequenceDecoder::with_track(&frag, id, 1, 1)?;
                for i in 0..total {
                    equal(&seq.seek_frame(i as u64)?, &switched.next().unwrap()?);
                }
                assert!(switched.next().is_none());
            }
            fs::write(output.join(format!("{name}.mp4")), frag)?;
        }
    }
    Ok(())
}

fn main() -> Result<()> {
    let args = std::env::args_os().collect::<Vec<_>>();
    run(&fs::read(&args[1])?, Path::new(&args[2]))
}
