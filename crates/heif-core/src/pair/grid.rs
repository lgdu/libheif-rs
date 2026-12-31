// SPDX-License-Identifier: LGPL-3.0-or-later
//! Shared derived image metadata for stills and ISO gain maps.
use super::collection::Properties;
use super::{
    AV1_ALPHA, HANDLER, HEVC_ALPHA, Invalid, Limit, MAX_BYTES, PLANAR, Result, Source, atom,
    dimensions,
};
use crate::item::{MAX_DERIVED_PIXELS, MAX_ITEMS};
use crate::{IsoPresentation, IsoRendition};
mod derived;
pub(super) mod overlay;
mod transform;
pub use derived::{
    DerivedItem, mux_derived, mux_derived_with_apple_gain_map, mux_derived_with_auxiliaries,
    mux_derived_with_graphs, mux_derived_with_presentation, mux_derived_with_scaled_alpha,
};
pub use overlay::{
    OverlayInput, OverlayItem, mux_overlay, mux_overlay_graph, mux_overlay_graph_with_alpha,
    mux_overlay_graph_with_icc,
};
pub use transform::GridTransform;
pub(super) use transform::{Chain, Transforms};

pub(super) type Size = (u32, u32);

pub(super) fn ispe(size: Size) -> [u8; 12] {
    let mut bytes = [0; 12];
    bytes[4..8].copy_from_slice(&size.0.to_be_bytes());
    bytes[8..12].copy_from_slice(&size.1.to_be_bytes());
    bytes
}

pub(super) fn descriptor(size: Size, columns: u32, rows: u32) -> [u8; 8] {
    let mut bytes = [0, 0, (rows - 1) as u8, (columns - 1) as u8, 0, 0, 0, 0];
    bytes[4..6].copy_from_slice(&(size.0 as u16).to_be_bytes());
    bytes[6..].copy_from_slice(&(size.1 as u16).to_be_bytes());
    bytes
}

pub(super) fn check_size((w, h): Size) -> Result<()> {
    if w == 0 || h == 0 {
        return Err(Invalid("empty image"));
    }
    if w.max(h) > u16::MAX as u32 || u64::from(w) * u64::from(h) > MAX_DERIVED_PIXELS {
        return Err(Limit);
    }
    Ok(())
}

/// A single-level grid's clipping bounds and ordered display operations.
/// The same view can be applied to coded tiles with or without a gain map.
#[derive(Clone, Copy, Debug)]
pub struct GridView<'a> {
    /// Canvas dimensions before the canvas operations.
    pub size: (u32, u32),
    /// Operations on the assembled canvas.
    pub canvas: &'a [GridTransform],
    /// Empty, or one sequence per tile in row-major order. These operations
    /// apply to the entire padded source tile before placement on the grid.
    pub tiles: &'a [&'a [GridTransform]],
}

impl GridView<'_> {
    /// A grid with no transformative properties.
    pub fn new(size: (u32, u32)) -> Self {
        Self {
            size,
            canvas: &[],
            tiles: &[],
        }
    }
}

/// Wrap canonical single-image files in a row-major HEIC or AVIF grid.
/// The first file determines the codec and coded tile dimensions. Tiles
/// must share coded size, sampling, depth and colour description. An
/// upper-left clean aperture can be removed if the resulting grid crops
/// away all padding. The coded samples are not inspected or transcoded.
///
/// AVIF grid tiles are at least 64×64. Both coded tiles and the visible
/// canvas must have even dimensions along subsampled axes.
/// Each canvas axis fits 16 bits. At most 256 rows and 256 columns,
/// 1000 items including grids, 100 properties and 256 MiB per file.
pub fn mux_grid(tiles: &[&[u8]], size: Size) -> Result<Vec<u8>> {
    mux_grid_with_transforms(tiles, GridView::new(size), None)
}

/// Like [mux_grid], with a matching grid of full-range monochrome masks.
/// The independent coverage depth can be 8, 10 or 12 bits. For libavif
/// interoperability use the colour depth. Set `premultiplied` only for
/// already associated colour samples.
pub fn mux_grid_with_alpha(
    tiles: &[&[u8]],
    size: Size,
    alpha_tiles: &[&[u8]],
    premultiplied: bool,
) -> Result<Vec<u8>> {
    mux_grid_with_transforms(
        tiles,
        GridView::new(size),
        Some((alpha_tiles, premultiplied)),
    )
}

