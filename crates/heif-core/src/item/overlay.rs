// SPDX-License-Identifier: LGPL-3.0-or-later
//! Resolve image-overlay inputs, without decoding or allocating an RGB canvas.
use super::{
    DerivedImage, DerivedNode, Error, ImageIndex, MAX_DERIVED_PIXELS, MAX_ITEM_BYTES, Orientation,
    PrimaryItem, Reader, Result, derived::Work, grid, is_alpha_type, item_data,
};

/// Maximum number of image placements in one overlay, including repeats.
/// Matches libheif 1.23.7 with its default limits.
pub const MAX_OVERLAY_LAYERS: usize = 5;

// Version, flags, four u16 background values and at most six pairs of u32.
const MAX_DESCRIPTOR: usize = 10 + 8 * (1 + MAX_OVERLAY_LAYERS);

/// One placement in the stored canvas, before the overlay's own transforms.
/// The signed offsets apply to the top-left of the displayed input image.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OverlayLayer {
    pub id: u32,
    pub x: i32,
    pub y: i32,
}

/// An HEIF `iovl` item. Images are placed in reference order.
/// Coded inputs may have their own alpha auxiliary. Each Grid or identity
/// input may also carry an independent coverage graph on its root. An
/// overlay path may contain up to three canvases, including the root.
#[derive(Debug)]
pub struct OverlayImage<'a> {
    /// Stored canvas dimensions, properties and raw overlay descriptor.
    pub item: PrimaryItem<'a>,
    /// Unmodified red, green, blue and alpha background values.
    pub background: [u16; 4],
    pub layers: Vec<OverlayLayer>,
    pub orientation: Vec<Orientation>,
    /// Number of orientation operations before the clean aperture.
    pub crop_index: usize,
    pub display_size: (u32, u32),
    pub icc_profile: Option<&'a [u8]>,
    codec: [u8; 4],
    inputs: Inputs<'a>,
}

#[derive(Debug, Default)]
struct Inputs<'a> {
    coded: Vec<DerivedNode<'a>>,
    alpha: Vec<Alpha>,
    // Work includes both the colour and the optional coverage graph.
    derived: Vec<(DerivedImage<'a>, Work)>,
    masks: Vec<DerivedImage<'a>>,
    nested: Vec<(OverlayImage<'a>, Work)>,
}

#[derive(Debug)]
struct Alpha {
    color: u32,
    mask: u32,
    premultiplied: bool,
}

impl<'a> OverlayImage<'a> {
    /// Maximum canvases on one path, including the root. Matches the
    /// libheif 1.23.7 default independently of the per-canvas layer cap.
    pub const MAX_NESTING: usize = 3;

    /// Parse a primary overlay. Does not validate the compressed bitstreams.
    pub fn parse(file: &'a [u8]) -> Result<Self> {
        let index = ImageIndex::parse(file)?;
        index.overlay_image(index.primary_id())
    }

    /// Common codec of all coded inputs, including alpha images.
    pub fn codec(&self) -> [u8; 4] {
        self.codec
    }

    /// Find a coded layer, its mask, or a node in a still-attached grid
    /// or identity graph. Use [Self::nested] to enter a child canvas.
    pub fn node(&self, id: u32) -> Option<&DerivedNode<'a>> {
        self.inputs
            .coded
            .iter()
            .find(|n| n.item.id == id)
            .or_else(|| {
                self.inputs
                    .derived
                    .iter()
                    .map(|(graph, _)| graph)
                    .chain(&self.inputs.masks)
                    .find_map(|graph| graph.node(id))
            })
    }

    /// Alpha auxiliary of a coded or derived layer.
    pub fn alpha_id(&self, id: u32) -> Option<u32> {
        self.inputs
            .alpha
            .iter()
            .find(|a| a.color == id)
            .map(|a| a.mask)
    }

    /// Whether the layer has a validated `prem` link to its own mask.
    pub fn premultiplied(&self, id: u32) -> bool {
        self.inputs
            .alpha
            .iter()
            .any(|a| a.color == id && a.premultiplied)
    }

    /// A direct child canvas, including a hidden one. Repeated placements
    /// of the same item on this canvas share one parsed child.
    pub fn nested(&self, id: u32) -> Option<&OverlayImage<'a>> {
        self.inputs
            .nested
            .iter()
            .find(|(image, _)| image.item.id == id)
            .map(|(image, _)| image)
    }

    /// Move a child canvas into a decoder, removing it from [Self::nested].
    pub fn take_nested(&mut self, id: u32) -> Option<OverlayImage<'a>> {
        let pos = self
            .inputs
            .nested
            .iter()
            .position(|(image, _)| image.item.id == id)?;
        Some(self.inputs.nested.swap_remove(pos).0)
    }

    /// A grid or identity input, or its independent mask, selected by ID.
    pub fn derived(&self, id: u32) -> Option<&DerivedImage<'a>> {
        self.inputs
            .derived
            .iter()
            .map(|(g, _)| g)
            .chain(&self.inputs.masks)
            .find(|g| g.root().item.id == id)
    }

    /// Move the graph into a decoder once, even if it is placed repeatedly.
    /// Subsequent lookups on this overlay no longer visit the removed graph.
    pub fn take_derived(&mut self, id: u32) -> Option<DerivedImage<'a>> {
        if let Some(pos) = self
            .inputs
            .derived
            .iter()
            .position(|(g, _)| g.root().item.id == id)
        {
            return Some(self.inputs.derived.swap_remove(pos).0);
        }
        let masks = &mut self.inputs.masks;
        let pos = masks.iter().position(|g| g.root().item.id == id)?;
        Some(masks.swap_remove(pos))
    }
}

