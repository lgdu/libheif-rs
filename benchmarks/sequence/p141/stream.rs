// SPDX-License-Identifier: LGPL-3.0-or-later
//! Common pre-EOF oracle for Rust and FFmpeg files. Ignore neither
//! decode-only samples nor packets delivered before the last push.
use heif_core::{FragmentReader, FragmentStatus, ItemError, SequenceMovie};

pub fn verify(data: &[u8]) -> Result<(), ItemError> {
    let full = SequenceMovie::parse(data)?;
    let mut streamed = FragmentReader::new(data.len());
    let mut pts = vec![Vec::new(); full.tracks().len()];
    let mut pos = 0;
    for n in [1, 7, 23, 128, 503, 997].into_iter().cycle() {
        let end = (pos + n).min(data.len());
        streamed.push(&data[pos..end])?;
        let base = streamed.bytes().as_ptr().addr();
        while let Some(p) = streamed.next_packet() {
            let i = full
                .tracks()
                .iter()
                .position(|t| t.id == p.track_id)
                .unwrap();
            assert_eq!(p.timescale, full.tracks()[i].timescale);
            assert_eq!(p.sample_index, pts[i].len());
            let offset = p.bytes.as_ptr().addr() - base;
            pts[i].push((
                p.pts,
                p.dts,
                p.decode_duration,
                p.is_sync,
                p.description_index,
                offset,
                p.bytes.len(),
            ));
        }
        pos = end;
        if pos == data.len() {
            break;
        }
        if (998..1994).contains(&(data.len() - pos)) {
            // Only a genuinely incomplete box can be signalled as a
            // short read on files with no declared duration.
            if heif_core::Boxes::new(&data[..pos]).any(|b| b.is_err()) {
                assert_eq!(streamed.finish().unwrap_err(), ItemError::Truncated);
            }
        }
    }
    let movie = streamed.finish()?;
    assert_eq!(movie.duration, full.duration);
    // Compare physical packets before composition normalization with an
    // independently chunked, recycling reader. Check actual payload bytes
    // because addresses and offsets change at every compaction.
    let mut window = heif_core::FragmentWindow::new(data.len());
    let mut counts = vec![0; full.tracks().len()];
    while (window.position() as usize) < data.len() {
        let begin = window.position() as usize;
        let n = window.push(&data[begin..(begin + 4093).min(data.len())])?;
        assert_ne!(n, 0);
        while let Some(p) = window.next_packet() {
            let i = full
                .tracks()
                .iter()
                .position(|t| t.id == p.track_id)
                .unwrap();
            let (pts, dts, duration, sync, description, offset, len) = pts[i][counts[i]];
            assert_eq!(counts[i], p.sample_index);
            assert_eq!(p.timescale, full.tracks()[i].timescale);
            assert_eq!(
                (
                    p.pts,
                    p.dts,
                    p.decode_duration,
                    p.is_sync,
                    p.description_index
                ),
                (pts, dts, duration, sync, description)
            );
            assert_eq!(p.bytes, &data[offset..offset + len]);
            counts[i] += 1;
        }
    }
    assert_eq!(window.finish()?, FragmentStatus::Finished);
    assert!(counts.iter().zip(&pts).all(|(n, track)| *n == track.len()));
    for (track, raw) in full.tracks().iter().zip(pts) {
        let reference = full.sample_iter(track.id)?;
        let output = movie.sample_iter(track.id)?;
        assert_eq!(raw.len(), reference.len());
        assert_eq!(raw.len(), output.len());
        let origin = raw.iter().filter_map(|r| r.0).min().unwrap();
        for ((p, a), b) in raw.into_iter().zip(reference).zip(output) {
            let offset = a.bytes.as_ptr().addr() - data.as_ptr().addr();
            assert_eq!(
                (p.1, p.2, p.3, p.4, p.5, p.6),
                (
                    a.dts,
                    a.decode_duration,
                    a.is_sync,
                    a.description_index,
                    offset,
                    a.bytes.len()
                )
            );
            assert_eq!(
                p.0.map(|n| (n - origin) as u64),
                (a.duration != 0).then_some(a.pts)
            );
            assert_eq!(
                (a.bytes, a.pts, a.duration, a.dts, a.decode_duration),
                (b.bytes, b.pts, b.duration, b.dts, b.decode_duration)
            );
        }
    }
    assert_eq!(streamed.status()?, FragmentStatus::Finished);
    Ok(())
}
