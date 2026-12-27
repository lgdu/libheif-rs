// SPDX-License-Identifier: LGPL-3.0-or-later
use super::{
    AV1_ALPHA, HEVC_ALPHA, Image, Invalid, Limit, Properties, Result, Source, atom, check_inputs,
};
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
    write(files, size, fields, properties, None)
}

/// Write two identically tiled items. The mask packets must be monochrome
/// and share the colour item's codec and tile size. Bit depths may differ.
/// Set `premultiplied` only for colour data already multiplied by alpha.
pub fn mux_tiled_with_alpha(
    files: &[&[u8]],
    masks: &[&[u8]],
    size: (u32, u32),
    fields: TiledFields,
    premultiplied: bool,
) -> Result<Vec<u8>> {
    write(files, size, fields, None, Some((masks, premultiplied)))
}

type Extras<'a> = &'a [([u8; 4], Vec<u8>)];

#[doc(hidden)]
pub fn mux_tiled_alpha_with_properties(
    files: &[&[u8]],
    masks: &[&[u8]],
    size: (u32, u32),
    fields: TiledFields,
    premultiplied: bool,
    properties: Extras<'_>,
) -> Result<Vec<u8>> {
    write(
        files,
        size,
        fields,
        Some(properties),
        Some((masks, premultiplied)),
    )
}

struct Packets<'a> {
    first: Source<'a>,
    config: Vec<u8>,
    data: Vec<u8>,
}

fn packets<'a>(
    files: &[&'a [u8]],
    size: (u32, u32),
    fields: TiledFields,
    budget: usize,
) -> Result<Packets<'a>> {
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
        if data.len().checked_add(tile.packet.len()).ok_or(Limit)? > budget {
            return Err(Limit);
        }
        data.try_reserve(tile.packet.len()).map_err(|_| Limit)?;
        data.extend_from_slice(tile.packet);
    }
    Ok(Packets {
        first,
        config,
        data,
    })
}

fn image<'a>(
    table: &mut Properties<'a>,
    source: &'a Packets<'a>,
    ispe: &'a [u8],
    properties: Option<Extras<'a>>,
    alpha: bool,
) -> Result<Image<'a, 16>> {
    let Packets {
        first,
        config,
        data,
    } = source;
    let mut associations = [0u16; 16];
    associations[1] = table.index(*b"tilC", config)? | 0x8000;
    associations[2] = table.index(*b"ispe", ispe)? | 0x8000;
    associations[3] = table.index(*b"pixi", first.fields.pixi)?;
    let mut n = 3;
    if alpha {
        n += 1;
        associations[n] = table.index(
            *b"auxC",
            if first.layout.av1 {
                AV1_ALPHA
            } else {
                HEVC_ALPHA
            },
        )? | 0x8000;
    }
    if let Some(extras) = properties {
        for (kind, payload) in extras {
            if !matches!(
                kind,
                b"colr" | b"pasp" | b"clli" | b"mdcv" | b"irot" | b"imir"
            ) {
                return Err(Unsupported("tili property"));
            }
            if alpha && !matches!(kind, b"irot" | b"imir") {
                continue;
            }
            n += 1;
            let essential = if matches!(kind, b"irot" | b"imir") {
                0x8000
            } else {
                0
            };
            *associations.get_mut(n).ok_or(Limit)? = table.index(*kind, payload)? | essential;
        }
    } else if let Some(profile) = first.fields.colr.filter(|_| !alpha) {
        n += 1;
        associations[n] = table.index(*b"colr", profile)?;
    }
    associations[0] = n as u16;
    Ok(Image {
        kind: *b"tili",
        packet: data,
        associations,
    })
}

fn write(
    files: &[&[u8]],
    size: (u32, u32),
    fields: TiledFields,
    properties: Option<Extras<'_>>,
    alpha: Option<(&[&[u8]], bool)>,
) -> Result<Vec<u8>> {
    let color = packets(files, size, fields, super::super::MAX_BYTES)?;
    let ispe = super::super::grid::ispe(size);
    let mut table = Properties::default();
    let mut images = vec![image(&mut table, &color, &ispe, properties, false)?];
    let mut refs = Vec::new();
    let mask;
    if let Some((masks, premultiplied)) = alpha {
        if masks.len() != files.len() {
            return Err(Invalid("tili alpha tile count"));
        }
        let budget = super::super::MAX_BYTES
            .checked_sub(color.data.len())
            .ok_or(Limit)?;
        mask = packets(masks, size, fields, budget)?;
        if color.first.kind != mask.first.kind
            || mask.first.layout.chroma != 0
            || color.first.layout.visible != mask.first.layout.visible
        {
            return Err(Invalid("tili alpha layout"));
        }
        images.push(image(&mut table, &mask, &ispe, properties, true)?);
        refs.push((*b"auxl", 2, 1));
        if premultiplied {
            refs.push((*b"prem", 1, 2));
        }
    }
    let file = table.finish(b"mif1\0\0\0\0mif1miaf", b"tili", 1, &refs, &images)?;
    crate::ImageIndex::parse(&file)?.tiled_layout(1)?;
    Ok(file)
}