/// Like [mux_grid] or [mux_grid_with_alpha], with ordered transformations
/// on the canvas and optionally each tile. Pass an empty child list or
/// one slice per tile in stored row-major order. A matching alpha grid
/// always receives the same properties. No pixels are re-encoded.
///
/// Tile operations act on complete coded tiles before grid clipping.
/// Transformed tiles must retain a common sampling and dimensions that
/// cover the original grid with the same number of rows and columns.
/// Supply uncropped source files when specifying tile transformations.
/// Canvas operations are applied to the assembled `size` in slice order.
pub fn mux_grid_with_transforms(
    tiles: &[&[u8]],
    view: GridView<'_>,
    alpha: Option<(&[&[u8]], bool)>,
) -> Result<Vec<u8>> {
    let GridView {
        size,
        canvas: canvas_ops,
        tiles: tile_ops,
    } = view;
    if tiles.is_empty() {
        return Err(Invalid("empty grid"));
    }
    let planes = if alpha.is_some() { 2 } else { 1 };
    if tiles.len() >= MAX_ITEMS / planes {
        return Err(Limit);
    }
    let color = Tiles::new(tiles, Source::parse_for(tiles[0], true)?, size)?;
    let av1 = &color.first.kind == b"av01";
    // MIAF §7.3.11.4.2 also constrains the displayed dimensions. A
    // compressed-input muxer cannot resample as the pixel encoder can.
    let chroma = color.first.layout.chroma;
    if av1 && (!aligned(chroma, size) || !color.valid_avif_tile()) {
        return Err(Invalid("AVIF grid chroma alignment"));
    }
    let transforms = Transforms::new(&color, canvas_ops, tile_ops)?;
    let miaf_grid =
        aligned(chroma, size) && color.valid_avif_tile() && color.first.layout.depth <= 10;
    let canvas = ispe(size);
    let descriptor = color.descriptor();
    let mut properties = Properties::default();
    let mut items = Vec::with_capacity((1 + tiles.len()) * planes);
    let mut refs = References::default();
    let base_size = properties.field(*b"ispe", &canvas)?;
    let profile = properties.field(*b"colr", color.first.fields.colr.unwrap_or(PLANAR))?;
    let depth = properties.field(*b"pixi", color.first.fields.pixi)?;
    items.push(Item {
        icc: 0,
        transforms: [0; 3],
        kind: b"grid",
        packet: &descriptor,
        props: [base_size, profile, depth, 0],
    });
    color.append(&mut items, &mut properties, Some(profile), depth, tile_ops)?;
    transforms.attach(&mut items, &mut properties)?;
    let end = items.len() as u16 + 1;
    refs.derived(1, 2..end);
    if let Some((masks, premultiplied)) = alpha {
        if masks.len() != tiles.len() {
            return Err(Invalid("grid alpha tile count"));
        }
        let mask = Tiles::new(masks, Source::parse(masks[0])?, size)?;
        if mask.first.kind != color.first.kind
            || mask.first.layout.chroma != 0
            || mask.tile != color.tile
        {
            return Err(Invalid("grid alpha layout"));
        }
        let depth = properties.field(*b"pixi", mask.first.fields.pixi)?;
        let aux = 0x80 | properties.field(*b"auxC", if av1 { AV1_ALPHA } else { HEVC_ALPHA })?;
        items.push(Item {
            icc: 0,
            transforms: [0; 3],
            kind: b"grid",
            packet: &descriptor,
            props: [base_size, depth, aux, 0],
        });
        mask.append(&mut items, &mut properties, None, depth, tile_ops)?;
        transforms.attach(&mut items[usize::from(end - 1)..], &mut properties)?;
        refs.derived(end, end + 1..items.len() as u16 + 1);
        refs.alpha(end, premultiplied);
    }
    let ftyp = if av1 {
        &b"avif\0\0\0\0mif1avif"[..]
    } else {
        properties
            .ordered()
            .iter()
            .filter(|p| &p.kind == b"hvcC")
            .map(|p| crate::hevc_brand::Profile::for_image(p.payload))
            .reduce(crate::hevc_brand::Profile::combine)
            .ok_or(Invalid("missing grid hvcC"))?
            .ftyp(miaf_grid)
    };
    write_with_ftyp(&items, properties, refs, av1, ftyp, None)
}

pub(crate) fn aligned(chroma: u8, (w, h): Size) -> bool {
    match chroma {
        1 => (w | h) & 1 == 0,
        2 => w & 1 == 0,
        _ => true,
    }
}

pub(super) struct Tiles<'a> {
    pub(super) first: Source<'a>,
    files: &'a [&'a [u8]],
    size: Size,
    tile: Size,
    cols: u32,
    rows: u32,
}

