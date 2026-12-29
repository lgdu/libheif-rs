// SPDX-License-Identifier: LGPL-3.0-or-later
//! Ordered `iovl` canvases with shared coded and derived inputs.
use super::derived::{Builder as DerivedBuilder, DerivedItem};
use super::transform::Chain;
use super::{
    AV1_ALPHA, GridTransform, HEVC_ALPHA, Invalid, Item, Limit, MAX_BYTES, Properties, References,
    Result, Size, Source, dimensions, ispe, write,
};
use crate::item::{
    MAX_DERIVED_DEPTH, MAX_DERIVED_PIXELS, MAX_DERIVED_TRANSFORMS, MAX_DERIVED_WORK, MAX_ITEMS,
    MAX_OVERLAY_LAYERS, OverlayImage, OverlayLayer,
};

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
pub(crate) fn descriptor((w, h): Size, background: [u16; 4], layers: &[OverlayLayer]) -> Vec<u8> {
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
        icc: 0,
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
/// must use one codec. Source NCLX profiles are preserved without colour
/// conversion. Use matching primaries and transfer functions for readers
/// that composite directly on the stored colour values.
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
    if sources.len() > MAX_OVERLAY_LAYERS {
        return Err(Limit);
    }
    let mut items = Vec::with_capacity(1 + sources.len());
    items.push(OverlayItem::Canvas {
        size,
        background,
        layers,
        transforms,
    });
    items.extend(sources.iter().copied().map(OverlayItem::Coded));
    mux_overlay_graph(&items)
}

/// One entry of [mux_overlay_graph]. File IDs start at 1 in slice order.
#[derive(Clone, Copy, Debug)]
pub enum OverlayItem<'a> {
    /// Independent compressed image with optional monochrome alpha.
    Coded(OverlayInput<'a>),
    /// Grid or identity graph as in [super::mux_derived]. Use
    /// [mux_overlay_graph_with_alpha] for independent coverage. Each
    /// graph has its own local, one-based IDs. Place its root repeatedly
    /// using this entry's overlay ID, including from different canvases.
    Derived(&'a [DerivedItem<'a>]),
    /// Place inputs in order, then transform the completed canvas.
    Canvas {
        /// Width and height before the canvas operations.
        size: (u32, u32),
        /// Full-range 16-bit RGBA.
        background: [u16; 4],
        /// Direct child IDs with signed positions. Reuse is allowed.
        layers: &'a [OverlayLayer],
        transforms: &'a [GridTransform],
    },
}

enum Plan<'a> {
    Derived {
        color: Box<DerivedBuilder<'a>>,
        mask: Option<(Box<DerivedBuilder<'a>>, bool)>,
    },
    Coded {
        color: Source<'a>,
        mask: Option<Box<Source<'a>>>,
        premultiplied: bool,
    },
    Canvas {
        size: [u8; 12],
        rgb: [u8; 8],
        packet: Vec<u8>,
        layers: &'a [OverlayLayer],
        chain: Chain,
    },
}

struct Builder<'a> {
    items: &'a [OverlayItem<'a>],
    plans: Vec<Option<Plan<'a>>>,
    masks: &'a [(u32, &'a [DerivedItem<'a>], bool)],
    profiled: Vec<bool>,
    path: Vec<u32>,
    kind: Option<[u8; 4]>,
    main: bool,
    visits: usize,
    pixels: u64,
    bytes: usize,
}

