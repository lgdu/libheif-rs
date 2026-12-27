// SPDX-License-Identifier: LGPL-3.0-or-later
use super::{Image, Invalid, Limit, Properties, Result, Source, atom, check_inputs};
use crate::{ItemError::Unsupported, TiledFields};

/// Mux opaque canonical AV1 or HEVC single-image files as one experimental
/// `tili` image. Provide full, equal-sized tiles in stored row-major order.
/// Right and bottom edges can extend beyond the canvas. No transcoding.
pub fn mux_tiled(files: &[&[u8]], size: (u32, u32), fields: TiledFields) -> Result<Vec<u8>> {
    mux_tiled_with_properties(files, size, fields, None)
}

#[doc(hidden)]
pub fn mux_tiled_with_properties(
    files: &[&[u8]],
    size: (u32, u32),
    fields: TiledFields,
    properties: Option<&[([u8; 4], Vec<u8>)]>,
) -> Result<Vec<u8>> {
    check_inputs(files, 1)?;
    let flags = fields.bits()?;
    let first = Source::parse_overlay(files[0])?;
    let (width, height) = first.layout.visible;
    if first.fields.clap.is_some()
        || u64::from(size.0.div_ceil(width)) * u64::from(size.1.div_ceil(height))
            != files.len() as u64
    {
        return Err(Invalid("tili coverage or padded tile"));
    }
    let mut config = vec![0, 0, 0, flags];
    config.extend(width.to_be_bytes());
    config.extend(height.to_be_bytes());
    config.extend(first.kind);
    config.extend([0, 2]);
    atom(
        &mut config,
        if first.layout.av1 { b"av1C" } else { b"hvcC" },
        |out| {
            out.extend(first.fields.config);
        },
    );
    atom(&mut config, b"pixi", |out| out.extend(first.fields.pixi));
    let step = usize::from(fields.offset_bits + fields.size_bits) / 8;
    let mut data = vec![0; files.len() * step];
    let mut cursor = 0;
    for file in files {
        let tile = Source::parse_overlay(file)?;
        if tile.kind != first.kind || tile.ipco != first.ipco {
            return Err(Invalid("tili shared template"));
        }
        for (n, bits) in [
            (data.len(), fields.offset_bits),
            (tile.packet.len(), fields.size_bits),
        ] {
            if bits == 0 {
                continue;
            }
            if (n as u64).checked_shr(bits.into()).is_some_and(|v| v != 0) {
                return Err(Limit);
            }
            let count = usize::from(bits / 8);
            data[cursor..cursor + count].copy_from_slice(&(n as u64).to_be_bytes()[8 - count..]);
            cursor += count;
        }
        if data.len().checked_add(tile.packet.len()).ok_or(Limit)? > super::super::MAX_BYTES {
            return Err(Limit);
        }
        data.try_reserve(tile.packet.len()).map_err(|_| Limit)?;
        data.extend_from_slice(tile.packet);
    }
    let ispe = super::super::grid::ispe(size);
    let mut table = Properties::default();
    let mut associations = [0u16; 16];
    associations[1] = table.index(*b"tilC", &config)? | 0x8000;
    associations[2] = table.index(*b"ispe", &ispe)? | 0x8000;
    associations[3] = table.index(*b"pixi", first.fields.pixi)?;
    let mut n = 3;
    if let Some(extras) = properties {
        for (kind, payload) in extras {
            if !matches!(
                kind,
                b"colr" | b"pasp" | b"clli" | b"mdcv" | b"irot" | b"imir"
            ) {
                return Err(Unsupported("tili property"));
            }
            n += 1;
            let essential = if matches!(kind, b"irot" | b"imir") {
                0x8000
            } else {
                0
            };
            *associations.get_mut(n).ok_or(Limit)? = table.index(*kind, payload)? | essential;
        }
    } else if let Some(profile) = first.fields.colr {
        n += 1;
        associations[n] = table.index(*b"colr", profile)?;
    }
    associations[0] = n as u16;
    let image = Image {
        kind: *b"tili",
        packet: &data,
        associations,
    };
    let file = table.finish(b"mif1\0\0\0\0mif1miaf", b"tili", 1, &[], &[image])?;
    crate::ImageIndex::parse(&file)?.tiled_layout(1)?;
    Ok(file)
}