impl<'a> Tiles<'a> {
    pub(super) fn new(files: &'a [&'a [u8]], first: Source<'a>, size: Size) -> Result<Self> {
        check_size(size)?;
        let (tw, th) = dimensions(first.fields.ispe, None)?;
        check_size((tw, th))?;
        let (w, h) = size;
        let (cols, rows) = (w.div_ceil(tw), h.div_ceil(th));
        if cols > 256 || rows > 256 || (cols * rows) as usize != files.len() {
            return Err(Invalid("grid coverage"));
        }
        Ok(Self {
            first,
            files,
            size,
            tile: (tw, th),
            cols,
            rows,
        })
    }

    pub(super) fn valid_avif_tile(&self) -> bool {
        self.tile.0.min(self.tile.1) >= 64 && aligned(self.first.layout.chroma, self.tile)
    }

    pub(super) fn descriptor(&self) -> [u8; 8] {
        descriptor(self.size, self.cols, self.rows)
    }

    pub(super) fn append(
        &self,
        items: &mut Vec<Item<'a>>,
        properties: &mut Properties<'a>,
        color: Option<u8>,
        depth: u8,
        transforms: &[&[GridTransform]],
    ) -> Result<()> {
        let first = &self.first;
        let (w, h) = self.size;
        let (tw, th) = self.tile;
        let av1 = &first.kind == b"av01";
        let codec = if av1 { b"av01" } else { b"hvc1" };
        let config = if av1 { b"av1C" } else { b"hvcC" };
        let tile_size = properties.field(*b"ispe", first.fields.ispe)?;
        for (pos, file) in self.files.iter().enumerate() {
            let parsed;
            let tile = if pos == 0 {
                first
            } else {
                parsed = Source::parse_for(file, true)?;
                &parsed
            };
            let x = pos as u32 % self.cols * tw;
            let y = pos as u32 / self.cols * th;
            if tile.kind != first.kind
                || transforms.get(pos).is_some_and(|ops| !ops.is_empty())
                    && tile.layout.visible != self.tile
                || tile.layout.chroma != first.layout.chroma
                || av1 && tile.fields.config != first.fields.config
                || tile.fields.ispe != first.fields.ispe
                || tile.fields.pixi != first.fields.pixi
                || tile.fields.colr != first.fields.colr
                || tile.layout.visible.0 < tw.min(w - x)
                || tile.layout.visible.1 < th.min(h - y)
            {
                return Err(Invalid("inconsistent grid tiles"));
            }

            let codec_prop = 0x80 | properties.field(*config, tile.fields.config)?;
            items.push(Item {
                icc: 0,
                transforms: [0; 3],
                kind: codec,
                packet: tile.packet,
                props: if let Some(profile) = color {
                    [tile_size, profile, depth, codec_prop]
                } else {
                    [tile_size, depth, codec_prop, 0]
                },
            });
        }
        Ok(())
    }
}

#[derive(Default)]
pub(super) struct References(Vec<u8>);
impl References {
    pub(super) fn derived(&mut self, from: u16, targets: impl ExactSizeIterator<Item = u16>) {
        atom(&mut self.0, b"dimg", |out| {
            out.extend(from.to_be_bytes());
            out.extend((targets.len() as u16).to_be_bytes());
            for id in targets {
                out.extend(id.to_be_bytes());
            }
        });
    }

    pub(super) fn alpha(&mut self, id: u16, premultiplied: bool) {
        self.alpha_for(1, id, premultiplied);
    }

    fn alpha_for(&mut self, color: u16, id: u16, premultiplied: bool) {
        self.link(b"auxl", id, color);
        if premultiplied {
            self.link(b"prem", color, id);
        }
    }

    fn link(&mut self, ty: &[u8; 4], from: u16, to: u16) {
        atom(&mut self.0, ty, |out| {
            out.extend(from.to_be_bytes());
            out.extend(1u16.to_be_bytes());
            out.extend(to.to_be_bytes());
        });
    }
}

pub(super) struct Item<'a> {
    pub(super) kind: &'static [u8; 4],
    pub(super) packet: &'a [u8],
    pub(super) props: [u8; 4],
    // An RGB profile may coexist with the NCLX coding description.
    pub(super) icc: u8,
    pub(super) transforms: [u8; 3],
}

impl Item<'_> {
    fn associations(&self, display: [u8; 3]) -> impl Iterator<Item = u8> {
        self.props
            .into_iter()
            .chain([self.icc])
            .chain(display)
            .chain(self.transforms)
            .filter(|&v| v != 0)
    }
}

