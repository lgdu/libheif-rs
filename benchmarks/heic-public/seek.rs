// SPDX-License-Identifier: LGPL-3.0-or-later
//! Seek in alternating directions on one cursor. Keep the linear baseline
//! only in this worker and emit it for an independent FFmpeg comparison.
use super::{Result, Write};
use heif_heic::{Format, PlanarImage, SequenceDecoder, SequenceFrame};

fn matches_plane(linear: Option<&PlanarImage>, sought: Option<&PlanarImage>) -> bool {
    match (linear, sought) {
        (None, None) => true,
        (Some(a), Some(b)) => {
            a.format == b.format
                && a.width == b.width
                && a.height == b.height
                && a.source_color == b.source_color
                && a.bytes == b.bytes
        }
        _ => false,
    }
}

fn compare(expected: &SequenceFrame, actual: &SequenceFrame) -> Result<()> {
    if actual.index != expected.index
        || actual.pts != expected.pts
        || actual.duration != expected.duration
        || actual.play_index != 0
        || actual.sample_index != expected.sample_index
        || !matches_plane(expected.alpha.as_ref(), actual.alpha.as_ref())
        || !matches_plane(expected.depth.as_ref(), actual.depth.as_ref())
        || !matches_plane(Some(&expected.image), Some(&actual.image))
    {
        return Err(format!("seek differs at frame {}", expected.index).into());
    }
    Ok(())
}

pub fn run(data: &[u8], threads: u32, out: &mut impl Write, reorder: bool) -> Result<()> {
    let decoder = SequenceDecoder::with_threads(data, threads)?;
    let t = decoder.track();
    let with_aux = t.alpha_track().is_some();
    let depth = t.depth_track().is_some();
    if reorder {
        writeln!(
            out,
            "{} {} {} {} {} {} {}",
            t.width,
            t.height,
            t.timescale,
            t.duration,
            t.presentation_duration(),
            t.samples().len(),
            u8::from(with_aux) + u8::from(depth)
        )?;
        for (i, s) in t.samples().iter().enumerate() {
            writeln!(
                out,
                "{} {} {} {} {} {}",
                s.dts,
                s.decode_duration,
                t.composition_time(i).unwrap_or(i64::MIN),
                s.pts,
                s.duration,
                s.bytes.len()
            )?;
            out.write_all(s.bytes)?;
        }
    } else {
        super::sequence::header(out, t, with_aux)?;
    }
    let format = if with_aux && !reorder {
        Format::I420p10
    } else {
        Format::I420
    };
    let n = decoder.frame_count();
    if n > 256 || u64::from(t.width) * u64::from(t.height) * n as u64 > 32 << 20 {
        return Err("unexpected fixture size".into());
    }
    writeln!(out, "{} {}", n, t.thumbnail_track().map_or(0, |t| t.id))?;
    let frames = decoder.collect::<std::result::Result<Vec<_>, _>>()?;
    if frames.len() != n {
        return Err("unexpected sequential count".into());
    }
    let mut cursor = SequenceDecoder::with_threads(data, threads)?.into_cursor();
    for step in 0..n {
        let i = if step % 2 == 0 {
            n - 1 - step / 2
        } else {
            step / 2
        };
        let f = &frames[i];
        if (f.index, f.play_index) != (i, 0)
            || (!reorder && f.sample_index != i)
            || f.image.format != format
            || f.image.width != cursor.track().width
            || f.image.height != cursor.track().height
            || f.alpha.is_some() != with_aux
            || f.depth.is_some() != depth
        {
            return Err("unexpected sequential frame".into());
        }
        let declared = cursor
            .track()
            .nearest_sync_sample(f.sample_index)
            .ok_or("missing sync sample")?;
        let mut starts = [0; 3];
        for (which, start) in starts.iter_mut().enumerate() {
            let actual = match which {
                0 => cursor.seek_frame(i as u64)?,
                1 => cursor.seek_timestamp(f.pts)?,
                _ => cursor.seek_timestamp(f.pts + u64::from(f.duration) - 1)?,
            };
            compare(f, &actual)?;
            *start = cursor
                .last_seek_start()
                .ok_or("seek did not report a restart")?;
            if reorder {
                for next in &frames[i + 1..] {
                    compare(next, &cursor.next().ok_or("early EOF after seek")??)?;
                }
                if cursor.next().is_some() {
                    return Err("extra frame after seek".into());
                }
                continue;
            }
            match (frames.get(i + 1), cursor.next().transpose()?) {
                (Some(next), Some(actual)) => compare(next, &actual)?,
                (None, None) => {}
                _ => return Err("unexpected end after seek".into()),
            }
        }
        if reorder {
            let t = cursor.track();
            let timing = t.frame_timing(i).ok_or("missing frame timing")?;
            let s = t.samples()[f.sample_index];
            if t.sample_at_pts(s.pts) != Some(f.sample_index)
                || t.frame_at_pts(f.pts) != Some(i)
                || (i == n - 1 && cursor.seek_timestamp(f.pts + u64::from(f.duration)).is_ok())
            {
                return Err("timestamp lookup".into());
            }
            write!(out, "{} {} ", f.sample_index, timing.sample_end)?;
        }
        writeln!(
            out,
            "{} {} {} {} {} {} {}",
            i, f.pts, f.duration, declared, starts[0], starts[1], starts[2]
        )?;
        out.write_all(&f.image.bytes)?;
        for plane in [f.alpha.as_ref(), f.depth.as_ref()].into_iter().flatten() {
            if (plane.width, plane.height, plane.format)
                != (f.image.width, f.image.height, Format::I400)
            {
                return Err("unexpected monochrome layout".into());
            }
            out.write_all(&plane.bytes)?;
        }
    }
    Ok(())
}