impl Builder<'_> {
    fn charge(&mut self, visits: usize, pixels: u64, bytes: usize) -> Result<()> {
        self.visits += visits;
        self.pixels += pixels;
        self.bytes = self.bytes.checked_add(bytes).ok_or(Limit)?;
        if self.visits > MAX_ITEMS || self.pixels > MAX_DERIVED_WORK || self.bytes > MAX_BYTES {
            return Err(Limit);
        }
        Ok(())
    }

    fn codec(&mut self, image: &Source<'_>) -> Result<()> {
        if self
            .kind
            .replace(image.kind)
            .is_some_and(|kind| kind != image.kind)
        {
            return Err(Invalid("mixed overlay codecs"));
        }
        self.main &= (image.layout.chroma, image.layout.depth) == (1, 8);
        Ok(())
    }

    // Charge every placement, even if it reuses an already planned graph.
    // Canvas operations count on the same path as their input transforms.
    fn visit(&mut self, id: u32, ops: usize) -> Result<u8> {
        if id == 0 || id as usize > self.items.len() || self.path.contains(&id) {
            return Err(Invalid("overlay source ID"));
        }
        let pos = id as usize - 1;
        let (plan, depth) = match self.items[pos] {
            OverlayItem::Derived(items) => {
                let (color, mask) = match self.plans[pos].take() {
                    Some(Plan::Derived { color, mask }) => (color, mask),
                    _ => {
                        let color = Box::new(DerivedBuilder::overlay(items, self.profiled[pos])?);
                        let mask = if let Some(&(_, alpha, prem)) =
                            self.masks.iter().find(|m| m.0 == id)
                        {
                            Some((Box::new(color.alpha(alpha)?), prem))
                        } else {
                            None
                        };
                        (color, mask)
                    }
                };
                for graph in std::iter::once(&color).chain(mask.iter().map(|(m, _)| m)) {
                    if graph.depth + self.path.len() > MAX_DERIVED_DEPTH
                        || graph.transforms + ops > MAX_DERIVED_TRANSFORMS
                    {
                        return Err(Limit);
                    }
                    self.codec(&graph.first)?;
                    self.charge(graph.visits, graph.pixels, graph.bytes)?;
                }
                let depth = color.first.layout.depth;
                (Plan::Derived { color, mask }, depth)
            }
            OverlayItem::Coded(source) => {
                let color = Source::parse_overlay_with_icc(source.color, self.profiled[pos])?;
                let mask = source.alpha.map(Source::parse).transpose()?;
                if let Some(mask) = &mask {
                    if mask.layout.chroma != 0 || mask.layout.visible != color.layout.visible {
                        return Err(Invalid("overlay alpha layout"));
                    }
                } else if source.premultiplied {
                    return Err(Invalid("premultiplication without alpha"));
                }
                for image in std::iter::once(&color).chain(&mask) {
                    self.codec(image)?;
                    let size = dimensions(image.fields.ispe, None)?;
                    self.charge(1, pixels(size)?, image.packet.len())?;
                }
                let depth = color.layout.depth;
                (
                    Plan::Coded {
                        color,
                        mask: mask.map(Box::new),
                        premultiplied: source.premultiplied,
                    },
                    depth,
                )
            }
            OverlayItem::Canvas {
                size,
                background,
                layers,
                transforms,
            } => {
                if self.path.len() == OverlayImage::MAX_NESTING || layers.len() > MAX_OVERLAY_LAYERS
                {
                    return Err(Limit);
                }
                let (first, rest) = layers.split_first().ok_or(Invalid("empty overlay"))?;
                let packet = descriptor(size, background, layers);
                self.charge(1, pixels(size)?, packet.len())?;
                let (chain, _, _) = Chain::new(transforms, size, 3)?;
                self.path.push(id);
                let ops = ops + transforms.len();
                let depth = self.visit(first.id, ops)?;
                for layer in rest {
                    if self.visit(layer.id, ops)? > depth {
                        return Err(Invalid("overlay source exceeds canvas depth"));
                    }
                }
                self.path.pop();
                (
                    Plan::Canvas {
                        size: ispe(size),
                        rgb: [0, 0, 0, 0, 3, depth, depth, depth],
                        packet,
                        layers,
                        chain,
                    },
                    depth,
                )
            }
        };
        self.plans[pos] = Some(plan);
        Ok(depth)
    }
}

