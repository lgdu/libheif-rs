// SPDX-License-Identifier: LGPL-3.0-or-later
//! Assemble a HEIF ISO 21496-1 tone-mapped alternative. Never transform
//! or reinterpret the compressed HEVC or AV1 samples.
use super::{
    AV1_ALPHA, HANDLER, HEVC_ALPHA, Invalid, Limit, MAX_BYTES, PLANAR, Result, Source, Unsupported,
    atom, dimensions,
};
use crate::{
    IsoGainMapMetadata, Nclx,
    item::{MAX_ITEMS, MAX_PROPERTIES},
};

// Continued-fraction convergents recover common ratios such as 1/3,
// 1/64 and 1/1000000. Never silently turn a small positive gamma into 0.
fn fraction(value: f64, signed: bool) -> Result<[u8; 8]> {
    let limit = match (signed, value < 0.) {
        (false, true) => return Err(Invalid("negative unsigned tmap value")),
        (false, false) => u32::MAX as u64,
        (true, true) => 1 << 31,
        (true, false) => i32::MAX as u64,
    };
    if !value.is_finite() || value.abs() > limit as f64 {
        return Err(Invalid("tmap value"));
    }
    let (mut n0, mut d0, mut n1, mut d1) = (0u64, 1u64, 1u64, 0u64);
    let mut x = value.abs();
    // Keep looking for an exact round-trip even after reaching the
    // tolerance. In particular, phone metadata often uses millionths.
    let mut candidate = None;
    loop {
        // Both prior numerators and denominators fit u32. The multiply
        // and add therefore fit u64 even at the largest partial quotient.
        let a = x as u32 as u64;
        let (n, d) = (a * n1 + n0, a * d1 + d0);
        if n > limit || d > u32::MAX as u64 {
            break;
        }
        let error = (n as f64 / d as f64 - value.abs()).abs();
        if error <= 1e-12 * value.abs() {
            let bits = if value < 0. {
                (n as u32).wrapping_neg()
            } else {
                n as u32
            };
            let mut bytes = [0; 8];
            bytes[..4].copy_from_slice(&bits.to_be_bytes());
            bytes[4..].copy_from_slice(&(d as u32).to_be_bytes());
            candidate = Some(bytes);
            if error == 0. {
                break;
            }
        }
        if x.fract() == 0. || x > u32::MAX as f64 {
            break;
        }
        (n0, d0, n1, d1) = (n1, d1, n, d);
        x = x.fract().recip();
    }
    candidate.ok_or(Invalid("tmap fraction precision"))
}

impl IsoGainMapMetadata {
    /// Encode the complete version-zero `tmap` payload including the item
    /// version. Ratios use 32-bit numerators and unsigned denominators.
    /// Reject non-finite values and ratios that cannot be represented to
    /// 1e-12 relative accuracy. A single set must repeat all three entries.
    pub fn to_tmap(&self) -> Result<Vec<u8>> {
        if !matches!(self.channels, 1 | 3) {
            return Err(Invalid("tmap channel count"));
        }
        let fields = [
            self.gain_map_min,
            self.gain_map_max,
            self.gamma,
            self.base_offset,
            self.alternate_offset,
        ];
        if self.channels == 1 && fields.iter().any(|v| *v != [v[0]; 3]) {
            return Err(Invalid("inconsistent scalar tmap parameters"));
        }
        let mut data = Vec::with_capacity(22 + 40 * self.channels as usize);
        data.extend([
            0,
            0,
            0,
            0,
            0,
            (u8::from(self.channels == 3) << 7) | (u8::from(self.use_base_colour_space) << 6),
        ]);
        for stops in [self.base_hdr_headroom, self.alternate_hdr_headroom] {
            data.extend(fraction(stops, false)?);
        }
        for c in 0..self.channels as usize {
            if self.gamma[c] <= 0. || self.gain_map_min[c] > self.gain_map_max[c] {
                return Err(Invalid("tmap gain range or gamma"));
            }
            for (k, values) in fields.iter().enumerate() {
                data.extend(fraction(values[c], k != 2)?);
            }
        }
        // Rounding may change the exact ordering of very close ratios.
        Self::parse_tmap(&data)?;
        Ok(data)
    }
}