fn descriptor(
    item: &PrimaryItem<'_>,
    ids: impl Iterator<Item = u32>,
) -> Result<([u16; 4], Vec<OverlayLayer>)> {
    let mut r = Reader(&item.data);
    let version = r.uint(1)?;
    let flags = r.uint(1)?;
    if version != 0 || flags > 1 {
        return Err(Error::Unsupported("overlay version or flags"));
    }
    let mut background = [0; 4];
    for v in &mut background {
        *v = r.uint(2)? as u16;
    }
    let size = 2 + 2 * flags;
    let width = r.uint(size)? as u32;
    let height = r.uint(size)? as u32;
    if (width, height) != (item.width, item.height) {
        return Err(Error::Invalid("overlay dimensions"));
    }
    let mut offset = || -> Result<i32> {
        let raw = r.uint(size)?;
        Ok(if size == 2 {
            i32::from(raw as i16)
        } else {
            raw as i32
        })
    };
    let mut layers = Vec::new();
    for id in ids {
        if layers.len() == MAX_OVERLAY_LAYERS {
            return Err(Error::Limit);
        }
        layers.try_reserve(1).map_err(|_| Error::Limit)?;
        layers.push(OverlayLayer {
            id,
            x: offset()?,
            y: offset()?,
        });
    }
    if layers.is_empty() {
        return Err(Error::Missing("overlay input"));
    }
    r.end()?;
    Ok((background, layers))
}

impl<'a> ImageIndex<'a> {
    /// Resolve the placement table independently of each input codec.
    #[doc(hidden)]
    pub fn overlay_placements(&self, id: u32) -> Result<([u16; 4], Vec<OverlayLayer>)> {
        let item = self.item(id).ok_or(Error::Missing("overlay item"))?;
        if &item.kind != b"iovl" {
            return Err(Error::Invalid("overlay type"));
        }
        let mut header = PrimaryItem::empty(id, item.kind);
        (header.width, header.height) = self.directory_geometry(id)?.0;
        header.data = self.raw_item_data(id, 18 + 8 * MAX_OVERLAY_LAYERS)?;
        descriptor(&header, self.derived_inputs(id)?)
    }

