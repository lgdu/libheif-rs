// SPDX-License-Identifier: LGPL-3.0-or-later
//! Replace compressed image packets without rebuilding the surrounding graph.
use super::{BTreeMap, Error, ImageIndex, MAX_ITEMS, RegionWriter, Result};
use crate::{PrimaryItem, TiledFields};
use std::borrow::Cow;

pub(super) enum Edit {
    Leaf(Vec<u8>),
    Directory(BTreeMap<(u32, u32), Vec<u8>>),
}

impl Edit {
    pub(super) fn apply(
        &self,
        index: &ImageIndex<'_>,
        id: u32,
        source: &[u8],
        budget: usize,
    ) -> Result<Cow<'_, [u8]>> {
        let changes = match self {
            Self::Leaf(packet) => return Ok(Cow::Borrowed(packet)),
            Self::Directory(changes) => changes,
        };
        let layout = index.tiled_layout(id)?;
        let fields = TiledFields {
            offset_bits: layout.offset_bits,
            size_bits: layout.size_bits,
            sequential: layout.sequential,
        };
        let step = usize::from(fields.offset_bits + fields.size_bits) / 8;
        let count = layout.tile_count()?;
        let size = (count as usize)
            .checked_mul(step)
            .filter(|&n| n <= budget && n <= source.len())
            .ok_or(Error::Limit)?;
        let mut out = Vec::new();
        out.try_reserve_exact(size).map_err(|_| Error::Limit)?;
        out.resize(size, 0);
        let mut cursor = 0;
        for pos in 0..count {
            // The 2-D edit addresses plane zero. Preserve the rest of the
            // directory, including any extra slices and their packet bytes.
            let range = layout.range(source, pos)?;
            let xy = (pos % layout.columns, pos / layout.columns);
            let packet = changes.get(&xy).map_or(&source[range], Vec::as_slice);
            fields.append_packet(&mut out, &mut cursor, packet, budget)?;
        }
        Ok(Cow::Owned(out))
    }
}

impl RegionWriter<'_> {
    /// Replace one compressed tile in a reopened AV1 or HEVC image.
    ///
    /// Start at the root ID of the colour, independent alpha or gain layer.
    /// Starting inside a derived graph is not supported, even for a unique leaf.
    /// Supply one zero-based (column, row) per grid, outermost first, in
    /// stored order before any transforms. Identity nodes take no coordinates.
    /// A two-dimensional experimental `tili` takes exactly one pair.
    ///
    /// Pass the full coded tile including any edge extension. Only the
    /// compressed packet is copied. The target's transforms, colour profile,
    /// alpha association, item IDs and references stay in place. The caller
    /// must supply matching sample semantics, including premultiplication.
    /// Codec headers are checked, but the bitstream is not decoded here.
    ///
    /// Stage edits to multiple tiles and independent layers before calling
    /// [Self::write]. A repeated coordinate or shared graph path is rejected
    /// rather than changing other placements of the same coded image.
    pub fn replace_tile(
        &mut self,
        id: u32,
        path: &[(u32, u32)],
        replacement: &PrimaryItem<'_>,
    ) -> Result<()> {
        let bytes = replacement.data.as_ref();
        let remaining = self
            .remaining
            .checked_sub(bytes.len())
            .ok_or(Error::Limit)?;
        let copy = |target: &PrimaryItem<'_>| -> Result<Vec<u8>> {
            if bytes.is_empty()
                || !matches!(
                    (&target.kind, target.av1_config, target.hevc_config),
                    (b"av01", Some(_), None) | (b"hvc1", None, Some(_))
                )
                || target.kind != replacement.kind
                || target.width != replacement.width
                || target.height != replacement.height
                || target.av1_config != replacement.av1_config
                || target.hevc_config != replacement.hevc_config
                || target.av1_operating_point != replacement.av1_operating_point
                || target.av1_spatial_layer != replacement.av1_spatial_layer
                || target.pixel_depths != replacement.pixel_depths
                || target.color != replacement.color
            {
                return Err(Error::Invalid("replacement tile template"));
            }
            let mut packet = Vec::new();
            packet
                .try_reserve_exact(bytes.len())
                .map_err(|_| Error::Limit)?;
            packet.extend_from_slice(bytes);
            Ok(packet)
        };

        let unique = |item| {
            // dimg names its inputs, while auxl and thmb point from a child
            // to its master. prem only describes an existing association.
            let mut uses = self.index.references().filter(|r| {
                (r.to == item && &r.kind == b"dimg")
                    || (r.from == item && matches!(&r.kind, b"auxl" | b"thmb"))
            });
            let first = uses.next();
            if uses.next().is_some() {
                return Err(Error::Unsupported("shared tile path"));
            }
            Ok(first)
        };
        // Entering below a repeated ancestor would bypass the checks on that
        // ancestor. An auxiliary or thumbnail must itself have a layer root
        // as its master. An ISO pair is the only allowed dimg use of a root.
        let mut root = id;
        let mut parent = unique(root)?;
        if let Some(link) = parent.filter(|r| &r.kind != b"dimg") {
            root = link.to;
            parent = unique(root)?;
        }
        if let Some(edge) = parent {
            if &edge.kind != b"dimg"
                || !self.index.tmap_pair()?.is_some_and(|(tone, gain)| {
                    tone == edge.from && (root == self.index.primary_id() || root == gain)
                })
            {
                return Err(Error::Unsupported("interior tile path"));
            }
        }
        if self.index.item(id).is_some_and(|i| &i.kind == b"tili") {
            let &[(x, y)] = path else {
                return Err(Error::Invalid("tili replacement path"));
            };
            let layout = self.index.tiled_layout(id)?;
            layout.visible_tile_size(x, y)?;
            let payload = copy(&layout.template)?;
            let Edit::Directory(changes) = self
                .tiles
                .entry(id as u16)
                .or_insert_with(|| Edit::Directory(BTreeMap::new()))
            else {
                return Err(Error::Invalid("tile edit kind"));
            };
            if changes.contains_key(&(x, y)) {
                return Err(Error::Invalid("duplicate tile replacement"));
            }
            if changes.len() >= MAX_ITEMS {
                return Err(Error::Limit);
            }
            changes.insert((x, y), payload);
        } else {
            let (graph, _, _) = self.index.selected_derived_graphs(id)?;
            let mut node = graph.root();
            let mut steps = path.iter();
            while !node.inputs.is_empty() {
                let slot = if &node.item.kind == b"iden" {
                    0
                } else {
                    let &(x, y) = steps.next().ok_or(Error::Invalid("short tile path"))?;
                    if x >= node.columns || y >= node.rows {
                        return Err(Error::Invalid("grid replacement coordinates"));
                    }
                    (y * node.columns + x) as usize
                };
                let child = node.inputs[slot];
                unique(child)?;
                node = graph.node(child).ok_or(Error::Missing("grid child"))?;
            }
            if path.is_empty() || steps.next().is_some() {
                return Err(Error::Invalid("grid replacement path"));
            }
            let target = node.item.id as u16;
            if self.tiles.contains_key(&target) {
                return Err(Error::Invalid("duplicate tile replacement"));
            }
            self.tiles.insert(target, Edit::Leaf(copy(&node.item)?));
        }
        self.remaining = remaining;
        Ok(())
    }
}
