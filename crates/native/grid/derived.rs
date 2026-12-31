// SPDX-License-Identifier: LGPL-3.0-or-later
//! Resolve the graph once. Decode only the subtree needed for each request.
use super::progress::{Observed, Progress};
use super::{
    DecodeError::Container, GridTiling, Invalid, Result, Target, Transform, Unsupported, planar,
};
use crate::{Image, PlanarImage, WideFormat, WideImage, check_brand, native::Timing};
use heif_core::{DerivedComponents, DerivedImage, DerivedNode, ImageIndex};
use heif_pixels::Output;
use std::collections::BTreeMap;

struct Layout {
    tiling: GridTiling,
    transform: Transform,
    // Sum of intermediate pixel counts on the largest path, before crops.
    path_pixels: u64,
    largest_child: u64,
}

/// Random access to opaque grids and identity images, including hidden
/// intermediate items. Coordinates are local to the queried item. A tile
/// includes its child's transforms and the parent's orientation. Only the
/// visible variant clips it against the parent's image and clean aperture.
pub struct DerivedDecoder<'a> {
    graph: DerivedImage<'a>,
    layouts: BTreeMap<u32, Layout>,
    process: bool,
    coverage: bool,
    backend: crate::DecoderBackend,
}

impl<'a> DerivedDecoder<'a> {
    /// Open primary, alpha and gain images as independent random-access
    /// decoders. No coded picture is decoded until requested. Each component
    /// has its own item IDs and tile lattice. A coded image is a single leaf.
    /// Use the component's own tiling even if alpha matches the display size.
    ///
    /// Supports disjoint coded, Grid and identity graphs with one independent
    /// mask and at most one ISO or Apple gain texture. Raw gain samples are
    /// returned without scaling, tone mapping or alpha association changes.
    pub fn components(
        data: &'a [u8],
        process_transformations: bool,
    ) -> Result<DerivedComponents<Self>> {
        check_brand(data)?;
        let index = ImageIndex::parse(data).map_err(Container)?;
        let parts = index.derived_components().map_err(Container)?;
        let open = |graph| Self::from_graph(graph, process_transformations);
        // The index checks equality in display coordinates. In stored
        // coordinates a rotated mask can have different dimensions.
        let mut alpha = parts.alpha.map(open).transpose()?;
        if let Some(mask) = &mut alpha {
            mask.coverage = true;
        }
        Ok(DerivedComponents {
            base: open(parts.base)?,
            alpha,
            gain: parts.gain.map(open).transpose()?,
            premultiplied: parts.premultiplied,
        })
    }

    /// Parse a primary derived image. Disabling transformations omits them
    /// at every level. In that mode stored tile sizes must still cover each grid.
    pub fn new(data: &'a [u8], process_transformations: bool) -> Result<Self> {
        check_brand(data)?;
        Self::from_graph(
            DerivedImage::parse(data).map_err(Container)?,
            process_transformations,
        )
    }

    /// Open a specific visible derived item. For hidden inputs of that
    /// item use [Self::decode_item_planar] on the resulting decoder.
    pub fn for_item(data: &'a [u8], id: u32, process_transformations: bool) -> Result<Self> {
        check_brand(data)?;
        let index = ImageIndex::parse(data).map_err(Container)?;
        Self::from_graph(
            index.derived_image(id).map_err(Container)?,
            process_transformations,
        )
    }

    // Leave the established single-level grid and alpha paths untouched.
    pub(crate) fn selected(index: &ImageIndex<'a>, id: u32) -> Result<Option<Self>> {
        if !index.is_nested_derived(id) {
            return Ok(None);
        }
        Self::from_graph(index.derived_image(id).map_err(Container)?, true).map(Some)
    }