    /// Select a visible overlay. Repeated placements count separately
    /// against the same expanded work limits as [Self::derived_image].
    /// A file declaring MIAF compatibility cannot use an overlay as
    /// a direct input of another overlay (ISO/IEC 23000-22, 7.3.11).
    pub fn overlay_image(&self, id: u32) -> Result<OverlayImage<'a>> {
        let info = self.item(id).ok_or(Error::Missing("overlay item"))?;
        if !(info.is_top_level() || info.is_mask) {
            return Err(Error::Unsupported("overlay root"));
        }
        self.selected_overlay_image(id)
    }

    /// Select an overlay by explicit C handle, including a hidden child
    /// canvas. Visibility is the only exemption at the root. The subtree
    /// still checks role, protection, cycles, transforms and work limits.
    #[doc(hidden)]
    pub fn selected_overlay_image(&self, id: u32) -> Result<OverlayImage<'a>> {
        let info = self.item(id).ok_or(Error::Missing("overlay item"))?;
        if &info.kind != b"iovl" {
            return Err(Error::Unsupported("overlay root"));
        }
        let mut path = Vec::new();
        path.try_reserve_exact(OverlayImage::MAX_NESTING)
            .map_err(|_| Error::Limit)?;
        Ok(self.overlay_subtree(id, MAX_ITEM_BYTES, &mut path)?.0)
    }

    fn overlay_subtree(
        &self,
        id: u32,
        available: usize,
        path: &mut Vec<u32>,
    ) -> Result<(OverlayImage<'a>, Work)> {
        if path.contains(&id) {
            return Err(Error::Invalid("overlay cycle"));
        }
        if path.len() == OverlayImage::MAX_NESTING {
            return Err(Error::Limit);
        }
        // Like libheif 1.23.7, apply the MIAF dependency order only
        // when miaf is in the file's compatible brand list.
        if !path.is_empty()
            && crate::FileType::parse(self.file)
                .map_err(|_| Error::Invalid("file type"))?
                .compatible_brands()
                .any(|brand| &brand == b"miaf")
        {
            return Err(Error::Invalid("MIAF overlay inside overlay"));
        }
        if self.auxiliary_images(id).next().is_some() {
            return Err(Error::Unsupported("overlay auxiliary"));
        }
        path.push(id);
        let canvas = self.overlay_node(id, false, MAX_DESCRIPTOR.min(available))?;
        let (background, layers) = descriptor(&canvas.item, self.derived_inputs(id)?)?;
        let mut work = CanvasWork {
            cost: Work::new(&canvas),
            remaining: available - canvas.item.data.len(),
        };
        let mut inputs = Inputs::default();
        let mut codec = None;
        for layer in &layers {
            let kind = inputs.include(self, layer.id, &mut work, path)?;
            if codec.replace(kind).is_some_and(|prev| prev != kind) {
                return Err(Error::Unsupported("mixed overlay codecs"));
            }
        }
        work.cost.apply(&canvas)?;
        path.pop();
        Ok((
            OverlayImage {
                item: canvas.item,
                icc_profile: canvas.icc_profile,
                background,
                layers,
                orientation: canvas.orientation,
                crop_index: canvas.crop_index,
                display_size: canvas.display_size,
                codec: codec.ok_or(Error::Missing("overlay input"))?,
                inputs,
            },
            work.cost,
        ))
    }

    fn overlay_node(&self, id: u32, alpha: bool, budget: usize) -> Result<DerivedNode<'a>> {
        let info = self.item(id).ok_or(Error::Missing("overlay input"))?;
        // A self-contained opaque thumbnail may also supply a colour
        // packet. Keep the role check for auxiliary-dependent inputs:
        // using their shared coverage here would also affect a sibling.
        let shared = info.is_thumbnail
            && !alpha
            && !info.is_mask
            && matches!(&info.kind, b"av01" | b"hvc1")
            && self.auxiliary_images(id).next().is_none();
        if info.protected || (info.is_thumbnail && !shared) || info.is_auxiliary != alpha {
            return Err(Error::Unsupported("overlay image role"));
        }
        let mut props = grid::GridProperties::default();
        let mut item = PrimaryItem::from_properties(self.meta, id, info.kind, Some(&mut props))?;
        match (alpha, item.auxiliary_type) {
            (false, None) => {}
            (true, Some(t)) if is_alpha_type(t) => {}
            _ => return Err(Error::Invalid("overlay auxiliary type")),
        }
        if u64::from(item.width) * u64::from(item.height) > MAX_DERIVED_PIXELS {
            return Err(Error::Limit);
        }
        let display_size = grid::presented(
            (item.width, item.height),
            &props.orientation,
            props.crop_index,
            item.clean_aperture,
        )?;
        item.data = item_data(self.file, self.meta, id as usize, budget)?;
        Ok(DerivedNode {
            item,
            icc_profile: props.icc_profile,
            orientation: props.orientation,
            crop_index: props.crop_index,
            inputs: Vec::new(),
            columns: 1,
            rows: 1,
            display_size,
        })
    }
}

