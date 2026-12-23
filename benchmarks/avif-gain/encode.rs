// SPDX-License-Identifier: LGPL-3.0-or-later
//! Benchmark a matched SDR base and precomputed half-size gain texture.
use heif_avif::{
    EncodeMode, HdrImage, HdrPrimaries, HdrTransfer, IsoBase, IsoEncodeOptions, IsoGainInput,
    encode_iso_gain_map,
};
use heif_core::{IsoGainMapMetadata, Nclx};
use std::{
    fs,
    io::{self, Write},
    time::Instant,
};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let a: Vec<_> = std::env::args().collect();
    if a.len() != 7 {
        return Err(
            "expected THREADS WIDTH HEIGHT CHANNELS QUALITY time|file|single|pq|hlg".into(),
        );
    }
    let threads = a[1].parse()?;
    let width: u32 = a[2].parse()?;
    let height: u32 = a[3].parse()?;
    let channels: u8 = a[4].parse()?;
    let mode = EncodeMode::Lossy(a[5].parse()?);
    if !(128..=65535).contains(&width)
        || !(128..=65535).contains(&height)
        || width % 32 != 0
        || height % 32 != 0
        || width * height > 142_606_336
        || !matches!(channels, 1 | 3)
        || !matches!(a[6].as_str(), "time" | "file" | "single" | "pq" | "hlg")
    {
        return Err("invalid dimensions, channels or operation".into());
    }
    let raw = fs::read("/dev/stdin")?;
    let n = (width * height) as usize;
    if raw.len() != n * 3 + n / 4 * usize::from(channels) {
        return Err("wrong raw length".into());
    }
    let start = Instant::now();
    let (rgb, samples) = raw.split_at(n * 3);
    let reverse = matches!(a[6].as_str(), "pq" | "hlg");
    let hdr;
    let base = if reverse {
        // A synthetic linear RGB16 ramp with independent channels. This
        // probes the reverse mapping and both colour descriptions only.
        hdr = HdrImage {
            width,
            height,
            headroom: 4.,
            rgb16_le: rgb
                .iter()
                .flat_map(|&x| (u16::from(x) * 257).to_le_bytes())
                .collect(),
        };
        IsoBase::Hdr {
            image: &hdr,
            source: HdrPrimaries::Bt2020,
            transfer: if a[6] == "pq" {
                HdrTransfer::Pq
            } else {
                HdrTransfer::Hlg
            },
        }
    } else {
        IsoBase::Sdr { width, height, rgb }
    };
    let metadata = IsoGainMapMetadata {
        base_hdr_headroom: if reverse { 2. } else { 0. },
        alternate_hdr_headroom: if reverse { 0. } else { 2. },
        channels,
        use_base_colour_space: true,
        gain_map_min: [0.; 3],
        gain_map_max: [2.; 3],
        gamma: [1.; 3],
        base_offset: [1. / 64.; 3],
        alternate_offset: [1. / 64.; 3],
    };
    let gain = IsoGainInput {
        width: width / 2,
        height: height / 2,
        samples,
        metadata,
    };
    let opts = IsoEncodeOptions {
        threads,
        base: mode,
        gain: mode,
        tile_size: matches!(a[6].as_str(), "file" | "time").then_some((width / 2, height / 2)),
        alternate: Nclx {
            primaries: 1,
            transfer: 13,
            matrix: 6,
            full_range: true,
        },
    };
    let avif = encode_iso_gain_map(base, gain, opts)?;
    let ns = start.elapsed().as_nanos();
    if a[6] != "time" {
        io::stdout().lock().write_all(&avif)?;
    } else {
        println!("{} {}", ns, avif.len());
    }
    Ok(())
}