    pub(crate) fn from_graph(graph: DerivedImage<'a>, process: bool) -> Result<Self> {
        let mut layouts = BTreeMap::<u32, Layout>::new();
        // Children precede parents. Only item metadata is inspected here,
        // so a broken packet in an unused branch cannot spoil a tile read.
        let codec = if cfg!(heif_av1) { b"av01" } else { b"hvc1" };
        for n in graph.nodes() {
            let item = &n.item;
            if n.inputs.is_empty() && &item.kind != codec {
                return Err(Unsupported("derived image codec"));
            }
            let mut size = (item.width, item.height);
            let mut tile = None;
            let mut largest_child = 1;
            for child in &n.inputs {
                let layout = layouts.get(child).ok_or(Invalid("derived input"))?;
                let dimensions = layout.tiling.visible_size();
                if tile
                    .replace(dimensions)
                    .is_some_and(|prev| prev != dimensions)
                {
                    return Err(Unsupported("inconsistent derived tile sizes"));
                }
                largest_child = largest_child.max(layout.path_pixels);
            }
            let tile = tile.unwrap_or(size);
            if &item.kind == b"iden" {
                size = tile;
            }
            if tile.0 == 0
                || tile.1 == 0
                || size.0.div_ceil(tile.0) != n.columns
                || size.1.div_ceil(tile.1) != n.rows
            {
                return Err(Unsupported("derived grid coverage"));
            }
            let ops = if process {
                n.orientation.as_slice()
            } else {
                &[]
            };
            let transform = Transform::new(ops);
            let tiling = GridTiling::from_parts(
                size,
                (n.columns, n.rows),
                tile,
                ops,
                item.clean_aperture.filter(|_| process),
                n.crop_index,
                transform,
            )?;
            if process && tiling.visible_size() != n.display_size {
                return Err(Invalid("derived display size"));
            }
            let path_pixels = largest_child + u64::from(size.0) * u64::from(size.1);
            layouts.insert(
                item.id,
                Layout {
                    tiling,
                    transform,
                    path_pixels,
                    largest_child,
                },
            );
        }
        Ok(Self {
            graph,
            layouts,
            process,
            coverage: false,
            backend: crate::backend::DEFAULT,
        })
    }

