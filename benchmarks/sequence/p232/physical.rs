// SPDX-License-Identifier: LGPL-3.0-or-later
//! Open a fresh reader partway through the second group. Keep no live
//! reader across the restart. The media can only be read in the two
//! requested ranges. Compare packet identities with an independent index.
use heif_core::{
    Boxes, FragmentStatus, FragmentWindow, MetadataSample, SequenceMovie, SequenceMuxer,
};
use std::{
    env, fs,
    io::{self, Cursor, Write},
};
type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

fn packets(file: &[u8], sensor: bool) -> Result<()> {
    let movie = SequenceMovie::parse(file)?;
    let mut out = io::BufWriter::new(io::stdout().lock());
    for (i, t) in movie.tracks().iter().enumerate() {
        if sensor && t.id == 5 {
            assert_eq!(&t.entry(1).unwrap().kind, b"fdsc");
            let records = movie.untimed_metadata(5)?;
            assert!(movie.samples(5).is_err());
            for (r, delta) in records {
                assert_eq!(delta, 0);
                writeln!(out, "packet {i} {} 1 0 0 0 0 1 {}", t.timescale, r.len())?;
                out.write_all(r)?;
            }
            continue;
        }
        for s in movie.samples(t.id)? {
            writeln!(
                out,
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
            out.write_all(s.bytes)?;
        }
    }
    if sensor {
        // These controls must not select external media or manufacture a
        // metadata clock. Only the immutable camera originals reach libheif.
        let locate = |kind: &[u8]| file.windows(kind.len()).rposition(|v| v == kind).unwrap();
        let mut edited = file.to_vec();
        let alias = locate(b"alis") + 7;
        edited[alias] = 0;
        assert!(SequenceMovie::parse(&edited)?.untimed_metadata(5).is_err());
        edited[alias] = 1;
        let time = locate(b"stts") + 19;
        edited[time] = 1;
        assert!(SequenceMovie::parse(&edited)?.untimed_metadata(5).is_err());
        edited[time] = 0;
        let entry = locate(b"gpmd");
        edited[entry..entry + 4].copy_from_slice(b"xxxx");
        assert!(SequenceMovie::parse(&edited).is_err());
        edited[entry..entry + 4].copy_from_slice(b"gpmd");
        let duration = locate(b"mvhd") + 19;
        edited[duration] ^= 1;
        assert!(SequenceMovie::parse(&edited).is_err());
        let t = movie.track(4).unwrap();
        assert_eq!(&t.entry(1).unwrap().kind, b"gpmd");
        assert!(movie.untimed_metadata(4).is_err());
        let samples = movie
            .samples(4)?
            .into_iter()
            .map(|p| MetadataSample {
                bytes: p.bytes,
                duration: p.decode_duration,
            })
            .collect::<Vec<_>>();
        let mut mux = SequenceMuxer::metadata_only(1000)?;
        mux.add_gpmf_track(t.timescale, &samples)?;
        let output = mux.finish_fragmented(3003)?;
        let copy = SequenceMovie::parse(&output)?;
        assert_eq!(&copy.track(1).unwrap().entry(1).unwrap().kind, b"gpmd");
        for (i, p) in copy.samples(1)?.iter().enumerate() {
            assert!(p.bytes == samples[i].bytes);
            assert_eq!(p.decode_duration, samples[i].duration);
        }
        fs::write("gpmd.mp4", output)?;
        writeln!(
            out,
            "sensor {} {} {} {}",
            movie.timescale,
            movie.duration,
            t.track_duration,
            samples.len()
        )?;
    } else {
        let (count, resumed, high, init, start, end) = replay(file)?;
        writeln!(out, "resume {count} {resumed} {high} {init} {start} {end}")?;
    }
    Ok(())
}

fn replay(file: &[u8]) -> Result<(usize, usize, usize, u64, u64, u64)> {
    let movie = SequenceMovie::parse(file)?;
    let starts = Boxes::new(file)
        .map(|x| x.unwrap())
        .filter(|b| &b.kind == b"moof")
        .map(|b| b.payload_offset - 8)
        .collect::<Vec<_>>();
    let mut groups = starts.clone();
    groups.push(file.len());
    let cap = starts[0] + groups.windows(2).map(|s| s[1] - s[0]).max().unwrap();
    assert!(cap < file.len());
    let mut peak = 0;
    let mut w = FragmentWindow::new(cap);
    let mut keys = vec![];
    let mut resume = None;
    let mut at = 0;
    let indexed = movie
        .tracks()
        .iter()
        .map(|t| Ok((t.id, movie.samples(t.id)?)))
        .collect::<Result<Vec<_>>>()?;
    for size in [1, 8192, 7, 131, 17, 53].into_iter().cycle() {
        if at == file.len() {
            break;
        }
        let used = w.push(&file[at..(at + size).min(file.len())])?;
        assert!(used > 0);
        at += used;
        peak = peak.max(w.buffered_bytes());
        if !w.group_ready() {
            continue;
        }
        assert_eq!(w.push(&file[at..])?, 0);
        let mut group_count = 0;
        while let Some(p) = w.next_packet() {
            let samples = &indexed.iter().find(|(id, _)| *id == p.track_id).unwrap().1;
            let s = &samples[p.sample_index];
            assert_eq!(
                (p.dts, p.decode_duration, p.is_sync, p.description_index),
                (s.dts, s.decode_duration, s.is_sync, s.description_index)
            );
            assert!(p.bytes == s.bytes);
            keys.push((
                p.track_id,
                p.sample_index,
                p.dts,
                p.pts,
                p.decode_duration,
                p.description_index,
                p.is_sync,
                p.bytes.to_owned(),
            ));
            group_count += 1;
            if at == starts[2] && group_count == 1 {
                resume = Some((w.packet_checkpoint()?, keys.len()));
            }
        }
    }
    assert_eq!(w.finish()?, FragmentStatus::Finished);
    drop(w);
    assert_eq!(
        keys.len(),
        indexed.iter().map(|(_, v)| v.len()).sum::<usize>()
    );
    let (point, first) = resume.unwrap();
    let [init, segment] = point.ranges();
    assert_eq!(segment, starts[1] as u64..starts[2] as u64);
    assert!(
        point
            .reopen(&mut Cursor::new(&file[..starts[2] - 1]))
            .is_err()
    );
    let mut input = Cursor::new(file);
    let mut w = point.reopen(&mut input)?;
    assert_eq!(input.position(), segment.end);
    let mut n = first;
    loop {
        peak = peak.max(w.buffered_bytes());
        while let Some(p) = w.next_packet() {
            assert!(
                (
                    p.track_id,
                    p.sample_index,
                    p.dts,
                    p.pts,
                    p.decode_duration,
                    p.description_index,
                    p.is_sync,
                    p.bytes.to_owned()
                ) == keys[n]
            );
            n += 1;
        }
        let at = w.position() as usize;
        if at == file.len() {
            break;
        }
        assert!(w.push(&file[at..])? > 0);
    }
    assert_eq!(w.finish()?, FragmentStatus::Finished);
    assert_eq!(keys.len(), n);
    assert!(peak <= cap);
    Ok((n, n - first, peak, init.end, segment.start, segment.end))
}

fn verify(file: &[u8]) -> Result<()> {
    let movie = SequenceMovie::parse(file)?;
    let track = movie.track(1).unwrap();
    let metadata = movie.track_metadata(1)?;
    assert_eq!(metadata.extra.len(), 1);
    let aux = &metadata.extra[0];
    assert_eq!((aux.kind, aux.parameter), (*b"test", 3));
    let distances = movie.recovery_groups(1)?;
    let count = movie.samples(1)?.len();
    assert_eq!(aux.samples.len(), count);
    for i in 0..count {
        let target = if i % 3 == 1 { vec![] } else { vec![i as u8, 7] };
        assert_eq!(aux.samples[i], target);
        let (p, r) = match i % 3 {
            0 if i > 0 => (Some(-2), Some(-1)),
            2 => (Some(0), Some(0)),
            _ => (None, None),
        };
        assert_eq!((distances[0].0, distances[1].0), (*b"prol", *b"roll"));
        assert_eq!((distances[0].1[i], distances[1].1[i]), (p, r));
        assert_eq!(
            movie.metadata_preroll(1, i)?,
            p.map(|d| i - d.unsigned_abs() as usize..i)
        );
    }
    assert!(movie.metadata_preroll(1, count).is_err());
    assert!(movie.audio_preroll(1, 0).is_err());
    assert_eq!(&track.entry(1).unwrap().kind, b"gpmd");
    let remux = movie.to_fragmented(2002)?;
    let again = SequenceMovie::parse(&remux)?;
    assert_eq!(again.recovery_groups(1)?, distances);
    assert_eq!(again.track_metadata(1)?.extra, metadata.extra);
    assert_eq!(again.samples(1)?.len(), count);
    for (a, b) in again.sample_iter(1)?.zip(movie.sample_iter(1)?) {
        assert!(a.bytes == b.bytes);
        assert_eq!((a.dts, a.decode_duration), (b.dts, b.decode_duration));
    }
    fs::write("grouped.mp4", &remux)?;
    Ok(())
}

fn main() -> Result<()> {
    let args = env::args().collect::<Vec<_>>();
    let file = fs::read(&args[1])?;
    if args[2] == "verify" {
        verify(&file)?;
    }
    packets(&file, args[2] == "sensor")
}
