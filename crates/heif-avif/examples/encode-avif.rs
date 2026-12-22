// SPDX-License-Identifier: LGPL-3.0-or-later
//! Read packed RGB8 on stdin and write a complete AVIF to stdout.
use std::io::{self, Read, Write};
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args().skip(1);
    let usage = "usage: encode-avif WIDTH HEIGHT [QUALITY] < pixels.rgb > image.avif";
    let w: u32 = args.next().ok_or(usage)?.parse()?;
    let h: u32 = args.next().ok_or(usage)?.parse()?;
    let q = args.next().map(|s| s.parse()).transpose()?.unwrap_or(80);
    if args.next().is_some() || w.checked_mul(h).ok_or(usage)? > heif_avif::MAX_PIXELS {
        return Err(usage.into());
    }
    let mut input = Vec::new();
    io::stdin()
        .lock()
        .take(u64::from(w * h) * 3 + 1)
        .read_to_end(&mut input)?;
    io::stdout()
        .lock()
        .write_all(&heif_avif::encode(&input, w, h, q)?)?;
    Ok(())
}