type Size = (u32, u32);

fn ispe(size: Size) -> [u8; 12] {
    let mut bytes = [0; 12];
    bytes[4..8].copy_from_slice(&size.0.to_be_bytes());
    bytes[8..12].copy_from_slice(&size.1.to_be_bytes());
    bytes
}
fn descriptor(size: Size, columns: u32, rows: u32) -> [u8; 8] {
    let mut bytes = [0, 0, (rows - 1) as u8, (columns - 1) as u8, 0, 0, 0, 0];
    bytes[4..6].copy_from_slice(&(size.0 as u16).to_be_bytes());
    bytes[6..].copy_from_slice(&(size.1 as u16).to_be_bytes());
    bytes
}

fn check_size((w, h): Size) -> Result<()> {
    if w == 0 || h == 0 {
        return Err(Invalid("empty tone map image"));
    }
    if w.max(h) > u16::MAX as u32 || w * h > 142_606_336 {
        return Err(Limit);
    }
    Ok(())
}

/// Combine two single-image AVIF or HEIC files from this crate without
/// re-encoding. AVIF uses the original coded item as the visible base.
/// HEIC wraps the visible base in a one-tile grid. A cropped
/// gain input is also wrapped so the descriptor removes its right/bottom
/// padding before interpolation. See [mux_iso_gain_map_grid] for limits.
pub fn mux_iso_gain_map(
    base: &[u8],
    gain: &[u8],
    metadata: &IsoGainMapMetadata,
    alternate: Nclx,
) -> Result<Vec<u8>> {
    mux(&[base], None, gain, None, metadata, alternate)
}

/// Encode the item relationships for an ISO 21496-1 variant of a primary
/// grid of equally sized AV1 or HEVC tiles in row-major order. Supply the visible
/// canvas size, including any partial last row or column. Tiles must cover
/// their visible rectangle. Canonical upper-left apertures become grid
/// clipping. No additional transforms are applied.
///
/// All inputs must be canonical single images of the same codec. Use an
/// 8-bit SDR base or a 10-bit PQ/HLG base for reverse mapping.
/// Multi-tile AVIF requires tiles of at least 64×64 pixels aligned to
/// chroma subsampling. Gains are 8-bit monochrome for
/// one parameter set or 8-bit colour for three sets. The alternate NCLX
/// describes the rendered variant, not the data texture. The primary
/// remains visible to readers without tone-map support. The writer checks
/// container properties, not the contents of compressed slices. Output
/// is limited to 256 MiB, 1000 items and 100 distinct properties.
pub fn mux_iso_gain_map_grid(
    base_tiles: &[&[u8]],
    size: Size,
    gain: &[u8],
    metadata: &IsoGainMapMetadata,
    alternate: Nclx,
) -> Result<Vec<u8>> {
    mux(base_tiles, Some(size), gain, None, metadata, alternate)
}

/// Like [mux_iso_gain_map] with an independently coded alpha image. Alpha
/// must be a canonical full-range monochrome file of the same codec and
/// visible size as the base. Its depth (8, 10 or 12) is independent.
/// Set `premultiplied` only for base samples already associated with alpha.
/// The gain texture is unchanged and has no alpha of its own.
pub fn mux_iso_gain_map_with_alpha(
    base: &[u8],
    gain: &[u8],
    alpha: &[u8],
    premultiplied: bool,
    metadata: &IsoGainMapMetadata,
    alternate: Nclx,
) -> Result<Vec<u8>> {
    mux(
        &[base],
        None,
        gain,
        Some((alpha, premultiplied)),
        metadata,
        alternate,
    )
}

