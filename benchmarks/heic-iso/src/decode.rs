// SPDX-License-Identifier: LGPL-3.0-or-later
use heif_core::{ImageIndex, IsoGainMapMetadata};
use std::{
    env, fs,
    io::{self, Write},
    time::Instant,
};

type Error = Box<dyn std::error::Error>;

fn metadata(input: &[u8], oppo: bool) -> Result<([u32; 3], IsoGainMapMetadata), Error> {
    if oppo {
        #[cfg(feature = "oppo")]
        {
            let map = heif_core::OppoGainMap::parse(input)?.ok_or("missing OPPO metadata")?;
            let base = ImageIndex::parse(map.heif)?.primary_id();
            return Ok(([base, 0, 0], map.metadata));
        }
        #[cfg(not(feature = "oppo"))]
        return Err("build with OPPO=1".into());
    }
    let index = ImageIndex::parse(input)?;
    let item = index.iso_gain_map()?.ok_or("missing tmap")?;
    Ok(([index.primary_id(), item.tmap_id, item.id], item.metadata))
}

fn main() -> Result<(), Error> {
    let args: Vec<_> = env::args().collect();
    let threads = args[1].parse()?;
    let (prefix, mode) = args[2].split_once('-').unwrap_or(("", &args[2]));
    let oppo = prefix == "oppo";
    let huawei = prefix == "huawei";
    let signal = match (prefix, mode) {
        ("pq", "hdr" | "time") => Some(heif_heic::HdrTransfer::Pq),
        ("hlg", "hdr" | "time") => Some(heif_heic::HdrTransfer::Hlg),
        ("display", "hdr" | "time") | ("" | "oppo" | "huawei", _) => None,
        _ => return Err("invalid operation".into()),
    };
    let display = prefix == "display" || signal.is_some();
    // Experimental curve from independent Pura 70 Pro+ files. These
    // values are not readable from the damaged Mate 70 Pro metadata.
    let curve = heif_heic::HuaweiGainCurve {
        minimum: 0.,
        maximum: 2.,
        gamma: 1.,
        base_offset: 0.,
        alternate_offset: 0.,
    };
    let input = fs::read("/dev/stdin")?;
    let start = Instant::now();
    match mode {
        "primaries" => {
            let index = ImageIndex::parse(&input)?;
            println!("{:?}", heif_heic::HdrPrimaries::from_grid(&index.grid()?)?);
        }
        "meta" if huawei => {
            let m = heif_core::HuaweiGainMap::parse(&input)?;
            println!(
                "{} {} {} 0 {} {} {} {} {} {}",
                m.base.id,
                m.tmap_id,
                m.image.id,
                m.alternate_hdr_headroom,
                curve.minimum,
                curve.maximum,
                curve.gamma,
                curve.base_offset,
                curve.alternate_offset
            );
        }
        "rgb" if huawei => io::stdout()
            .lock()
            .write_all(&heif_heic::decode_huawei_sdr_with_threads(&input, threads)?.rgb)?,
        "map" if huawei => {
            let g = heif_heic::decode_huawei_gain_map(&input)?;
            eprintln!(
                "{} {} {:.9}",
                g.width,
                g.height,
                g.headroom.ok_or("missing headroom")?
            );
            io::stdout().lock().write_all(&g.samples)?;
        }
        "meta" => {
            let ([base, tmap, gain], m) = metadata(&input, oppo)?;
            if !matches!(m.channels, 1 | 3) {
                return Err("unsupported gain metadata".into());
            }
            print!(
                "{base} {tmap} {gain} {} {}",
                m.base_hdr_headroom, m.alternate_hdr_headroom,
            );
            for c in 0..usize::from(m.channels) {
                print!(
                    " {} {} {} {} {}",
                    m.gain_map_min[c],
                    m.gain_map_max[c],
                    m.gamma[c],
                    m.base_offset[c],
                    m.alternate_offset[c]
                );
            }
            if !oppo {
                let index = ImageIndex::parse(&input)?;
                let grid = index.grid()?;
                let alternate = if m.use_base_colour_space {
                    2
                } else {
                    let item = index.iso_gain_map()?.ok_or("missing tmap")?;
                    match heif_heic::HdrPrimaries::from_tmap(&item)? {
                        heif_heic::HdrPrimaries::Srgb => 1,
                        heif_heic::HdrPrimaries::DisplayP3 => 12,
                        heif_heic::HdrPrimaries::Bt2020 => 9,
                    }
                };
                let transfer = heif_heic::base_transfer(&grid);
                print!(
                    " {} {alternate} {transfer} {}",
                    u8::from(m.use_base_colour_space),
                    heif_heic::grid_format(&grid)?.bit_depth()
                );
            }
            println!();
        }
        "rgb" => {
            let base = if oppo {
                #[cfg(feature = "oppo")]
                {
                    heif_core::OppoGainMap::parse(&input)?
                        .ok_or("missing OPPO metadata")?
                        .heif
                }
                #[cfg(not(feature = "oppo"))]
                return Err("build with OPPO=1".into());
            } else {
                &input[..]
            };
            if !oppo && heif_heic::grid_format(&ImageIndex::parse(base)?.grid()?)?.bit_depth() == 10
            {
                let image = heif_heic::decode_wide_with_threads(
                    base,
                    heif_heic::WideFormat::RgbLe,
                    threads,
                )?;
                io::stdout().lock().write_all(&image.bytes)?;
            } else {
                io::stdout()
                    .lock()
                    .write_all(&heif_heic::decode_with_threads(base, threads)?.rgb)?;
            }
        }
        "map" => {
            if oppo || metadata(&input, false)?.1.channels == 3 {
                let g = if oppo {
                    #[cfg(feature = "oppo")]
                    {
                        heif_heic::decode_oppo_gain_map_with_threads(&input, threads)?
                    }
                    #[cfg(not(feature = "oppo"))]
                    return Err("build with OPPO=1".into());
                } else {
                    heif_heic::decode_iso_gain_map_rgb_with_threads(&input, threads)?
                };
                eprintln!("{} {} {:.9}", g.width, g.height, g.headroom);
                io::stdout().lock().write_all(&g.rgb)?;
            } else {
                let g = heif_heic::decode_iso_gain_map_with_threads(&input, threads)?;
                eprintln!(
                    "{} {} {:.9}",
                    g.width,
                    g.height,
                    g.headroom.ok_or("missing headroom")?
                );
                io::stdout().lock().write_all(&g.samples)?;
            }
        }
        "time" | "hdr" => {
            let img = if display {
                heif_heic::decode_iso_hdr_with_options(
                    &input,
                    heif_heic::IsoHdrOptions {
                        threads,
                        display_headroom_stops: Some(1.),
                        output_primaries: Some(heif_heic::HdrPrimaries::Bt2020),
                    },
                )?
            } else if huawei {
                heif_heic::decode_huawei_hdr_with_threads(&input, curve, threads)?
            } else if oppo {
                #[cfg(feature = "oppo")]
                {
                    heif_heic::decode_oppo_hdr_with_threads(&input, threads)?
                }
                #[cfg(not(feature = "oppo"))]
                return Err("build with OPPO=1".into());
            } else {
                heif_heic::decode_iso_hdr_with_threads(&input, threads)?
            };
            let (w, h) = (img.width, img.height);
            let bytes = if let Some(transfer) = signal {
                img.into_bt2020_10bit_with_threads(
                    heif_heic::HdrPrimaries::Bt2020,
                    transfer,
                    threads,
                )?
                .bytes
            } else {
                img.rgb16_le
            };
            let ns = start.elapsed().as_nanos();
            if mode == "hdr" {
                io::stdout().lock().write_all(&bytes)?;
            } else {
                println!("{w} {h} {} {ns}", bytes.len());
            }
        }
        _ => return Err("invalid mode".into()),
    }
    Ok(())
}
