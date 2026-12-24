// SPDX-License-Identifier: LGPL-3.0-or-later
//! A single `iovl` canvas with a shared table of coded sources.
use super::transform::Chain;
use super::{
    AV1_ALPHA, GridTransform, HEVC_ALPHA, Invalid, Item, Limit, MAX_BYTES, Properties, References,
    Result, Size, Source, dimensions, ispe, write,
};
use crate::item::{MAX_DERIVED_PIXELS, MAX_DERIVED_WORK, MAX_OVERLAY_LAYERS, OverlayLayer};

/// A canonical [`crate::SingleImage`] file and optional independent opacity
/// file. Both must have the same codec and displayed size. The monochrome
/// mask may use a different bit depth and its full-range profile is omitted.
#[derive(Clone, Copy, Debug)]
pub struct OverlayInput<'a> {
    pub color: &'a [u8],
    pub alpha: Option<&'a [u8]>,
    /// Only set for colour samples already multiplied by opacity.
    pub premultiplied: bool,
}

// A single flag widens *all* dimensions and offsets. Dimensions are
// unsigned, while both coordinates of every layer are two's complement.
fn descriptor((w, h): Size, background: [u16; 4], layers: &[OverlayLayer]) -> Vec<u8> {
    let wide = w.max(h) > u32::from(u16::MAX)
        || layers
            .iter()
            .any(|p| i16::try_from(p.x).is_err() || i16::try_from(p.y).is_err());
    let start = if wide { 0 } else { 2 };
    let mut packet = Vec::with_capacity(10 + (layers.len() + 1) * 2 * (4 - start));
    packet.extend([0, u8::from(wide)]);
    for v in background {
        packet.extend(v.to_be_bytes());
    }
    for v in [w, h]
        .into_iter()
        .chain(layers.iter().flat_map(|p| [p.x as u32, p.y as u32]))
    {
        packet.extend(&v.to_be_bytes()[start..]);
    }
    packet
}

fn pixels((w, h): Size) -> Result<u64> {
    if w == 0 || h == 0 {
        return Err(Invalid("empty overlay image"));
    }
    let count = u64::from(w) * u64::from(h);
    if count > MAX_DERIVED_PIXELS {
        return Err(Limit);
    }
    Ok(count)
}

fn coded<'a>(image: &Source<'a>, properties: &mut Properties<'a>, mask: bool) -> Result<Item<'a>> {
    let f = &image.fields;
    let av1 = image.kind == *b"av01";
    let size = properties.field(*b"ispe", f.ispe)?;
    let depth = properties.field(*b"pixi", f.pixi)?;
    let codec = 0x80 | properties.field(if av1 { *b"av1C" } else { *b"hvcC" }, f.config)?;
    let signal = if mask {
        0x80 | properties.field(*b"auxC", if av1 { AV1_ALPHA } else { HEVC_ALPHA })?
    } else if let Some(colr) = f.colr {
        properties.field(*b"colr", colr)?
    } else {
        0
    };
    let crop = if let Some(clap) = f.clap {
        0x80 | properties.field(*b"clap", clap)?
    } else {
        0
    };
    Ok(Item {
        kind: if av1 { b"av01" } else { b"hvc1" },
        packet: image.packet,
        props: [size, depth, codec, signal],
        transforms: [crop, 0, 0],
    })
}

/// Write an HEIC or AVIF overlay without re-encoding any packets. The root
/// is item 1. Layers identify the hidden entries of `sources` by file ID,
/// starting at 2. The hidden masks follow all colour items in source order.
/// Every source must be used. Repeating an ID reuses the packet.
///
/// The canvas size precedes the ordered transforms. The background is
/// stored as four full-range 16-bit RGBA components. Layers are placed
/// back to front with signed offsets, including partially or wholly
/// off-canvas positions. The first *placed* source sets the RGB depth.
/// Other colours may use lower depths and different sampling. All inputs
/// must use one codec. Matching colours and transfer functions are the
/// caller's responsibility. No colour conversion occurs during muxing.
///
/// As in libheif 1.23.7 at default limits, a single overlay has at most
/// five layers. The pixel and byte limits of [super::mux_derived] count
/// each use of a source and its mask, including fully clipped layers.
pub fn mux_overlay(
    size: (u32, u32),
    background: [u16; 4],
    sources: &[OverlayInput<'_>],
    layers: &[OverlayLayer],
    transforms: &[GridTransform],
) -> Result<Vec<u8>> {
    if layers.len() > MAX_OVERLAY_LAYERS || sources.len() > MAX_OVERLAY_LAYERS {
        return Err(Limit);
    }
    let mut work = pixels(size)?;
    let mut uses = [0usize; MAX_OVERLAY_LAYERS];
    for layer in layers {
        if layer.id < 2 || layer.id as usize - 2 >= sources.len() {
            return Err(Invalid("overlay source ID"));
        }
        uses[layer.id as usize - 2] += 1;
    }
    let first = layers.first().ok_or(Invalid("empty overlay"))?;
    if uses[..sources.len()].contains(&0) {
        return Err(Invalid("unused overlay source"));
    }
    let mut planes = Vec::with_capacity(sources.len());
    for source in sources {
        let color = Source::parse_for(source.color, true)?;
        let alpha = source.alpha.map(Source::parse).transpose()?;
        if let Some(mask) = &alpha {
            if mask.layout.chroma != 0 || mask.layout.visible != color.layout.visible {
                return Err(Invalid("overlay alpha layout"));
            }
        } else if source.premultiplied {
            return Err(Invalid("premultiplication without alpha"));
        }
        planes.push((color, alpha));
    }
    let base = &planes[first.id as usize - 2].0;
    let depth = base.layout.depth;
    let av1 = base.kind == *b"av01";
    let descriptor = descriptor(size, background, layers);
    let mut bytes = descriptor.len();
    let mut main = true;
    for ((color, mask), n) in planes.iter().zip(uses) {
        if color.layout.depth > depth {
            return Err(Invalid("overlay source exceeds canvas depth"));
        }
        for image in std::iter::once(color).chain(mask) {
            if image.kind != base.kind {
                return Err(Invalid("mixed overlay codecs"));
            }
            main &= (image.layout.chroma, image.layout.depth) == (1, 8);
            work += pixels(dimensions(image.fields.ispe, None)?)? * n as u64;
            bytes = bytes
                .checked_add(image.packet.len().checked_mul(n).ok_or(Limit)?)
                .ok_or(Limit)?;
            if work > MAX_DERIVED_WORK || bytes > MAX_BYTES {
                return Err(Limit);
            }
        }
    }

    let (chain, _, _) = Chain::new(transforms, size, 3)?;
    let canvas = ispe(size);
    let rgb = [0, 0, 0, 0, 3, depth, depth, depth];
    let mut props = Properties::default();
    let mut items = Vec::with_capacity(1 + 2 * planes.len());
    let mut refs = References::default();
    items.push(Item {
        kind: b"iovl",
        packet: &descriptor,
        props: [
            props.field(*b"ispe", &canvas)?,
            0x80 | props.field(*b"pixi", &rgb)?,
            0,
            0,
        ],
        transforms: chain.ids(&mut props)?,
    });
    refs.derived(1, layers.iter().map(|layer| layer.id as u16));
    for (color, _) in &planes {
        items.push(coded(color, &mut props, false)?);
    }
    for (i, (_, mask)) in planes.iter().enumerate() {
        if let Some(mask) = mask {
            items.push(coded(mask, &mut props, true)?);
            refs.alpha_for(i as u16 + 2, items.len() as u16, sources[i].premultiplied);
        }
    }
    write(&items, props, refs, av1, main, None)
}