/// Like [mux_iso_gain_map_grid] with one alpha image covering the entire
/// visible canvas. The requirements of [mux_iso_gain_map_with_alpha] apply.
/// Right and bottom padding in HEIC alpha is clipped by a one-tile grid.
pub fn mux_iso_gain_map_grid_with_alpha(
    base_tiles: &[&[u8]],
    size: Size,
    gain: &[u8],
    alpha: &[u8],
    premultiplied: bool,
    metadata: &IsoGainMapMetadata,
    alternate: Nclx,
) -> Result<Vec<u8>> {
    mux(
        base_tiles,
        Some(size),
        gain,
        Some((alpha, premultiplied)),
        metadata,
        alternate,
    )
}

fn mux(
    base_tiles: &[&[u8]],
    grid: Option<Size>,
    gain: &[u8],
    alpha: Option<(&[u8], bool)>,
    metadata: &IsoGainMapMetadata,
    alternate: Nclx,
) -> Result<Vec<u8>> {
    if base_tiles.is_empty() || base_tiles.len() > MAX_ITEMS - 3 {
        return Err(Limit);
    }
    let first = Source::parse_for(base_tiles[0], true)?;
    let size = grid.unwrap_or(first.layout.visible);
    check_size(size)?;
    let av1 = &first.kind == b"av01";
    let direct = av1 && grid.is_none();
    let codec = if av1 { b"av01" } else { b"hvc1" };
    let config = if av1 { b"av1C" } else { b"hvcC" };
    let tmap = metadata.to_tmap()?;
    let (b, a) = (metadata.base_hdr_headroom, metadata.alternate_hdr_headroom);
    if a == b
        || b > 0. && b < a
        || a.max(b) > 7.
        || metadata.gain_map_min.iter().any(|&v| v < -32.)
        || metadata.gain_map_max.iter().any(|&v| v > 32.)
    {
        return Err(Unsupported("tone map headroom or gain range"));
    }
    if !matches!(alternate.primaries, 1 | 9 | 12)
        || !matches!(alternate.transfer, 13 | 16 | 18)
        || !matches!(alternate.matrix, 0 | 1 | 5 | 6 | 9)
    {
        return Err(Unsupported("alternate NCLX"));
    }
    let mut alt = *b"nclx\0\0\0\0\0\0\0";
    for (field, v) in alt[4..10].chunks_exact_mut(2).zip([
        alternate.primaries,
        alternate.transfer,
        alternate.matrix,
    ]) {
        field.copy_from_slice(&v.to_be_bytes());
    }
    alt[10] = u8::from(alternate.full_range) << 7;

    let gain = Source::parse(gain)?;
    let wrapped = gain.fields.clap.is_some();
    if gain.kind != first.kind
        || first.layout.chroma == 0
        || first.layout.depth != if b > a { 10 } else { 8 }
        || first.layout.depth == 10 && first.layout.planar
        || gain.layout.depth != 8
        || (gain.layout.chroma == 0) != (metadata.channels == 1)
    {
        return Err(Unsupported("tmap image format"));
    }
    let alpha = if let Some((file, premultiplied)) = alpha {
        let mask = Source::parse(file)?;
        if mask.kind != first.kind || mask.layout.chroma != 0 || mask.layout.visible != size {
            return Err(Invalid("tone map alpha layout"));
        }
        check_size(dimensions(mask.fields.ispe, None)?)?;
        Some((mask, premultiplied))
    } else {
        None
    };
    let alpha_count = alpha
        .as_ref()
        .map_or(0, |(mask, _)| 1 + usize::from(mask.fields.clap.is_some()));
    let count = base_tiles.len() + 3 + usize::from(wrapped) - usize::from(direct) + alpha_count;
    if count > MAX_ITEMS {
        return Err(Limit);
    }
    let (tw, th) = dimensions(first.fields.ispe, None)?;
    check_size((tw, th))?;
    check_size(dimensions(gain.fields.ispe, None)?)?;
    let (w, h) = size;
    let (cols, rows) = (w.div_ceil(tw), h.div_ceil(th));
    if cols > 256 || rows > 256 || (cols * rows) as usize != base_tiles.len() {
        return Err(Invalid("tmap grid coverage"));
    }
    if av1
        && base_tiles.len() > 1
        && (tw.min(th) < 64
            || first.layout.chroma != 3 && tw % 2 != 0
            || first.layout.chroma == 1 && th % 2 != 0)
    {
        return Err(Invalid("AVIF grid tile dimensions"));
    }
    let (gw, gh) = gain.layout.visible;
    let max_gain_ratio = if av1 { 2 } else { 1 };
    if w * gh != h * gw
        || gw > w * max_gain_ratio
        || w > gw * 4
        || metadata.channels == 1 && ![1, 2, 4].into_iter().any(|s| w == s * gw)
    {
        return Err(Unsupported("tone map scale"));
    }
    let base_grid = descriptor(size, cols, rows);
    let gain_grid = descriptor((gw, gh), 1, 1);
    let canvas = ispe(size);
    let gain_canvas = ispe((gw, gh));
    let mut properties = Vec::new();
    let mut prop = |kind: &'static [u8; 4], value| -> Result<u8> {
        if let Some(index) = properties.iter().position(|p| *p == (kind, value)) {
            return Ok((index + 1) as u8);
        }
        if properties.len() == MAX_PROPERTIES {
            return Err(Limit);
        }
        properties.push((kind, value));
        Ok(properties.len() as u8)
    };
    let mut items = Vec::with_capacity(count);
    let base_size = prop(b"ispe", &canvas[..])?;
    let base_colour = prop(b"colr", first.fields.colr.unwrap_or(PLANAR))?;
    let base_depth = prop(b"pixi", first.fields.pixi)?;
    let tile_size = prop(b"ispe", first.fields.ispe)?;
    if !direct {
        items.push(Item {
            kind: b"grid",
            packet: &base_grid,
            props: [base_size, base_colour, base_depth, 0],
        });
    }
    for (pos, file) in base_tiles.iter().enumerate() {
        let parsed;
        let tile = if pos == 0 {
            &first
        } else {
            parsed = Source::parse_for(file, true)?;
            &parsed
        };
        let x = pos as u32 % cols * tw;
        let y = pos as u32 / cols * th;
        if tile.kind != first.kind
            || tile.layout.chroma != first.layout.chroma
            || av1 && tile.fields.config != first.fields.config
            || tile.fields.ispe != first.fields.ispe
            || tile.fields.pixi != first.fields.pixi
            || tile.fields.colr != first.fields.colr
            || tile.layout.visible.0 < tw.min(w - x)
            || tile.layout.visible.1 < th.min(h - y)
        {
            return Err(Invalid("inconsistent tone map tiles"));
        }
        items.push(Item {
            kind: codec,
            packet: tile.packet,
            props: [
                tile_size,
                base_colour,
                base_depth,
                0x80 | prop(config, tile.fields.config)?,
            ],
        });
    }
    let gid = items.len() as u16 + 1;
    let gain_colour = prop(b"colr", gain.fields.colr.unwrap_or(PLANAR))?;
    let gain_depth = prop(b"pixi", gain.fields.pixi)?;
    items.push(Item {
        kind: codec,
        packet: gain.packet,
        props: [
            prop(b"ispe", gain.fields.ispe)?,
            gain_colour,
            gain_depth,
            0x80 | prop(config, gain.fields.config)?,
        ],
    });
    let depths = if alternate.transfer == 13 {
        &[0, 0, 0, 0, 3, 8, 8, 8]
    } else {
        &[0, 0, 0, 0, 3, 10, 10, 10]
    };
    items.push(Item {
        kind: b"tmap",
        packet: &tmap,
        props: [base_size, prop(b"colr", &alt)?, prop(b"pixi", depths)?, 0],
    });
    if wrapped {
        items.push(Item {
            kind: b"grid",
            packet: &gain_grid,
            props: [prop(b"ispe", &gain_canvas)?, gain_colour, gain_depth, 0],
        });
    }
    // The alpha is attached to the primary, after all the tmap inputs so
    // the base and gain item IDs and the ordered dimg pair remain stable.
    let alpha_grid = descriptor(size, 1, 1);
    let alpha_link = if let Some((mask, premultiplied)) = alpha {
        let aux = 0x80 | prop(b"auxC", if av1 { AV1_ALPHA } else { HEVC_ALPHA })?;
        let depth = prop(b"pixi", mask.fields.pixi)?;
        let padded = mask.fields.clap.is_some();
        // Drop the temporary colour profile. Attach essential auxC to
        // the displayed alpha image, never to its padded source tile.
        items.push(Item {
            kind: codec,
            packet: mask.packet,
            props: [
                prop(b"ispe", mask.fields.ispe)?,
                depth,
                0x80 | prop(config, mask.fields.config)?,
                if padded { 0 } else { aux },
            ],
        });
        if padded {
            items.push(Item {
                kind: b"grid",
                packet: &alpha_grid,
                props: [base_size, depth, aux, 0],
            });
        }
        Some(AlphaLink {
            id: items.len() as u16,
            padded,
            premultiplied,
        })
    } else {
        None
    };
    debug_assert_eq!(items.len(), count);
    // Monochrome HEVC alpha can require range extensions.
    let main = first.layout.chroma == 1
        && first.layout.depth == 8
        && gain.layout.chroma == 1
        && alpha_link.is_none();
    write(&items, &properties, gid, wrapped, main, alpha_link)
}

