// SPDX-License-Identifier: LGPL-3.0-or-later
//! Full-resolution re-encoding control. Input and output files stay local.
use heif_core::ImageIndex;
use heif_heic::{
    EncodeMode, HdrPrimaries, IsoBase, IsoEncodeOptions, IsoGainInput,
    decode_iso_gain_map_rgb_with_threads, decode_iso_gain_map_with_threads, decode_with_threads,
    encode_iso_gain_map,
};
use std::{env, fs, path::PathBuf};

fn p3_to_srgb(data: &mut [u8]) -> usize {
    // D65 Display P3 and sRGB use the same piecewise transfer, but their
    // linear-light primaries differ. Clamp only after multiplying.
    let linear: [f64; 256] = std::array::from_fn(|i| {
        let v = i as f64 / 255.;
        if v <= 0.04045 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    });
    let m = [
        [1.2249401763, -0.2249401763, 0.],
        [-0.0420569547, 1.0420569547, 0.],
        [-0.0196375546, -0.0786360456, 1.0982736001],
    ];
    let mut clipped = 0;
    for pix in data.chunks_exact_mut(3) {
        let [r, g, b] = [0, 1, 2].map(|k| linear[pix[k] as usize]);
        for (c, [x, y, z]) in pix.iter_mut().zip(m) {
            let v = x * r + y * g + z * b;
            clipped += usize::from(!(-1e-10..=1. + 1e-10).contains(&v));
            let v = v.clamp(0., 1.);
            let s = if v <= 0.0031308 {
                12.92 * v
            } else {
                1.055 * v.powf(1. / 2.4) - 0.055
            };
            *c = (255. * s).round() as u8;
        }
    }
    clipped
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = env::args_os().skip(1);
    let source = fs::read(args.next().ok_or("source.heic")?)?;
    let dir = PathBuf::from(args.next().ok_or("local work folder")?);
    fs::create_dir_all(&dir)?;
    let index = ImageIndex::parse(&source)?;
    let item = index.iso_gain_map()?.ok_or("expected ISO tmap")?;
    let metadata = item.metadata;
    if heif_core::IsoGainMapMetadata::parse_tmap(&metadata.to_tmap()?)? != metadata {
        return Err("metadata rational roundtrip lost precision".into());
    }
    let grid = index.grid()?;
    let primaries = HdrPrimaries::from_grid(&grid)?;
    if !metadata.use_base_colour_space
        || heif_heic::base_transfer(&grid) != 13
        || heif_heic::grid_format(&grid)?.bit_depth() != 8
    {
        return Err("unexpected source format".into());
    }
    let mut decoded = decode_with_threads(&source, 1)?;
    let clipped = match primaries {
        HdrPrimaries::DisplayP3 => p3_to_srgb(&mut decoded.rgb),
        HdrPrimaries::Srgb => 0,
        _ => return Err("unsupported input primaries".into()),
    };
    let (mw, mh, samples) = match metadata.channels {
        1 => {
            let gain = decode_iso_gain_map_with_threads(&source, 1)?;
            (gain.width, gain.height, gain.samples)
        }
        3 => {
            let gain = decode_iso_gain_map_rgb_with_threads(&source, 1)?;
            (gain.width, gain.height, gain.rgb)
        }
        _ => return Err("invalid channels".into()),
    };
    let (w, h) = (decoded.width, decoded.height);
    fs::write(dir.join("source.rgb"), &decoded.rgb)?;
    fs::write(dir.join("source.gain"), &samples)?;
    println!(
        "{w},{h},{mw},{mh},{},{primaries:?},{clipped}",
        metadata.channels
    );
    let base = IsoBase::Sdr {
        width: w,
        height: h,
        rgb: &decoded.rgb,
    };
    let gain = IsoGainInput {
        width: mw,
        height: mh,
        samples: &samples,
        metadata,
    };
    for (label, q, gain_mode) in [
        ("90-90", 90, EncodeMode::Lossy(90)),
        ("80-80", 80, EncodeMode::Lossy(80)),
        ("90-L", 90, EncodeMode::Lossless),
    ] {
        let options = IsoEncodeOptions {
            base: EncodeMode::Lossy(q),
            gain: gain_mode,
            threads: 1,
            tile_size: None,
            ..Default::default()
        };
        let encoded = encode_iso_gain_map(base, gain, options)?;
        let parsed = ImageIndex::parse(&encoded)?
            .iso_gain_map()?
            .ok_or("missing ISO tmap")?;
        if parsed.metadata != metadata || parsed.alternate_color != Some(options.alternate) {
            return Err("input metadata changed".into());
        }
        fs::write(dir.join(format!("{label}.heic")), &encoded)?;
        eprintln!("wrote {label} ({} bytes)", encoded.len());
    }
    Ok(())
}