    /// The resolved graph. Follow `inputs[0]` for an identity image.
    pub fn image(&self) -> &DerivedImage<'a> {
        &self.graph
    }

    fn root_id(&self) -> u32 {
        self.graph.root().item.id
    }
    fn node(&self, id: u32) -> Result<&DerivedNode<'a>> {
        self.graph
            .node(id)
            .ok_or(Invalid("unreachable derived image"))
    }

    /// Tiling of the selected root.
    pub fn tiling(&self) -> GridTiling {
        self.layouts[&self.root_id()].tiling
    }

    /// Tiling in an item's own coordinates. Non-grids expose a single tile.
    pub fn item_tiling(&self, id: u32) -> Result<GridTiling> {
        self.layouts
            .get(&id)
            .map(|l| l.tiling)
            .ok_or(Invalid("unreachable derived image"))
    }

    /// ID of the direct input at a root grid position.
    pub fn tile_id(&self, x: u32, y: u32) -> Result<u32> {
        self.item_tile_id(self.root_id(), x, y)
    }

    /// ID of a direct grid input, before descending into that child's graph.
    /// As in libheif, a non-grid item has no grid tile ID.
    pub fn item_tile_id(&self, id: u32, x: u32, y: u32) -> Result<u32> {
        let n = self.node(id)?;
        if &n.item.kind != b"grid" {
            return Err(Unsupported("not a grid"));
        }
        let l = &self.layouts[&id];
        Ok(n.inputs[l.tiling.stored_index(x, y, l.transform)?])
    }

    fn render(
        &self,
        id: u32,
        at: Option<(u32, u32)>,
        threads: u32,
        timing: Option<&mut Timing>,
        observed: Option<Observed<'_>>,
    ) -> Result<PlanarImage> {
        let n = self.node(id)?;
        let item = &n.item;
        let layout = &self.layouts[&id];
        let selected = at
            .map(|(x, y)| layout.tiling.stored_index(x, y, layout.transform))
            .transpose()?;
        let image = match &item.kind {
            b"grid" if selected.is_none() => {
                // Never start an independent worker pool at every depth.
                let sub_threads = if n.inputs.len() == 1 { threads } else { 1 };
                planar::assemble_tiles(
                    (item.width, item.height),
                    (n.columns, n.rows),
                    self.layouts[&n.inputs[0]].tiling.visible_size(),
                    (layout.largest_child, threads),
                    timing,
                    observed.map_or(Progress::Serial(None), Progress::Shared),
                    |i, t| {
                        self.render(
                            n.inputs[i],
                            None,
                            sub_threads,
                            t,
                            observed.map(Observed::nested),
                        )
                    },
                )?
            }
            b"grid" | b"iden" => self.render(
                n.inputs[selected.unwrap_or(0)],
                None,
                threads,
                timing,
                observed,
            )?,
            _ => planar::coded(
                n,
                self.process,
                threads,
                timing,
                self.backend,
                observed.is_some_and(|o| o.options.strict),
            )?,
        };
        if self.coverage && image.format.plane_count() != 1 {
            return Err(Invalid("derived alpha is not monochrome"));
        }
        if item.pixel_depths.is_some_and(|d| {
            d.len() != image.format.plane_count()
                || d.iter().any(|&depth| depth != image.format.bit_depth())
        }) {
            return Err(Invalid("derived pixel depth"));
        }
        let image = if self.process {
            planar::transform(
                image,
                &n.orientation,
                item.clean_aperture.filter(|_| at.is_none()),
                n.crop_index,
                item.color,
            )?
        } else {
            let mut image = image;
            image.source_color = heif_pixels::source_color(item.color, image.source_color);
            image
        };
        let t = layout.tiling;
        let expected = if at.is_some() {
            (t.tile_width, t.tile_height)
        } else {
            t.visible_size()
        };
        if (image.width, image.height) != expected {
            return Err(Invalid("derived dimensions"));
        }
        Ok(image)
    }

    #[cfg(heif_alt)]
    pub(crate) fn set_backend(&mut self, backend: crate::DecoderBackend) {
        self.backend = backend;
    }

    pub(crate) fn run(&self, threads: u32, timing: Option<&mut Timing>) -> Result<PlanarImage> {
        self.run_observed(threads, timing, None)
    }

    pub(crate) fn run_observed(
        &self,
        threads: u32,
        timing: Option<&mut Timing>,
        observed: Option<Observed<'_>>,
    ) -> Result<PlanarImage> {
        if !(1..=64).contains(&threads) {
            return Err(Invalid("thread count"));
        }
        self.render(self.root_id(), None, threads, timing, observed)
    }

    /// Decode the root in native planes with a single worker.
    pub fn decode_planar(&self) -> Result<PlanarImage> {
        self.run(1, None)
    }
    /// Decode the root with a worker budget in 1..=64.
    pub fn decode_planar_with_threads(&self, threads: u32) -> Result<PlanarImage> {
        self.run(threads, None)
    }
    /// Decode a reachable item without applying any ancestors' transforms.
    pub fn decode_item_planar(&self, id: u32) -> Result<PlanarImage> {
        self.render(id, None, 1, None, None)
    }
    /// Decode one full root tile, including padding.
    pub fn decode_tile_planar(&self, x: u32, y: u32) -> Result<PlanarImage> {
        self.decode_item_tile_planar(self.root_id(), x, y)
    }
    /// Decode only the visible portion of a root tile.
    pub fn decode_visible_tile_planar(&self, x: u32, y: u32) -> Result<PlanarImage> {
        self.decode_item_visible_tile_planar(self.root_id(), x, y)
    }
    /// One tile in the requested item's coordinate system.
    pub fn decode_item_tile_planar(&self, id: u32, x: u32, y: u32) -> Result<PlanarImage> {
        self.render(id, Some((x, y)), 1, None, None)
    }
    /// Clip one tile to the requested item's visible bounds.
    pub fn decode_item_visible_tile_planar(&self, id: u32, x: u32, y: u32) -> Result<PlanarImage> {
        let t = self.item_tiling(id)?;
        t.visible_crop(x, y)
            .ok_or(Invalid("tile outside aperture"))?;
        t.clip_planar(self.decode_item_tile_planar(id, x, y)?, x, y)
    }
    pub(crate) fn rgb(&self, threads: u32, timing: Option<&mut Timing>) -> Result<Output> {
        planar::render(self.run(threads, timing)?, Target::Rgb)
    }
    /// Convert the assembled root to RGB8, filtering across tile boundaries.
    pub fn decode_rgb(&self) -> Result<Image> {
        Ok(self.rgb(1, None)?.into_rgb())
    }
    /// Convert the assembled root using the requested wide RGB layout.
    pub fn decode_wide(&self, format: WideFormat) -> Result<WideImage> {
        self.decode_wide_with_threads(format, 1)
    }
    /// Like [Self::decode_wide] with a worker budget in 1..=64.
    pub fn decode_wide_with_threads(&self, format: WideFormat, threads: u32) -> Result<WideImage> {
        let out = planar::render(self.run(threads, None)?, Target::Wide(format))?;
        Ok(WideImage {
            width: out.width,
            height: out.height,
            bit_depth: out.format.bit_depth().max(10),
            source_color: out.color,
            format,
            bytes: out.bytes,
        })
    }
}

#[cfg(all(test, feature = "encode"))]
mod tests;
