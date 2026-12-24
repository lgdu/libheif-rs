// SPDX-License-Identifier: LGPL-3.0-or-later
//! Read targets in reverse. Each successful seek must also decode the
//! successor already verified in the preceding iteration, including errors.
use super::Error;
use heif_avif::{DecodeError, PlanarImage, SequenceDecoder, SequenceFrame};
use heif_core::AvifTrack;
use std::io::{self, Write};

type Picture = Result<SequenceFrame, DecodeError>;

fn same_plane(a: &PlanarImage, b: &PlanarImage) -> bool {
    (a.width, a.height, a.format, a.source_color, &a.bytes)
        == (b.width, b.height, b.format, b.source_color, &b.bytes)
}

fn same(a: Option<&Picture>, b: Option<&Picture>) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(Err(x)), Some(Err(y))) => x == y,
        (Some(Ok(x)), Some(Ok(y))) => {
            let aux = |l: &Option<PlanarImage>, r: &Option<PlanarImage>| match (l, r) {
                (None, None) => true,
                (Some(a), Some(b)) => same_plane(a, b),
                _ => false,
            };
            (x.play_index, x.index, x.sample_index, x.pts, x.duration)
                == (y.play_index, y.index, y.sample_index, y.pts, y.duration)
                && same_plane(&x.image, &y.image)
                && aux(&x.alpha, &y.alpha)
                && aux(&x.depth, &y.depth)
        }
        _ => false,
    }
}

fn nearest(track: Option<&AvifTrack<'_>>, i: usize) -> i64 {
    track
        .and_then(|t| t.nearest_sync_sample(i))
        .map_or(-1, |s| s as i64)
}

pub(super) fn run(data: &[u8], threads: u32, passes: u32, frame_delay: u32) -> Result<(), Error> {
    let mut out = io::stdout().lock();
    let options = heif_avif::SequenceOptions {
        threads,
        max_plays: passes,
        frame_delay,
        ..Default::default()
    };
    let decoder = SequenceDecoder::with_options(data, options)?;
    let count = decoder.frame_count();
    let duration = decoder.duration();
    let mut cursor = decoder.into_cursor();
    if count > 100 || !(1..=3).contains(&passes) {
        return Err("seek fixture too large".into());
    }
    let mut previous = None;
    for number in (0..count * passes as usize).rev() {
        let i = number % count;
        let pass = (number / count) as u32;
        let sample = cursor.track().frame_timing(i).ok_or("index")?;
        let source = sample.sample_index;
        let pts = u64::from(pass) * duration + sample.pts;
        let last = pts + u64::from(sample.duration) - 1;
        let picture = cursor.seek_frame(number as u64);
        let start = cursor.last_seek_start();
        let successor = if picture.is_ok() {
            previous.as_ref()
        } else {
            None
        };
        if !same(cursor.next().as_ref(), successor) {
            return Err("wrong frame following frame seek".into());
        }
        for tick in [Some(pts), (pts != last).then_some(last)]
            .into_iter()
            .flatten()
        {
            let timed = cursor.seek_timestamp(tick);
            if !same(Some(&timed), Some(&picture))
                || cursor.last_seek_start() != start
                || !same(cursor.next().as_ref(), successor)
            {
                return Err("timestamp seek or continuation mismatch".into());
            }
        }
        let track = cursor.track();
        writeln!(
            out,
            "{} {} {} {} {} {} {} {} {}",
            number,
            pts,
            sample.duration,
            track.samples()[..=source]
                .iter()
                .rposition(|s| s.is_sync)
                .ok_or("color sync")?,
            nearest(track.alpha_track(), source),
            nearest(track.depth_track(), source),
            nearest(Some(track), source),
            start.map_or(-1, |s| s as i64),
            1 + u8::from(pts != last)
        )?;
        match &picture {
            Ok(f) => {
                if (f.play_index, f.index, f.pts, f.duration) != (pass, i, pts, sample.duration)
                    || f.sample_index != source
                    || start.is_none()
                {
                    return Err("unexpected seek position".into());
                }
                let image = &f.image;
                writeln!(
                    out,
                    "{} {} {} {} {} {} {}",
                    image.width,
                    image.height,
                    image.format.bit_depth(),
                    image.format.chroma_id(),
                    f.alpha.as_ref().map_or(0, |a| a.format.bit_depth()),
                    f.depth.as_ref().map_or(0, |a| a.format.bit_depth()),
                    u8::from(f.alpha.as_ref().is_some_and(|a| a.source_color.full_range))
                )?;
                for plane in [Some(image), f.alpha.as_ref(), f.depth.as_ref()]
                    .into_iter()
                    .flatten()
                {
                    out.write_all(&plane.bytes)?;
                }
            }
            Err(DecodeError::Invalid("missing alpha picture")) if start.is_none() => {
                writeln!(out, "-1")?
            }
            Err(e) => return Err((*e).into()),
        }
        previous = Some(picture);
    }
    if cursor.seek_frame(count as u64 * u64::from(passes)).is_ok()
        || cursor.seek_timestamp(duration * u64::from(passes)).is_ok()
    {
        return Err("accepted position past the end".into());
    }
    out.flush()?;
    Ok(())
}