pub(super) fn write(
    items: &[Item<'_>],
    properties: Properties<'_>,
    refs: References,
    av1: bool,
    main: bool,
    tmap: Option<(u16, IsoPresentation<'_>)>,
) -> Result<Vec<u8>> {
    let ftyp: &[u8] = if av1 {
        b"avif\0\0\0\0mif1aviftmap"
    } else if main {
        b"heic\0\0\0\0mif1heictmap"
    } else {
        b"heix\0\0\0\0mif1heixtmap"
    };
    let ftyp = if tmap.is_some() { ftyp } else { &ftyp[..16] };
    write_with_ftyp(items, properties, refs, av1, ftyp, tmap)
}

fn write_with_ftyp(
    items: &[Item<'_>],
    properties: Properties<'_>,
    refs: References,
    av1: bool,
    ftyp: &[u8],
    tmap: Option<(u16, IsoPresentation<'_>)>,
) -> Result<Vec<u8>> {
    let count = items.len() as u16;
    let (tone_id, presentation) = tmap.unwrap_or_default();
    let order = presentation
        .preferred
        .or_else(|| (av1 && tmap.is_some()).then_some(IsoRendition::Alternate));
    let [base, alternate] = presentation.encode()?;
    let mut properties = properties;
    let base = base.attach(&mut properties)?;
    let alternate = alternate.attach(&mut properties)?;
    let display = |id| match id {
        1 => base,
        _ if id == tone_id => alternate,
        _ => [0; 3],
    };
    let properties = properties.ordered();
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
    // An identity image has no item data. Omit its location entirely:
    // a zero extent length would instead refer to the end of the file.
    let located = || (1u16..).zip(items).filter(|(_, item)| item.kind != b"iden");
    let locations = located().count();
    let iloc = 16 + 14 * locations;
    // The only metadata emitted by this writer is Apple gain-map XMP.
    const XMP_TYPE: &[u8] = b"application/rdf+xml\0\0";
    let images = || (1u16..).zip(items).filter(|(_, item)| item.kind != b"mime");
    let image_count = images().count();
    let iinf = 14 + 21 * n + (n - image_count) * XMP_TYPE.len();
    let iref = 12 + refs.0.len();
    let ipco = properties.iter().try_fold(8usize, |sum, p| {
        sum.checked_add(8 + p.payload.len()).ok_or(Limit)
    })?;
    let ipma = 16
        + images()
            .map(|(id, i)| 3 + i.associations(display(id)).count())
            .sum::<usize>();
    let grpl = 36 * usize::from(order.is_some());
    let meta = 12 + 8 + HANDLER.len() + 14 + iloc + iinf + iref + 8 + ipco + ipma + grpl;
    let length = (8 + ftyp.len() + meta + 8)
        .checked_add(total)
        .filter(|&n| n <= MAX_BYTES)
        .ok_or(Limit)?;
    out.try_reserve_exact(length).map_err(|_| Limit)?;
    let mut start = 0;
    atom(&mut out, b"ftyp", |out| out.extend(ftyp));
    atom(&mut out, b"meta", |out| {
        out.extend([0; 4]);
        atom(out, b"hdlr", |out| out.extend(HANDLER));
        atom(out, b"pitm", |out| out.extend([0, 0, 0, 0, 0, 1]));
        atom(out, b"iloc", |out| {
            out.extend([0, 0, 0, 0, 0x44, 0]);
            out.extend((locations as u16).to_be_bytes());
            start = out.len();
            for (id, item) in located() {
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
                    let hidden = id != 1 && !(order.is_some() && id == tone_id);
                    out.extend([2, 0, 0, u8::from(hidden)]);
                    out.extend(id.to_be_bytes());
                    out.extend([0, 0]);
                    out.extend(item.kind);
                    out.push(0);
                    if item.kind == b"mime" {
                        out.extend(XMP_TYPE);
                    }
                });
            }
        });
        atom(out, b"iref", |out| {
            out.extend([0; 4]);
            out.extend(refs.0);
        });
        atom(out, b"iprp", |out| {
            atom(out, b"ipco", |out| {
                for property in properties {
                    atom(out, &property.kind, |out| out.extend(property.payload));
                }
            });
            atom(out, b"ipma", |out| {
                out.extend([0; 4]);
                out.extend((image_count as u32).to_be_bytes());
                for (id, item) in images() {
                    out.extend(id.to_be_bytes());
                    out.push(item.associations(display(id)).count() as u8);
                    out.extend(item.associations(display(id)));
                }
            });
        });
        if let Some(choice) = order {
            let id = u32::from(tone_id);
            let [first, second] = match choice {
                IsoRendition::Base => [1, id],
                IsoRendition::Alternate => [id, 1],
            };
            atom(out, b"grpl", |out| {
                atom(out, b"altr", |out| {
                    for v in [0, u32::from(count) + 1, 2, first, second] {
                        out.extend(v.to_be_bytes());
                    }
                });
            });
        }
    });
    let mut pos = out.len() + 8;
    debug_assert_eq!(pos + total, length);
    atom(&mut out, b"mdat", |out| {
        for (_, item) in located() {
            out[start + 6..start + 10].copy_from_slice(&(pos as u32).to_be_bytes());
            start += 14;
            out.extend_from_slice(item.packet);
            pos += item.packet.len();
        }
    });
    Ok(out)
}
