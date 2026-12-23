// SPDX-License-Identifier: LGPL-3.0-or-later
//! Diagnostic replay with the existing x265 call timer enabled. Compare
//! every output byte with the regular encoder before accepting this replay.
use heif_core::{IsoGainMapMetadata, Nclx, mux_iso_gain_map_grid};
use heif_heic::{EncodeMode, Format, bench};
use std::{env, fs, time::Instant};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<_> = env::args().collect();
    if args.len() != 6 {
        return Err("expected threads width height channels expected-file".into());
    }
    let threads = args[1].parse()?;
    let w: u32 = args[2].parse()?;
    let h: u32 = args[3].parse()?;
    let channels: u8 = args[4].parse()?;
    if !(128..=65535).contains(&w)
        || !(128..=65535).contains(&h)
        || w % 32 != 0
        || h % 32 != 0
        || w * h > 142_606_336
        || !matches!(channels, 1 | 3)
    {
        return Err("invalid dimensions".into());
    }
    let data = fs::read("/dev/stdin")?;
    let n = (w * h) as usize;
    if data.len() != 3 * n + n / 4 * channels as usize {
        return Err("input length".into());
    }
    let (tw, th) = (w / 2, h / 2);
    let mut t = bench::Timing::default();
    let start = Instant::now();
    let (rgb, map) = data.split_at(n * 3);
    let m = IsoGainMapMetadata {
        base_hdr_headroom: 0.,
        alternate_hdr_headroom: 2.,
        channels,
        use_base_colour_space: true,
        gain_map_min: [0.; 3],
        gain_map_max: [2.; 3],
        gamma: [1.; 3],
        base_offset: [1. / 64.; 3],
        alternate_offset: [1. / 64.; 3],
    };
    let alt = Nclx {
        primaries: 1,
        transfer: 13,
        matrix: 6,
        full_range: true,
    };
    m.to_tmap()?;
    let mut tiles = Vec::with_capacity(4);
    let mut tmp = Vec::with_capacity(3 * n / 4);
    let stride = w as usize * 3;
    let half = stride / 2;
    for band in rgb.chunks_exact(stride * th as usize) {
        for left in [0, half] {
            tmp.clear();
            for line in band.chunks_exact(stride) {
                tmp.extend_from_slice(&line[left..left + half]);
            }
            tiles.push(bench::encode(&tmp, tw, th, 90, threads, Some(&mut t))?);
        }
    }
    drop(tmp);
    let base_ns = t.ns;
    let gain = if channels == 1 {
        bench::encode_planar(
            map,
            tw,
            th,
            Format::I400,
            EncodeMode::Lossy(90),
            threads,
            Some(&mut t),
        )?
    } else {
        bench::encode(map, tw, th, 90, threads, Some(&mut t))?
    };
    let mux = Instant::now();
    let views = tiles.iter().map(Vec::as_slice).collect::<Vec<_>>();
    let file = mux_iso_gain_map_grid(&views, (w, h), &gain, &m, alt)?;
    let mux_ns = mux.elapsed().as_nanos();
    let total = start.elapsed().as_nanos();
    if file != fs::read(&args[5])? || t.ns == 0 {
        return Err("replay mismatch".into());
    }
    println!("{total} {base_ns} {} {mux_ns} {}", t.ns - base_ns, t.calls);
    Ok(())
}