/// Write a graph of HEIC or AVIF overlays from canonical single-image files.
/// The first item must be a canvas. Every input must be reachable from it.
/// All other items are hidden. Item IDs follow the input order. A derived
/// root keeps its overlay ID. Descendants follow the input table in graph
/// order, then masks in source order. A shared child is written only once.
///
/// Up to three canvases may occur on each path, with at most five placements
/// per canvas. Each canvas derives its own bit depth from its first input.
/// Opaque derived inputs follow the topology and geometry constraints
/// of [super::mux_derived]. Their coded leaves must agree on the colour
/// description within each graph. The 32-level and 32-transform limits
/// include the enclosing canvases. Other requirements are as in [mux_overlay].
pub fn mux_overlay_graph(items: &[OverlayItem<'_>]) -> Result<Vec<u8>> {
    mux_overlay_graph_with_alpha(items, &[])
}

/// Like [mux_overlay_graph], with independent monochrome alpha graphs for
/// [OverlayItem::Derived] layers. Each tuple gives the one-based overlay
/// input ID, a graph of locally numbered mask items, and whether the colour
/// samples are already premultiplied. The two displayed sizes must agree.
/// A mask applies once per placement, after both graphs' transforms. Both
/// graphs count towards the expanded work limits on every placement.
pub fn mux_overlay_graph_with_alpha(
    items: &[OverlayItem<'_>],
    masks: &[(u32, &[DerivedItem<'_>], bool)],
) -> Result<Vec<u8>> {
    mux_overlay_graph_with_icc(items, masks, &[])
}

/// Write an overlay with optional, independent RGB ICC profiles on canvases,
/// coded inputs and the roots of derived inputs. The first item has ID 1.
/// Each profile is the complete ICC file, without a HEIF `prof` prefix. It
/// describes the RGB values after decoding the item's YCbCr matrix. An
/// existing NCLX property is preserved. Use unspecified transfer (2) for
/// a custom ICC curve. Mask items cannot be targeted.
///
/// Validates the RGB profile directory without interpreting rendering intent.
/// A renderer can reject unsupported tags or conflicts with NCLX. Identical
/// profiles share one property. Distinct canvases retain their own signals.
pub fn mux_overlay_graph_with_icc(
    items: &[OverlayItem<'_>],
    masks: &[(u32, &[DerivedItem<'_>], bool)],
    profiles: &[(u32, &[u8])],
) -> Result<Vec<u8>> {
    if items.len() > MAX_ITEMS || masks.len() > MAX_ITEMS || profiles.len() > MAX_ITEMS {
        return Err(Limit);
    }
    for (pos, &(id, _, _)) in masks.iter().enumerate() {
        if id == 0
            || !matches!(items.get(id as usize - 1), Some(OverlayItem::Derived(_)))
            || masks[..pos].iter().any(|m| m.0 == id)
        {
            return Err(Invalid("overlay alpha target"));
        }
    }
    if !matches!(items.first(), Some(OverlayItem::Canvas { .. })) {
        return Err(Invalid("expected an overlay primary"));
    }
    let mut profiled = vec![false; items.len()];
    for &(id, _) in profiles {
        let slot = id.wrapping_sub(1) as usize;
        if slot >= items.len() || std::mem::replace(&mut profiled[slot], true) {
            return Err(Invalid("overlay ICC target"));
        }
    }
    let mut builder = Builder {
        items,
        profiled,
        masks,
        plans: (0..items.len()).map(|_| None).collect(),
        path: Vec::with_capacity(OverlayImage::MAX_NESTING),
        kind: None,
        main: true,
        visits: 0,
        pixels: 0,
        bytes: 0,
    };
    builder.visit(1, 0)?;
    let mut payloads = std::collections::HashMap::new();
    for &(_, profile) in profiles {
        let size = profile.len().checked_add(4).ok_or(Limit)?;
        builder.charge(0, 0, size)?;
        if let std::collections::hash_map::Entry::Vacant(entry) = payloads.entry(profile) {
            crate::RgbIccProfile::parse(profile).ok_or(Invalid("overlay ICC profile"))?;
            let mut payload = Vec::new();
            payload.try_reserve_exact(size).map_err(|_| Limit)?;
            payload.extend_from_slice(b"prof");
            payload.extend_from_slice(profile);
            entry.insert(payload);
        }
    }
    let mut props = Properties::default();
    let mut output = Vec::with_capacity(items.len());
    let mut children = Vec::new();
    let mut refs = References::default();
    for (id, plan) in (1u16..).zip(&builder.plans) {
        let item = match plan.as_ref().ok_or(Invalid("unused overlay source"))? {
            Plan::Coded { color, .. } => coded(color, &mut props, false)?,
            Plan::Derived { color: graph, .. } => {
                let first_child = (items.len() + children.len() + 1) as u16;
                let mut root = None;
                graph.emit(id, first_child, &mut props, &mut refs, |item| {
                    if root.is_none() {
                        root = Some(item);
                    } else {
                        children.push(item);
                    }
                })?;
                root.ok_or(Invalid("empty derived overlay input"))?
            }
            Plan::Canvas {
                size,
                rgb,
                packet,
                layers,
                chain,
            } => {
                refs.derived(id, layers.iter().map(|layer| layer.id as u16));
                Item {
                    kind: b"iovl",
                    packet,
                    props: [
                        props.field(*b"ispe", size)?,
                        0x80 | props.field(*b"pixi", rgb)?,
                        0,
                        0,
                    ],
                    icc: 0,
                    transforms: chain.ids(&mut props)?,
                }
            }
        };
        output.push(item);
    }
    for &(id, profile) in profiles {
        output[id as usize - 1].icc = props.field(*b"colr", &payloads[profile])?;
    }
    output.append(&mut children);
    for (id, plan) in (1u16..).zip(&builder.plans) {
        let mask_id = output.len() as u16 + 1;
        let prem = match plan {
            Some(Plan::Coded {
                mask: Some(mask),
                premultiplied,
                ..
            }) => {
                output.push(coded(mask, &mut props, true)?);
                *premultiplied
            }
            Some(Plan::Derived {
                mask: Some((mask, premultiplied)),
                ..
            }) => {
                mask.emit(mask_id, mask_id + 1, &mut props, &mut refs, |item| {
                    output.push(item)
                })?;
                *premultiplied
            }
            _ => continue,
        };
        refs.alpha_for(id, mask_id, prem);
    }
    write(
        &output,
        props,
        refs,
        builder.kind == Some(*b"av01"),
        builder.main,
        None,
    )
}
