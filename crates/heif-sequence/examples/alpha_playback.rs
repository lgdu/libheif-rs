// SPDX-License-Identifier: LGPL-3.0-or-later
//! Export a visual-only SDR preview for players that do not bind auxv.
//! Usage: alpha_playback input output.mov|output.apng max_plays [--visual-only]
//! Needs the FFmpeg CLI. No stream indices or alpha filter graphs are required.
use heif_sequence::SequenceDecoder;
use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};

// Keep the FFmpeg expression shallow, even for a long sequence of rate
// changes. Each run uses its original start PTS, with no cumulative rounding.
fn expression(runs: &[(u64, u64, u32)]) -> String {
    if let &[(frame, pts, dt)] = runs {
        return format!("{pts}+(N-{frame})*{dt}");
    }
    let (left, right) = runs.split_at(runs.len() / 2);
    format!(
        "if(lt(N,{}),{},{})",
        right[0].0,
        expression(left),
        expression(right)
    )
}

fn png_delay(dt: u32, scale: u32) -> bool {
    let (mut a, mut b) = (dt, scale);
    while b != 0 {
        (a, b) = (b, a % b);
    }
    dt / a <= 65535 && scale / a <= 65535
}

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

    let n = match t.plays {
        heif_core::SequencePlays::Infinite => u64::from(cap),
        heif_core::SequencePlays::Finite(n) => n.min(u64::from(cap)),
    };
    let count = (n - 1) * t.frame_count() as u64 + t.pass_frame_count(n - 1) as u64;
    if !(1..=1_000_000).contains(&count) {
        return Err("preview frame limit".into());
    }
    let dst = std::env::current_dir()?.join(Path::new(&args[2]));
    let png = match dst.extension().and_then(|e| e.to_str()) {
        Some("mov") => false,
        Some("apng") => true,
        _ => return Err("expected .mov or .apng".into()),
    };
    let mut runs = Vec::new();
    let (mut pos, mut elapsed, mut dt) = (0, 0u64, 0);
    for pass in 0..n {
        let mut end = 0;
        for i in 0..t.pass_frame_count(pass) {
            let f = t.pass_frame_timing(pass, i).ok_or("missing frame")?;
            if f.pts != end || t.sample_dimensions(f.sample_index) != Some((w, h)) {
                return Err("preview requires fixed size and continuous playback".into());
            }
            if dt != f.duration {
                dt = f.duration;
                if runs.len() == 2048
                    || scale > i32::MAX as u32
                    || dt > i32::MAX as u32
                    || (png && !png_delay(dt, scale))
                {
                    return Err("preview time base or duration runs exceed output limits".into());
                }
                runs.push((pos, elapsed, dt));
            }
            end += u64::from(dt);
            elapsed += u64::from(dt);
            pos += 1;
        }
        if end != t.pass_duration(pass) {
            return Err("trailing gap".into());
        }
    }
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
    if runs.len() > 1 {
        let filter = format!("settb=1/{scale},setpts='{}'", expression(&runs));
        if filter.len() > 96 * 1024 {
            return Err("preview filter length".into());
        }
        cmd.args([
            "-vf",
            &filter,
            "-enc_time_base",
            &format!("1:{scale}"),
            "-fps_mode",
            "passthrough",
        ]);
        if png {
            cmd.args(["-final_delay", &format!("{dt}/{scale}")]);
        } else {
            // The MOV muxer derives durations from adjacent timestamps, but
            // the final packet needs its own explicit duration.
            cmd.args([
                "-video_track_timescale",
                &scale.to_string(),
                "-movie_timescale",
                &scale.to_string(),
                "-bsf:v",
                &format!("setts=duration='if(eq(N,{}),{dt},NEXT_PTS-PTS)'", count - 1),
            ]);
        }
    }
    if png {
        cmd.args(["-c:v", "apng", "-plays", "1", "-f", "apng"]);
    } else {
        cmd.args(["-c:v", "png", "-f", "mov"]);
    }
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
