// SPDX-License-Identifier: LGPL-3.0-or-later
//! Local input for benchmarks/heic-iso/check-icc.py. The binary stream
//! contains the actual profile and sampled pixels. Do not publish it.
use heif_core::Grid;
use heif_heic::{
    WideFormat, decode_icc_bt2020_with_threads, decode_wide_with_threads, decode_with_threads,
    grid_format,
};
use std::io::{self, IsTerminal, Write};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args_os().skip(1);
    if args.next().as_deref() != Some("--binary".as_ref()) || io::stdout().is_terminal() {
        return Err(
            "use benchmarks/heic-iso/check-icc.py to process the private binary data".into(),
        );
    }
    let file = std::fs::read(args.next().ok_or("missing HEIC file")?)?;
    let grid = Grid::parse(&file)?;
    let profile = grid.icc_profile.ok_or("missing grid ICC profile")?;
    let depth = grid_format(&grid)?.bit_depth();
    let converted = decode_icc_bt2020_with_threads(&file, 4)?;
    let (w, h, input, stride) = match depth {
        8 => {
            let image = decode_with_threads(&file, 4)?;
            (image.width, image.height, image.rgb, 3)
        }
        10 => {
            let image = decode_wide_with_threads(&file, WideFormat::RgbLe, 4)?;
            (image.width, image.height, image.bytes, 6)
        }
        _ => return Err("expected 8-bit or 10-bit RGB".into()),
    };
    assert_eq!((w, h), (converted.width, converted.height));
    let pixels = u64::from(w) * u64::from(h);
    let count = pixels.min(65536);
    let mut out = io::BufWriter::new(io::stdout().lock());
    for v in [profile.len().try_into()?, depth.into(), count as u32] {
        out.write_all(&v.to_le_bytes())?;
    }
    out.write_all(profile)?;
    for i in 0..count {
        let p = ((2 * i + 1) * pixels / (2 * count)) as usize;
        out.write_all(&input[stride * p..stride * (p + 1)])?;
        out.write_all(&converted.rgb16_le[6 * p..6 * (p + 1)])?;
    }
    out.flush()?;
    Ok(())
}
