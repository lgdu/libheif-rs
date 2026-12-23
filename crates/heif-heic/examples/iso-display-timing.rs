// SPDX-License-Identifier: LGPL-3.0-or-later
//! Compare three complete single-threaded ISO renders on the same inputs.
//! This is a within-process diagnostic. Use benchmarks/heic-iso for scoring.
use heif_heic::{HdrPrimaries, IsoHdrOptions, decode_iso_hdr_with_options};
use std::{env, error::Error, fs, hint::black_box, time::Instant};

fn main() -> Result<(), Box<dyn Error>> {
    let mut files = env::args_os().skip(1).peekable();
    if files.peek().is_none() {
        return Err("usage: iso-display-timing <photo> ...".into());
    }
    let one = IsoHdrOptions {
        display_headroom_stops: Some(1.0),
        ..Default::default()
    };
    let modes = [
        ("native", IsoHdrOptions::default()),
        ("one", one),
        (
            "bt2020",
            IsoHdrOptions {
                output_primaries: Some(HdrPrimaries::Bt2020),
                ..one
            },
        ),
    ];
    // Use each possible order once. No path retains the previous framebuffer.
    let orders = [
        [0, 1, 2],
        [2, 1, 0],
        [1, 2, 0],
        [0, 2, 1],
        [2, 0, 1],
        [1, 0, 2],
    ];
    println!("input,round,position,output,width,height,headroom,ns");
    for (i, path) in files.enumerate() {
        let bytes = fs::read(path)?;
        for (_, opts) in modes {
            black_box(decode_iso_hdr_with_options(&bytes, opts)?);
        }
        for (round, order) in orders.into_iter().enumerate() {
            for (pos, idx) in order.into_iter().enumerate() {
                let (name, opts) = modes[idx];
                let start = Instant::now();
                let image = black_box(decode_iso_hdr_with_options(&bytes, opts)?);
                let ns = start.elapsed().as_nanos();
                println!(
                    "{},{},{},{name},{},{},{},{ns}",
                    i + 1,
                    round + 1,
                    pos + 1,
                    image.width,
                    image.height,
                    image.headroom
                );
            }
        }
    }
    Ok(())
}
