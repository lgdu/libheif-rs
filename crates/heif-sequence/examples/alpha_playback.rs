// SPDX-License-Identifier: LGPL-3.0-or-later
//! Export a visual-only SDR preview for players that do not bind auxv.
//! Usage: alpha_playback input output.mov|output.apng max_plays [--visual-only]
//! Needs the FFmpeg CLI. No stream indices or alpha filter graphs are required.
use heif_sequence::SequenceDecoder;
use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<_> = std::env::args_os().collect();
    if !(args.len() == 4 || (args.len() == 5 && args[4] == "--visual-only")) {
        return Err("expected input output.mov|output.apng max_plays [--visual-only]".into());
    }
    let data = std::fs::read(&args[1])?;
    let cap: u32 = args[3].to_str().ok_or("play limit")?.parse()?;
    let decoder = SequenceDecoder::with_track(&data, 0, 1, cap)?;
    let t = decoder.track();
    if args.len() != 5 && (!t.audio_track_ids().is_empty() || t.depth_track().is_some()) {
        return Err("add --visual-only to omit audio and depth from this preview".into());
    }
    let (w, h, scale) = (t.width, t.height, decoder.timescale());
    let dt = t.frame_timing(0).ok_or("no visible frames")?.duration;
    let n = match t.plays {
        heif_core::SequencePlays::Infinite => u64::from(cap),
        heif_core::SequencePlays::Finite(n) => n.min(u64::from(cap)),
    };
    let count = (n - 1) * t.frame_count() as u64 + t.pass_frame_count(n - 1) as u64;
    if !(1..=1_000_000).contains(&count) {
        return Err("preview frame limit".into());
    }
    for pass in [0, n - 1] {
        let mut end = 0;
        for i in 0..t.pass_frame_count(pass) {
            let f = t.pass_frame_timing(pass, i).ok_or("missing frame")?;
            if f.pts != end
                || f.duration != dt
                || t.sample_dimensions(f.sample_index) != Some((w, h))
            {
                return Err("preview requires constant rate, size and continuous playback".into());
            }
            end += u64::from(dt);
        }
        if end != t.pass_duration(pass) {
            return Err("trailing gap".into());
        }
    }
    let dst = std::env::current_dir()?.join(Path::new(&args[2]));
    let mut cmd = Command::new("ffmpeg");
    cmd.args([
        "-v",
        "error",
        "-nostdin",
        "-n",
        "-f",
        "rawvideo",
        "-pixel_format",
        "rgba",
        "-video_size",
    ])
    .arg(format!("{w}x{h}"))
    .arg("-framerate")
    .arg(format!("{scale}/{dt}"))
    .args(["-i", "pipe:0", "-threads", "1"]);
    match dst.extension().and_then(|e| e.to_str()) {
        Some("mov") => cmd.args(["-c:v", "png", "-f", "mov"]),
        Some("apng") => cmd.args(["-c:v", "apng", "-plays", "1", "-f", "apng"]),
        _ => return Err("expected .mov or .apng".into()),
    };
    let mut child = cmd.arg(dst).stdin(Stdio::piped()).spawn()?;
    let feed = (|| -> Result<(), Box<dyn std::error::Error>> {
        let mut pipe = child.stdin.take().ok_or("ffmpeg input")?;
        let mut written = 0;
        for f in decoder.into_rgba8() {
            pipe.write_all(&f?.image.rgba)?;
            written += 1;
        }
        if written != count {
            return Err("incomplete playback".into());
        }
        Ok(())
    })();
    let status = child.wait()?;
    feed?;
    if !status.success() {
        return Err("preview encode failed".into());
    }
    Ok(())
}