// A subtree reports only its own expanded cost to its parent. Pass the
// parent's remaining byte allowance down before loading fragmented extents
// so that siblings and ancestors cannot temporarily exceed the file budget.
struct CanvasWork {
    cost: Work,
    remaining: usize,
}

impl CanvasWork {
    fn include(&mut self, child: Work) -> Result<()> {
        self.cost.include(child)?;
        let bytes = MAX_ITEM_BYTES - child.remaining_bytes();
        self.remaining = self.remaining.checked_sub(bytes).ok_or(Error::Limit)?;
        Ok(())
    }
}

impl<'a> Inputs<'a> {
    fn include(
        &mut self,
        index: &ImageIndex<'a>,
        id: u32,
        work: &mut CanvasWork,
        path: &mut Vec<u32>,
    ) -> Result<[u8; 4]> {
        let info = index.item(id).ok_or(Error::Missing("overlay input"))?;
        match &info.kind {
            b"iovl" => {
                let (image, cost) = match self.nested.iter().find(|(image, _)| image.item.id == id)
                {
                    Some(entry) => entry,
                    None => {
                        self.nested.try_reserve(1).map_err(|_| Error::Limit)?;
                        self.nested
                            .push(index.overlay_subtree(id, work.remaining, path)?);
                        self.nested.last().unwrap()
                    }
                };
                work.include(*cost)?;
                Ok(image.codec())
            }
            b"grid" | b"iden" => {
                let (graph, cost) = match self.derived.iter().find(|(g, _)| g.root().item.id == id)
                {
                    Some(entry) => entry,
                    None => {
                        self.derived.try_reserve(1).map_err(|_| Error::Limit)?;
                        let layer = index.layer_graphs(id, work.remaining, None)?;
                        if let Some(mask) = layer.alpha {
                            let mask_id = mask.root().item.id;
                            self.alpha.try_reserve(1).map_err(|_| Error::Limit)?;
                            self.alpha.push(Alpha {
                                color: id,
                                mask: mask_id,
                                premultiplied: layer.premultiplied,
                            });
                            if !self.masks.iter().any(|g| g.root().item.id == mask_id) {
                                self.masks.try_reserve(1).map_err(|_| Error::Limit)?;
                                self.masks.push(mask);
                            }
                        }
                        self.derived.push((layer.base, layer.work));
                        self.derived.last().unwrap()
                    }
                };
                work.include(*cost)?;
                Ok(graph.nodes()[0].item.kind)
            }
            b"av01" | b"hvc1" if !info.is_auxiliary => {
                if !self.coded.iter().any(|node| node.item.id == id) {
                    if index
                        .references()
                        .any(|r| r.from == id && matches!(&r.kind, b"dimg" | b"base"))
                    {
                        return Err(Error::Unsupported("dependent overlay input"));
                    }
                    // Only one direct monochrome alpha is supported. Reject
                    // other auxiliaries rather than dropping them silently.
                    if index.auxiliary_images(id).nth(1).is_some() {
                        return Err(Error::Unsupported("overlay auxiliaries"));
                    }
                    if let Some(mask) = index.alpha_image_id(id)? {
                        if index.item(mask).is_none_or(|m| m.kind != info.kind) {
                            return Err(Error::Unsupported("overlay alpha codec"));
                        }
                        let premultiplied = index
                            .references()
                            .any(|r| r.from == id && &r.kind == b"prem");
                        self.alpha.try_reserve(1).map_err(|_| Error::Limit)?;
                        self.alpha.push(Alpha {
                            color: id,
                            mask,
                            premultiplied,
                        });
                    } else if index.auxiliary_images(id).next().is_some() {
                        return Err(Error::Unsupported("overlay auxiliary"));
                    }
                }
                let mask = self.alpha.iter().find(|a| a.color == id).map(|a| a.mask);
                let size = self.include_coded(index, id, false, work)?;
                if let Some(mask) = mask {
                    if self.include_coded(index, mask, true, work)? != size {
                        return Err(Error::Unsupported("overlay alpha dimensions"));
                    }
                }
                Ok(info.kind)
            }
            _ => Err(Error::Unsupported("overlay layer type")),
        }
    }

