// SPDX-License-Identifier: LGPL-3.0-or-later
//! Full-resolution SDR and HDR paired control. Input and output files stay local.
use heif_core::ImageIndex;
use heif_heic::{
    EncodeMode, HdrPrimaries, IsoBase, IsoEncodeOptions, IsoHdrOptions,
    decode_iso_hdr_with_options, decode_with_threads, derive_iso_gain_map, encode_iso_gain_map,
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
    let source = fs::read(args.next().ok_or("HEIC input")?)?;
    let dir = PathBuf::from(args.next().ok_or("local work folder")?);
    let channels: u8 = args
        .next()
        .ok_or("map channels")?
        .to_str()
        .ok_or("channels")?
        .parse()?;
    let index = ImageIndex::parse(&source)?;
    let original = index.iso_gain_map()?.ok_or("expected ISO tmap")?;
    let grid = index.grid()?;
    let primaries = HdrPrimaries::from_grid(&grid)?;
    if channels != original.metadata.channels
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
    let hdr = decode_iso_hdr_with_options(
        &source,
        IsoHdrOptions {
            display_headroom_stops: Some(1.0),
            output_primaries: Some(HdrPrimaries::Srgb),
            threads: 1,
        },
    )?;
    let (width, height) = (decoded.width, decoded.height);
    if (hdr.width, hdr.height, hdr.headroom) != (width, height, 2.0) {
        return Err("expected matching one-stop renditions".into());
    }
    let derived = derive_iso_gain_map(&decoded.rgb, &hdr, channels, 2)?;
    let base = IsoBase::Sdr {
        width,
        height,
        rgb: &decoded.rgb,
    };
    let options = IsoEncodeOptions {
        base: EncodeMode::Lossy(90),
        gain: EncodeMode::Lossless,
        threads: 1,
        tile_size: None,
        ..Default::default()
    };
    let encoded = encode_iso_gain_map(base, derived.as_input(), options)?;
    let tmap = ImageIndex::parse(&encoded)?
        .iso_gain_map()?
        .ok_or("missing ISO tmap")?;
    if tmap.metadata != derived.metadata
        || tmap.alternate_color != Some(options.alternate)
        || derived.metadata.alternate_hdr_headroom != 1.
        || derived.metadata.base_hdr_headroom != 0.
    {
        return Err("unexpected tmap".into());
    }
    fs::write(dir.join("base.rgb"), &decoded.rgb)?;
    fs::write(dir.join("target.rgb16"), &hdr.rgb16_le)?;
    fs::write(dir.join("texture.bin"), &derived.samples)?;
    fs::write(dir.join("output.heic"), &encoded)?;
    println!("{width},{height},{channels},{primaries:?},{clipped}");
    Ok(())
}