struct AlphaLink {
    id: u16,
    padded: bool,
    premultiplied: bool,
}

struct Item<'a> {
    kind: &'static [u8; 4],
    packet: &'a [u8],
    props: [u8; 4],
}

impl Item<'_> {
    fn associations(&self) -> &[u8] {
        if self.props[3] == 0 {
            &self.props[..3]
        } else {
            &self.props
        }
    }
}

fn write(
    items: &[Item<'_>],
    properties: &[(&[u8; 4], &[u8])],
    gid: u16,
    wrapped: bool,
    main: bool,
    alpha: Option<AlphaLink>,
) -> Result<Vec<u8>> {
    let count = items.len() as u16;
    let av1 = items[usize::from(gid - 1)].kind == b"av01";
    let grid = items[0].kind == b"grid";
    let mut out = Vec::new();
    let mut total = 0usize;
    for item in items {
        total = total
            .checked_add(item.packet.len())
            .filter(|&v| v <= MAX_BYTES)
            .ok_or(Limit)?;
    }
    // One allocation for the header and the compressed packets.
    let n = items.len();
    let iloc = 16 + 14 * n;
    let iinf = 14 + 21 * n;
    let alpha_refs = alpha.as_ref().map_or(0, |a| {
        1 + usize::from(a.premultiplied) + usize::from(a.padded)
    });
    let iref = 12
        + usize::from(grid) * (12 + 2 * usize::from(gid - 2))
        + 14 * (usize::from(wrapped) + alpha_refs)
        + 16;
    let ipco = properties
        .iter()
        .try_fold(8usize, |sum, p| sum.checked_add(8 + p.1.len()).ok_or(Limit))?;
    let ipma = 16
        + items
            .iter()
            .map(|i| 3 + i.associations().len())
            .sum::<usize>();
    let grpl = 36 * usize::from(av1);
    let meta = 12 + 8 + HANDLER.len() + 14 + iloc + iinf + iref + 8 + ipco + ipma + grpl;
    let length = (28 + meta + 8)
        .checked_add(total)
        .filter(|&n| n <= MAX_BYTES)
        .ok_or(Limit)?;
    out.try_reserve_exact(length).map_err(|_| Limit)?;
    let mut start = 0;
    atom(&mut out, b"ftyp", |out| {
        out.extend(if av1 {
            b"avif\0\0\0\0mif1aviftmap"
        } else if main {
            b"heic\0\0\0\0mif1heictmap"
        } else {
            b"heix\0\0\0\0mif1heixtmap"
        })
    });
    atom(&mut out, b"meta", |out| {
        out.extend([0; 4]);
        atom(out, b"hdlr", |out| out.extend(HANDLER));
        atom(out, b"pitm", |out| out.extend([0, 0, 0, 0, 0, 1]));
        atom(out, b"iloc", |out| {
            out.extend([0, 0, 0, 0, 0x44, 0]);
            out.extend(count.to_be_bytes());
            start = out.len();
            for (id, item) in (1u16..).zip(items) {
                out.extend(id.to_be_bytes());
                out.extend([0, 0, 0, 1]);
                out.extend([0; 4]);
                out.extend((item.packet.len() as u32).to_be_bytes());
            }
        });
        atom(out, b"iinf", |out| {
            out.extend([0; 4]);
            out.extend(count.to_be_bytes());
            for (id, item) in (1u16..).zip(items) {
                atom(out, b"infe", |out| {
                    let hidden = id != 1 && !(av1 && item.kind == b"tmap");
                    out.extend([2, 0, 0, u8::from(hidden)]);
                    out.extend(id.to_be_bytes());
                    out.extend([0, 0]);
                    out.extend(item.kind);
                    out.push(0);
                });
            }
        });
        atom(out, b"iref", |out| {
            out.extend([0; 4]);
            if grid {
                atom(out, b"dimg", |out| {
                    out.extend(1u16.to_be_bytes());
                    out.extend((gid - 2).to_be_bytes());
                    for id in 2..gid {
                        out.extend(id.to_be_bytes());
                    }
                });
            }
            if wrapped {
                atom(out, b"dimg", |out| {
                    out.extend((gid + 2).to_be_bytes());
                    out.extend(1u16.to_be_bytes());
                    out.extend(gid.to_be_bytes());
                });
            }
            atom(out, b"dimg", |out| {
                out.extend((gid + 1).to_be_bytes());
                out.extend(2u16.to_be_bytes());
                out.extend(1u16.to_be_bytes());
                out.extend((if wrapped { gid + 2 } else { gid }).to_be_bytes());
            });
            if let Some(a) = alpha {
                let mut link = |ty, from: u16, to: u16| {
                    atom(out, ty, |out| {
                        out.extend(from.to_be_bytes());
                        out.extend(1u16.to_be_bytes());
                        out.extend(to.to_be_bytes());
                    });
                };
                if a.padded {
                    link(b"dimg", a.id, a.id - 1);
                }
                link(b"auxl", a.id, 1);
                if a.premultiplied {
                    link(b"prem", 1, a.id);
                }
            }
        });
        atom(out, b"iprp", |out| {
            atom(out, b"ipco", |out| {
                for (kind, payload) in properties {
                    atom(out, kind, |out| out.extend(*payload));
                }
            });
            atom(out, b"ipma", |out| {
                out.extend([0; 4]);
                out.extend(u32::from(count).to_be_bytes());
                for (id, item) in (1u16..).zip(items) {
                    out.extend(id.to_be_bytes());
                    let indices = item.associations();
                    out.push(indices.len() as u8);
                    out.extend(indices);
                }
            });
        });
        if av1 {
            // AVIF readers can select the tone-mapped rendition first
            // and fall back to the independent primary.
            atom(out, b"grpl", |out| {
                atom(out, b"altr", |out| {
                    for v in [0, u32::from(count) + 1, 2, u32::from(gid) + 1, 1] {
                        out.extend(v.to_be_bytes());
                    }
                });
            });
        }
    });
    let mut pos = out.len() + 8;
    debug_assert_eq!(pos + total, length);
    atom(&mut out, b"mdat", |out| {
        for item in items {
            out[start + 6..start + 10].copy_from_slice(&(pos as u32).to_be_bytes());
            start += 14;
            out.extend_from_slice(item.packet);
            pos += item.packet.len();
        }
    });
    Ok(out)
}
