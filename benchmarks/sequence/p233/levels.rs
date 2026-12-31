// SPDX-License-Identifier: LGPL-3.0-or-later
use super::{Result, write};
use heif_core::PrimaryItem;
use heif_j2k::{Format::*, *};
use heif_pixels::ENCODE_COLOR;

pub(super) fn run() -> Result<()> {
    for (i, f) in [I400, I400p12, I420, I420p10, I420p12, I422p10, I444p12]
        .into_iter()
        .enumerate()
    {
        for (j, origin) in [(0, 0), (16, 12), (13, 9)].into_iter().enumerate() {
            let name = format!("wave{i}-{j}");
            let grid = ReferenceGrid {
                image: origin,
                tile: if j == 0 { (0, 0) } else { (4, 3) },
            };
            let mut data = GridComponents {
                grid,
                width: 201,
                height: 167,
                format: f,
                source_color: ENCODE_COLOR,
                bytes: vec![],
            };
            let unit = f.bytes_per_sample();
            for k in 0..data.required_bytes()? / unit {
                let s =
                    (k * 41 + k / 31 * 23 + k / 57 * 29 + 13) as u16 & ((1 << f.bit_depth()) - 1);
                data.bytes.extend_from_slice(&s.to_le_bytes()[..unit]);
            }
            let options = HtOptions {
                lossless: true,
                decompositions: 3,
                progression: Progression::Rlcp,
                tile: Some((96, 72)),
                tlm: true,
                tile_parts: TileParts::Resolution,
                ..Default::default()
            };
            let file = data.encode_ht(options)?;
            let layered = data.encode_ht_layers(options, &[0, 0, 1, 2])?;
            let stream = PrimaryItem::parse(&layered)?;
            assert_eq!(Codestream::parse(&stream.data)?.quality_layers, 3);
            write(format!("{name}-layers.j2k"), &stream.data)?;
            write(format!("{name}-layers.heif"), &layered)?;
            let item = PrimaryItem::parse(&file)?;
            write(format!("{name}.j2k"), &item.data)?;
            write(format!("{name}.heif"), &file)?;
            for discard in 0..=3 {
                let decoded = decode_resolution(
                    &file,
                    discard,
                    DecodeLimits {
                        max_tiles: 9,
                        ..Default::default()
                    },
                )?;
                let mut planes = Vec::new();
                for p in 0..f.plane_count() {
                    let r = decoded.component(p as u32)?;
                    planes.push(format!(
                        "{}+{}:{}x{}.{}",
                        r.origin.0,
                        r.origin.1,
                        r.width,
                        r.height,
                        f.bit_depth()
                    ));
                }
                if discard == 0 {
                    assert!(decoded.bytes == data.bytes);
                }
                for n in 1..=3 {
                    let preview =
                        decode_resolution_layers(&layered, discard, n, DecodeLimits::default())?;
                    assert_eq!(
                        (preview.width, preview.height, preview.grid),
                        (decoded.width, decoded.height, decoded.grid)
                    );
                    assert_eq!(preview.bytes == decoded.bytes, n + u16::from(discard) >= 3);
                    write(format!("{name}-{discard}-{n}.partial"), preview.bytes)?;
                }
                write(format!("{name}-{discard}.planes"), decoded.bytes)?;
                println!("{name} {discard} {}", planes.join(","));
            }
        }
    }
    Ok(())
}