    fn include_coded(
        &mut self,
        index: &ImageIndex<'a>,
        id: u32,
        alpha: bool,
        work: &mut CanvasWork,
    ) -> Result<(u32, u32)> {
        let node = match self.coded.iter().find(|n| n.item.id == id) {
            Some(node) => node,
            None => {
                let mut node = index.overlay_node(id, alpha, work.remaining)?;
                node.item.has_auxiliary = self.alpha.iter().any(|a| a.color == id);
                self.coded.try_reserve(1).map_err(|_| Error::Limit)?;
                self.coded.push(node);
                self.coded.last().unwrap()
            }
        };
        let mut child = Work::new(node);
        child.apply(node)?;
        work.include(child)?;
        Ok(node.display_size)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::borrow::Cow;

    // Same sample sets as libheif 1.23.7 tests/overlay_spec_parse.cc.
    // Use consecutive descriptors to keep the public five-layer limit.
    // Derive signs arithmetically, independently of the parser's casts.
    fn check_fields(bits: u32, values: &[u32]) {
        let width = (bits / 8) as usize;
        let mut item = PrimaryItem::empty(1, *b"iovl");
        (item.width, item.height) = (1, 1);
        let mut packet = vec![0; 10 + 2 * width];
        packet[1] = u8::from(bits == 32);
        packet[9 + width] = 1;
        packet[9 + 2 * width] = 1;
        let modulus = 1i64 << bits;
        for group in values.chunks(MAX_OVERLAY_LAYERS) {
            packet.truncate(10 + 2 * width);
            for &raw in group {
                for v in [raw, !raw] {
                    packet.extend_from_slice(&v.to_be_bytes()[4 - width..]);
                }
            }
            let mut canvas = item.coded_view();
            canvas.data = Cow::Borrowed(&packet);
            let (_, layers) = descriptor(&canvas, 2..2 + group.len() as u32).unwrap();
            assert_eq!(layers.len(), group.len());
            for (layer, &raw) in layers.iter().zip(group) {
                let mut x = i64::from(raw);
                if x >= modulus / 2 {
                    x -= modulus;
                }
                assert_eq!((i64::from(layer.x), i64::from(layer.y)), (x, -1 - x));
            }
        }
    }

    #[test]
    fn upstream_overlay_automatic_width() {
        for (width, height, x, y, wide) in [
            (640, 360, 0, 0, false),
            (640, 360, -640, -360, false),
            (640, 360, 32767, -32768, false),
            (640, 360, 32768, 0, true),
            (640, 360, 0, -32769, true),
            (640, 360, i32::MAX, i32::MIN, true),
            (65535, 65535, -1, -1, false),
            (65536, 1, -1, -1, true),
        ] {
            let layer = OverlayLayer { id: 1, x, y };
            let data = crate::pair::write_overlay((width, height), [0; 4], &[layer]);
            assert_eq!(data.len(), if wide { 26 } else { 18 });
            assert_eq!(&data[..2], &[0, u8::from(wide)]);
            let mut item = PrimaryItem::empty(2, *b"iovl");
            (item.width, item.height) = (width, height);
            item.data = Cow::Owned(data);
            assert_eq!(descriptor(&item, std::iter::once(1)).unwrap().1, [layer]);
        }
    }

    #[test]
    fn all_short_offsets() {
        check_fields(16, &(0..=65_535).collect::<Vec<_>>());
    }

    #[test]
    fn wide_offsets_at_boundaries_and_across_the_range() {
        let mut values = vec![
            0,
            1,
            32_767,
            32_768,
            65_535,
            65_536,
            0x7fff_ffff,
            0x8000_0000,
            0x8000_0001,
            0xffff_0000,
            0xffff_7fff,
            0xffff_8000,
            0xffff_fd80,
            0xffff_fffe,
            0xffff_ffff,
        ];
        values.extend((1u32..=65_536).map(|i| i.wrapping_mul(0x9e37_79b1)));
        check_fields(32, &values);
    }
}
