// SPDX-License-Identifier: LGPL-3.0-or-later
//! Native 8-bit 4:2:0 worker for public HEIC picture tracks.
use super::{Result, Write, io};
use heif_core::HeicTrack;
use heif_heic::{Format, SequenceDecoder};

pub(super) fn header(out: &mut impl Write, t: &HeicTrack<'_>, with_aux: bool) -> Result<()> {
    if t.alpha_track().is_some() != with_aux
        || t.depth_track().is_some() != with_aux
        || !t.audio_track_ids().is_empty()
        || t.frame_count() != t.samples().len()
        || t.duration != t.presentation_duration()
    {
        return Err("expected one uncut color track".into());
    }
    writeln!(
        out,
        "{} {} {} {} {} {}",
        t.id, t.width, t.height, t.movie_timescale, t.movie_duration, t.timescale
    )?;
    Ok(())
}

pub fn run(data: &[u8], threads: u32, mode: &str) -> Result<()> {
    let mut out = io::stdout().lock();
    if mode == "packets" {
        let track = HeicTrack::parse(data)?;
        header(&mut out, &track, false)?;
        for s in track.samples() {
            writeln!(
                out,
                "{} {} {} {}",
                s.pts,
                s.duration,
                s.bytes.len(),
                u8::from(s.is_sync)
            )?;
            out.write_all(s.bytes)?;
        }
    } else {
        let frames = SequenceDecoder::with_threads(data, threads)?;
        header(&mut out, frames.track(), false)?;
        for (i, result) in frames.enumerate() {
            let f = result?;
            if (f.index, f.sample_index, f.play_index) != (i, i, 0)
                || f.image.format != Format::I420
                || f.alpha.is_some()
                || f.depth.is_some()
            {
                return Err("unexpected frame index or layout".into());
            }
            writeln!(
                out,
                "{} {} {} {} 8 420",
                f.pts, f.duration, f.image.width, f.image.height
            )?;
            out.write_all(&f.image.bytes)?;
        }
    }
    out.flush()?;
    Ok(())
}
