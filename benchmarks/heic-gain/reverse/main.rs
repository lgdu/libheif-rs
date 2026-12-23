// SPDX-License-Identifier: LGPL-3.0-or-later
//! Deterministic reverse HEIC fixtures and their uncompressed targets.
use heif_core::{FileType, ImageIndex, IsoGainMapMetadata, Nclx, PrimaryItem};
use heif_heic::{
    EncodeMode, HdrImage, HdrPrimaries, HdrTransfer, IsoBase, IsoEncodeOptions, IsoGainInput,
    encode_iso_gain_map,
};
use std::{env, fs, path::PathBuf};

const W: u32 = 192;
const H: u32 = 128;

fn base() -> HdrImage {
    // Unequal ramps, local colour variation and black, 203 cd/m² diffuse
    // white, up to four times the reference luminance.
    let mut rgb16_le = Vec::with_capacity((W * H * 6) as usize);
    for y in 0..H {
        for x in 0..W {
            let r = x * 65535 / (W - 1);
            let g = y * 65535 / (H - 1);
            let b = ((x * 3 + y * 2) % W) * 65535 / (W - 1);
            for v in [r, g, b] {
                rgb16_le.extend((v as u16).to_le_bytes());
            }
        }
    }
    HdrImage {
        width: W,
        height: H,
        headroom: 4.,
        rgb16_le,
    }
}

fn gain(n: u8) -> Vec<u8> {
    let mut samples = Vec::new();
    for y in 0..H / 2 {
        for x in 0..W / 2 {
            let p = [
                x * 255 / (W / 2 - 1),
                y * 255 / (H / 2 - 1),
                (x * 5 + y * 9) % 256,
            ];
            samples.extend(p[..n as usize].iter().map(|&v| v as u8));
        }
    }
    samples
}

// Inspect the primary's actual coded payload with ffprobe independently
// from the container colour labels. Only used with files just generated here.
fn annex_b(tile: &PrimaryItem<'_>) -> Vec<u8> {
    let mut out = Vec::new();
    let mut push = |unit: &[u8]| {
        out.extend([0, 0, 0, 1]);
        out.extend_from_slice(unit);
    };
    let config = tile.hevc_config.unwrap();
    assert_eq!(config[21] & 3, 3);
    let mut p = &config[23..];
    for _ in 0..config[22] {
        let count = u16::from_be_bytes([p[1], p[2]]);
        p = &p[3..];
        for _ in 0..count {
            let len = u16::from_be_bytes([p[0], p[1]]) as usize;
            push(&p[2..2 + len]);
            p = &p[2 + len..];
        }
    }
    assert!(p.is_empty());
    p = &tile.data;
    while !p.is_empty() {
        let len = u32::from_be_bytes(p[..4].try_into().unwrap()) as usize;
        push(&p[4..4 + len]);
        p = &p[4 + len..];
    }
    out
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let dir = PathBuf::from(env::args_os().nth(1).ok_or("expected output directory")?);
    let image = base();
    let alternate = Nclx {
        primaries: 12,
        transfer: 13,
        matrix: 6,
        full_range: true,
    };
    for (label, transfer, code) in [("pq", HdrTransfer::Pq, 16), ("hlg", HdrTransfer::Hlg, 18)] {
        let target = image.to_bt2020_10bit(HdrPrimaries::Bt2020, transfer)?;
        fs::write(dir.join(format!("{label}.rgb")), target.bytes)?;
        let base = IsoBase::Hdr {
            image: &image,
            source: HdrPrimaries::Bt2020,
            transfer,
        };
        for channels in [1, 3] {
            let samples = gain(channels);
            fs::write(dir.join(format!("{channels}.gain")), &samples)?;
            for use_base_colour_space in [true, false] {
                let v = |a, b, c| if channels == 1 { [a; 3] } else { [a, b, c] };
                let metadata = IsoGainMapMetadata {
                    base_hdr_headroom: 2.,
                    alternate_hdr_headroom: 0.,
                    use_base_colour_space,
                    channels,
                    gain_map_min: v(-0.25, 0., -0.5),
                    gain_map_max: v(2., 2.5, 1.75),
                    gamma: v(1., 1.25, 0.75),
                    base_offset: v(0., 1. / 64., 1. / 32.),
                    alternate_offset: v(1. / 64., 0., 1. / 128.),
                };
                let gain = IsoGainInput {
                    width: W / 2,
                    height: H / 2,
                    samples: &samples,
                    metadata,
                };
                let options = IsoEncodeOptions {
                    base: EncodeMode::Lossy(90),
                    gain: EncodeMode::Lossless,
                    alternate,
                    ..Default::default()
                };
                let data = encode_iso_gain_map(base, gain, options)?;
                let name = format!(
                    "{label}-{channels}-{}",
                    if use_base_colour_space { "base" } else { "alt" }
                );
                let index = ImageIndex::parse(&data)?;
                let map = index.iso_gain_map()?.ok_or("missing tmap")?;
                let grid = index.grid()?;
                assert_eq!(FileType::parse(&data)?.major_brand, *b"heix");
                assert_eq!((index.primary_id(), map.tmap_id, map.id), (1, 4, 3));
                assert_eq!(grid.pixel_depths, Some([10; 3].as_slice()));
                assert_eq!(
                    grid.color,
                    Some(Nclx {
                        primaries: 9,
                        transfer: code,
                        matrix: 9,
                        full_range: false
                    })
                );
                assert_eq!(map.alternate_color, Some(alternate));
                assert_eq!(map.metadata, metadata);
                assert_eq!(grid.tiles.len(), 1);
                fs::write(dir.join(format!("{name}.hevc")), annex_b(&grid.tiles[0]))?;
                fs::write(dir.join(format!("{name}.heic")), data)?;
            }
        }
    }
    Ok(())
}
