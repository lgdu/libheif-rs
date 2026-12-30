// SPDX-License-Identifier: LGPL-3.0-or-later
//! Bounded resolution of nested grids and identity images.
use super::{
    Error, ImageIndex, MAX_DERIVED_DEPTH, MAX_DERIVED_PIXELS, MAX_DERIVED_TRANSFORMS,
    MAX_DERIVED_WORK, MAX_ITEM_BYTES, MAX_ITEMS, Orientation, PrimaryItem, Result, grid, required,
    visit_associations, visit_locations,
};

/// One image in a resolved graph. Apply each input's own transforms before
/// placing it, then apply this node's transforms to the resulting canvas.
#[derive(Debug)]
pub struct DerivedNode<'a> {
    /// Stored dimensions and properties. An identity can have no item data.
    pub item: PrimaryItem<'a>,
    pub icc_profile: Option<&'a [u8]>,
    pub orientation: Vec<Orientation>,
    /// Number of orientation operations before the clean aperture.
    pub crop_index: usize,
    /// Ordered `dimg` targets. Repeated IDs represent distinct positions.
    pub inputs: Vec<u32>,
    /// One column and one row for identity and coded images.
    pub columns: u32,
    pub rows: u32,
    /// Width and height after this node's own crop and orientation.
    pub display_size: (u32, u32),
}

/// A visible `grid` or `iden` image with homogeneous HEVC or AV1 leaves.
/// Each reachable item is stored once, even when multiple tiles use it.
/// All inputs must be opaque and independent of auxiliary images.
/// Bitstream validation and sampling checks are left to the decoder.
#[derive(Debug)]
pub struct DerivedImage<'a> {
    nodes: Vec<DerivedNode<'a>>,
    by_id: Vec<(u32, usize)>,
}

impl<'a> DerivedImage<'a> {
    /// Resolve the primary derived image. Use [`super::PrimaryImage`] for
    /// independently coded primary images.
    pub fn parse(file: &'a [u8]) -> Result<Self> {
        let index = ImageIndex::parse(file)?;
        index.derived_image(index.primary_id())
    }

    /// The selected visible image.
    pub fn root(&self) -> &DerivedNode<'a> {
        self.nodes.last().expect("validated derived image")
    }

    /// Find a reachable image by item ID.
    pub fn node(&self, id: u32) -> Option<&DerivedNode<'a>> {
        self.position(id).map(|i| &self.nodes[i])
    }

    fn position(&self, id: u32) -> Option<usize> {
        let i = self.by_id.binary_search_by_key(&id, |entry| entry.0).ok()?;
        Some(self.by_id[i].1)
    }

    /// Unique images in postorder, with all inputs preceding their users.
    pub fn nodes(&self) -> &[DerivedNode<'a>] {
        &self.nodes
    }
}

#[derive(Clone, Copy)]
enum Role {
    Image,
    Primary {
        mask: Option<u32>,
        apple: Option<u32>,
    },
    Alpha {
        master: u32,
    },
    AppleGain,
    // Only an explicitly requested root may itself be a thumbnail or auxiliary.
    Selected {
        auxiliary: bool,
    },
}

/// Independently addressable images in a primary rendition. Each image
/// retains its own item IDs, tiling, crop and orientation. The gain image
/// is the texture itself, before scaling or application to the base.
#[derive(Debug)]
pub struct DerivedComponents<T> {
    pub base: T,
    pub alpha: Option<T>,
    pub gain: Option<T>,
    pub premultiplied: bool,
}

pub(super) struct Graphs<'a> {
    pub(super) base: DerivedImage<'a>,
    pub(super) alpha: Option<DerivedImage<'a>>,
    pub(super) premultiplied: bool,
    pub(super) work: Work,
}

impl<'a> ImageIndex<'a> {
    /// Whether the selected item is an identity or a grid containing
    /// derived inputs. The graph is validated separately at resolution.
    pub fn is_nested_derived(&self, id: u32) -> bool {
        match self.item(id).map(|i| i.kind).as_ref() {
            Some(b"iden") => true,
            Some(b"grid") => self.references().any(|r| {
                r.from == id
                    && &r.kind == b"dimg"
                    && self
                        .item(r.to)
                        .is_some_and(|i| matches!(&i.kind, b"grid" | b"iden"))
            }),
            _ => false,
        }
    }

    // Compare a tone-map input with its base without loading the base
    // bitstreams. Count each path independently, as for graph resolution.
    pub(super) fn check_derived_codec(
        &self,
        id: u32,
        codec: [u8; 4],
        depth: usize,
        left: &mut usize,
    ) -> Result<()> {
        *left = left.checked_sub(1).ok_or(Error::Limit)?;
        let info = self.item(id).ok_or(Error::Missing("derived image input"))?;
        if info.protected || info.is_thumbnail || info.is_auxiliary {
            return Err(Error::Unsupported("derived image role"));
        }
        if info.kind == codec {
            return Ok(());
        }
        if !matches!(&info.kind, b"grid" | b"iden") {
            return Err(Error::Unsupported("mixed tmap codecs"));
        }
        if depth >= MAX_DERIVED_DEPTH {
            return Err(Error::Limit);
        }
        let mut n = 0;
        for input in self.derived_inputs_for(id, depth == 0)? {
            self.check_derived_codec(input, codec, depth + 1, left)?;
            n += 1;
        }
        if n == 0 || (&info.kind == b"iden" && n != 1) {
            return Err(Error::Invalid("derived input count"));
        }
        Ok(())
    }

    /// Whether the primary's independent alpha is an identity or a
    /// nested grid. Use [Self::derived_primary_graphs] for validation.
    pub fn has_derived_alpha(&self) -> bool {
        self.references().any(|edge| {
            edge.to == self.primary_id()
                && &edge.kind == b"auxl"
                && self.is_nested_derived(edge.from)
                && self
                    .auxiliary_type(edge.from)
                    .is_ok_and(super::is_alpha_type)
        })
    }

    /// Resolve the primary and its independent alpha as separate graphs.
    /// A coded root is represented by a single leaf. Coverage is joined
    /// after both graphs have reached their own display dimensions. A
    /// caller rendering coverage must then scale it to the colour canvas.
    /// The last value reports the validated premultiplication reference.
    pub fn derived_primary_graphs(
        &self,
    ) -> Result<(DerivedImage<'a>, Option<DerivedImage<'a>>, bool)> {
        // The gain texture is independent of coverage. Check all three
        // graphs together even if this caller only consumes the SDR pair.
        let graphs = if let Some(id) = self.apple_gain_id()? {
            self.graphs_with_gain(id, None)?.0
        } else {
            self.primary_graphs(None)?
        };
        Ok((graphs.base, graphs.alpha, graphs.premultiplied))
    }

    pub(super) fn primary_graphs(&self, apple: Option<u32>) -> Result<Graphs<'a>> {
        let id = self.primary_id();
        let root = self.item(id).ok_or(Error::Missing("derived image root"))?;
        if !root.is_top_level() {
            return Err(Error::Unsupported("derived image root"));
        }
        self.layer_graphs(id, MAX_ITEM_BYTES, apple)
    }

    // A hidden overlay input can carry its own independent coverage graph.
    // Reserve the expanded cost of the colour layer before loading the mask.
    pub(super) fn layer_graphs(
        &self,
        id: u32,
        bytes: usize,
        apple: Option<u32>,
    ) -> Result<Graphs<'a>> {
        let mask = self.alpha_image_id(id)?;
        let role = Role::Primary { mask, apple };
        let (base, mut work) = self.derived_graph(id, bytes, role)?;
        let alpha = if let Some(mask) = mask {
            let left = bytes.checked_sub(work.bytes as usize).ok_or(Error::Limit)?;
            let (graph, cost) = self.derived_graph(mask, left, Role::Alpha { master: id })?;
            if base.root().display_size != graph.root().display_size {
                if id != self.primary_id() {
                    return Err(Error::Invalid("derived alpha dimensions"));
                }
                work.charge_coverage(base.root().display_size)?;
            }
            base.check_independent(&graph)?;
            work.combine(cost)?;
            Some(graph)
        } else {
            None
        };
        let premultiplied = self
            .references()
            .any(|r| r.from == id && &r.kind == b"prem");
        Ok(Graphs {
            base,
            alpha,
            premultiplied,
            work,
        })
    }

    // ISO links the texture to the tmap. Apple links the gain directly
    // to the primary as an auxiliary, with no additional rendition item.
    pub(super) fn derived_gain_graph(
        &self,
        id: u32,
        tmap_bytes: Option<usize>,
    ) -> Result<DerivedImage<'a>> {
        self.graphs_with_gain(id, tmap_bytes).map(|(_, gain)| gain)
    }

    pub(super) fn graphs_with_gain(
        &self,
        id: u32,
        tmap_bytes: Option<usize>,
    ) -> Result<(Graphs<'a>, DerivedImage<'a>)> {
        let mut graphs = self.primary_graphs(tmap_bytes.is_none().then_some(id))?;
        let Graphs {
            base, alpha, work, ..
        } = &mut graphs;
        let role = if let Some(bytes) = tmap_bytes {
            let (w, h) = base.root().display_size;
            work.combine(Work {
                depth: 0,
                transforms: 0,
                visits: 1,
                bytes: bytes as u64,
                pixels: u64::from(w) * u64::from(h),
            })?;
            Role::Image
        } else {
            Role::AppleGain
        };
        let (gain, cost) = self.derived_graph(id, work.remaining_bytes(), role)?;
        if tmap_bytes.is_none()
            && (base.nodes()[0].item.kind != *b"hvc1" || gain.nodes()[0].item.kind != *b"hvc1")
        {
            return Err(Error::Unsupported("Apple gain map codec"));
        }
        base.check_independent(&gain)?;
        if let Some(mask) = alpha {
            mask.check_independent(&gain)?;
        }
        work.combine(cost)?;
        Ok((graphs, gain))
    }

    /// Resolve a primary grid or identity plus its optional independent
    /// monochrome alpha. The mask may be coded or a single-level grid.
    /// This aligned-grid API requires equal display sizes after both
    /// renditions apply their own transforms. Use [Self::derived_primary_graphs]
    /// to access independent resolutions before scaling the mask. The boolean
    /// reports a validated premultiplication reference.
    pub fn derived_primary_with_alpha(
        &self,
    ) -> Result<(DerivedImage<'a>, Option<super::Grid<'a>>, bool)> {
        let id = self.primary_id();
        let root = self.item(id).ok_or(Error::Missing("derived image root"))?;
        if !root.is_top_level() || !matches!(&root.kind, b"grid" | b"iden") {
            return Err(Error::Unsupported("derived image root"));
        }
        let alpha_id = self.alpha_image_id(id)?;
        let (color, mut work) = self.derived_graph(
            id,
            MAX_ITEM_BYTES,
            Role::Primary {
                mask: alpha_id,
                apple: None,
            },
        )?;
        let Some(mask_id) = alpha_id else {
            return Ok((color, None, false));
        };
        let codec = color.nodes[0].item.kind;
        let alpha = self.alpha_grid_for(mask_id, codec)?;
        if alpha.display_dimensions()? != color.root().display_size {
            return Err(Error::Invalid("derived alpha dimensions"));
        }
        // Coverage must be independent. Include repeated mask tiles and
        // their original, uncropped extents in the colour graph budget.
        if alpha.tiles.len() != 1 || alpha.tiles[0].id != mask_id {
            work.include(Work {
                visits: 1,
                pixels: u64::from(alpha.width) * u64::from(alpha.height),
                depth: 0,
                transforms: 0,
                bytes: 0,
            })?;
        }
        for tile in &alpha.tiles {
            if color.node(tile.id).is_some() {
                return Err(Error::Unsupported("shared derived alpha tile"));
            }
            work.include(Work::coded(tile))?;
        }
        let prem = self
            .references()
            .any(|r| r.from == id && &r.kind == b"prem");
        Ok((color, Some(alpha), prem))
    }

    /// Resolve a visible derived image without decoding its bitstreams.
    /// Each path may contain up to 32 derived images and 32 transformations.
    /// Reused inputs count on every visit towards the limits of 1000 images,
    /// 256 MiB of item data and 570,425,344 pixels before cropping. Each
    /// individual image is limited to 142,606,336 pixels.
    pub fn derived_image(&self, id: u32) -> Result<DerivedImage<'a>> {
        let root = self.item(id).ok_or(Error::Missing("derived image"))?;
        if !(root.is_top_level() || root.is_mask) || !matches!(&root.kind, b"grid" | b"iden") {
            return Err(Error::Unsupported("derived image root"));
        }
        self.single_graph(id, Role::Image)
    }

    fn single_graph(&self, id: u32, role: Role) -> Result<DerivedImage<'a>> {
        if id == self.primary_id() && self.auxiliary_images(id).next().is_some() {
            if let Some(gain) = self.apple_gain_id()? {
                let (graphs, _) = self.graphs_with_gain(gain, None)?;
                if graphs.alpha.is_some() {
                    return Err(Error::Unsupported("derived image auxiliary"));
                }
                return Ok(graphs.base);
            }
        }
        Ok(self.derived_graph(id, MAX_ITEM_BYTES, role)?.0)
    }

    /// Resolve a single Grid or identity selected explicitly by its item ID.
    /// Only the root is exempt from visibility checks. Child roles and all
    /// graph limits remain the same as for a visible image.
    #[doc(hidden)]
    pub fn selected_derived_image(&self, id: u32) -> Result<DerivedImage<'a>> {
        let item = self.item(id).ok_or(Error::Missing("derived image"))?;
        if !matches!(&item.kind, b"grid" | b"iden") {
            return Err(Error::Unsupported("derived image root"));
        }
        let role = Role::Selected {
            auxiliary: item.is_auxiliary,
        };
        self.single_graph(id, role)
    }

    /// Select a derived layer by ID for the C API. A hidden layer may have
    /// its own alpha graph. Resolve both with the same limits and checks
    /// used when the surrounding overlay is rendered.
    #[doc(hidden)]
    pub fn selected_derived_graphs(
        &self,
        id: u32,
    ) -> Result<(DerivedImage<'a>, Option<DerivedImage<'a>>, bool)> {
        let item = self.item(id).ok_or(Error::Missing("derived image"))?;
        if !matches!(&item.kind, b"grid" | b"iden") {
            return Err(Error::Unsupported("derived image root"));
        }
        if item.is_auxiliary || self.alpha_image_id(id)?.is_none() {
            return Ok((self.selected_derived_image(id)?, None, false));
        }
        if id == self.primary_id() {
            return self.derived_primary_graphs();
        }
        let graphs = self.layer_graphs(id, MAX_ITEM_BYTES, None)?;
        Ok((graphs.base, graphs.alpha, graphs.premultiplied))
    }

    fn derived_graph(
        &self,
        id: u32,
        mut bytes: usize,
        role: Role,
    ) -> Result<(DerivedImage<'a>, Work)> {
        let mut graph = DerivedImage {
            nodes: Vec::new(),
            by_id: Vec::new(),
        };
        let mut path = Vec::new();
        path.try_reserve_exact(MAX_DERIVED_DEPTH)
            .map_err(|_| Error::Limit)?;
        let mut remaining = MAX_ITEMS;
        self.visit_derived(id, &mut graph, &mut path, &mut remaining, role)?;

        graph
            .by_id
            .try_reserve_exact(graph.nodes.len())
            .map_err(|_| Error::Limit)?;
        graph
            .by_id
            .extend(graph.nodes.iter().enumerate().map(|(i, n)| (n.item.id, i)));
        graph.by_id.sort_unstable();

        // Only consider auxiliaries attached to the selected graph.
        for edge in self.references() {
            if edge.to == id
                && match role {
                    Role::Image | Role::AppleGain => false,
                    Role::Primary { mask, apple } => {
                        &edge.kind == b"auxl"
                            && (Some(edge.from) == mask || Some(edge.from) == apple)
                    }
                    Role::Selected { auxiliary } => {
                        auxiliary
                            && &edge.kind == b"prem"
                            && self.auxiliary_images(edge.from).any(|child| child == id)
                    }
                    Role::Alpha { master } => &edge.kind == b"prem" && edge.from == master,
                }
            {
                continue;
            }
            if matches!(&edge.kind, b"auxl" | b"prem") && graph.node(edge.to).is_some() {
                return Err(Error::Unsupported("derived image auxiliary"));
            }
        }
        let root = id;
        visit_associations(required(self.meta, b"iprp")?, |id, associations| {
            if let Some(i) = graph.position(id) {
                let node = &mut graph.nodes[i];
                let mut props = grid::GridProperties::default();
                node.item.properties(associations, Some(&mut props))?;
                node.icc_profile = props.icc_profile;
                node.orientation = props.orientation;
                node.crop_index = props.crop_index;
                let item = &node.item;
                // libavif repeats the alpha auxC property on the coded
                // leaves of a coverage grid. The leaves must still be
                // independent (no auxl), and cannot label colour or gain.
                let repeated_mask_type = matches!(role, Role::Alpha { .. })
                    && node.inputs.is_empty()
                    && item.auxiliary_type.is_some_and(super::is_alpha_type);
                let auxiliary_root = root == id
                    && matches!(
                        role,
                        Role::Alpha { .. } | Role::AppleGain | Role::Selected { auxiliary: true }
                    );
                if item.auxiliary_type.is_some() && !auxiliary_root && !repeated_mask_type {
                    return Err(Error::Unsupported("auxiliary as derived input"));
                }
                if u64::from(item.width) * u64::from(item.height) > MAX_DERIVED_PIXELS {
                    return Err(Error::Limit);
                }
                node.display_size = grid::presented(
                    (item.width, item.height),
                    &node.orientation,
                    node.crop_index,
                    item.clean_aperture,
                )?;
            }
            Ok(())
        })?;
        let mut located = [false; MAX_ITEMS];
        visit_locations(self.meta, |id, location| {
            if let Some(i) = graph.position(id as u32) {
                if std::mem::replace(&mut located[i], true) {
                    return Err(Error::Invalid("duplicate derived item location"));
                }
                let node = &mut graph.nodes[i];
                if &node.item.kind == b"iden" && location.empty(self.file, true)? {
                    return Ok(());
                }
                node.item.data = location.load(self.file, self.meta, &mut bytes)?;
            }
            Ok(())
        })?;
        let work = graph.validate()?;
        Ok((graph, work))
    }

    fn visit_derived(
        &self,
        id: u32,
        graph: &mut DerivedImage<'a>,
        path: &mut Vec<u32>,
        remaining: &mut usize,
        role: Role,
    ) -> Result<()> {
        *remaining = remaining.checked_sub(1).ok_or(Error::Limit)?;
        if graph.nodes.iter().any(|n| n.item.id == id) {
            return Ok(());
        }
        if path.contains(&id) {
            return Err(Error::Invalid("derived image cycle"));
        }
        let info = self.item(id).ok_or(Error::Missing("derived image input"))?;
        if info.protected
            || (info.is_thumbnail && !matches!(role, Role::Selected { .. }))
            || info.is_auxiliary
                != matches!(
                    role,
                    Role::Alpha { .. } | Role::AppleGain | Role::Selected { auxiliary: true }
                )
        {
            return Err(Error::Unsupported("derived image role"));
        }
        let mut inputs = Vec::new();
        let mut targets =
            self.derived_inputs_for(id, matches!(role, Role::Primary { mask: Some(_), .. }))?;
        match &info.kind {
            b"grid" | b"iden" => {
                if path.len() == MAX_DERIVED_DEPTH {
                    return Err(Error::Limit);
                }
                path.push(id);
                for target in targets {
                    self.visit_derived(target, graph, path, remaining, Role::Image)?;
                    inputs.try_reserve(1).map_err(|_| Error::Limit)?;
                    inputs.push(target);
                }
                path.pop();
                if inputs.is_empty() || (&info.kind == b"iden" && inputs.len() != 1) {
                    return Err(Error::Invalid("derived input count"));
                }
            }
            b"av01" | b"hvc1" => {
                if targets.next().is_some() {
                    return Err(Error::Unsupported("dependent coded input"));
                }
                // In postorder the first item is always a coded leaf.
                if graph
                    .nodes
                    .first()
                    .is_some_and(|n| n.item.kind != info.kind)
                {
                    return Err(Error::Unsupported("mixed derived image codecs"));
                }
            }
            _ => return Err(Error::Unsupported("derived image type")),
        }
        graph.nodes.try_reserve(1).map_err(|_| Error::Limit)?;
        graph.nodes.push(DerivedNode {
            item: PrimaryItem::empty(id, info.kind),
            icc_profile: None,
            orientation: Vec::new(),
            crop_index: 0,
            inputs,
            columns: 1,
            rows: 1,
            display_size: (0, 0),
        });
        Ok(())
    }
}

// Costs of one full decode of a subtree. Charge the whole subtree every
// time it is referenced, including when reached via a deeper path.
#[derive(Clone, Copy, Debug)]
pub(super) struct Work {
    depth: usize,
    transforms: usize,
    visits: usize,
    bytes: u64,
    pixels: u64,
}

impl Work {
    pub(super) fn new(node: &DerivedNode<'_>) -> Self {
        Self::coded(&node.item)
    }

    // Independent coverage can expand to a larger displayed colour
    // canvas. Include that raster without inventing another item visit.
    fn charge_coverage(&mut self, (w, h): (u32, u32)) -> Result<()> {
        self.combine(Self {
            depth: 0,
            transforms: 0,
            visits: 0,
            bytes: 0,
            pixels: u64::from(w) * u64::from(h),
        })
    }

    fn coded(item: &PrimaryItem<'_>) -> Self {
        Self {
            depth: 0,
            transforms: 0,
            visits: 1,
            bytes: item.data.len() as u64,
            pixels: u64::from(item.width) * u64::from(item.height),
        }
    }

    pub(super) fn remaining_bytes(self) -> usize {
        MAX_ITEM_BYTES - self.bytes as usize
    }

    pub(super) fn include(&mut self, child: Self) -> Result<()> {
        self.combine(Self {
            depth: child.depth + 1,
            ..child
        })
    }

    // Independent renditions share a work budget, not a parent edge.
    fn combine(&mut self, child: Self) -> Result<()> {
        self.depth = self.depth.max(child.depth);
        self.transforms = self.transforms.max(child.transforms);
        self.visits += child.visits;
        self.bytes += child.bytes;
        self.pixels += child.pixels;
        if self.depth > MAX_DERIVED_DEPTH
            || self.visits > MAX_ITEMS
            || self.bytes > MAX_ITEM_BYTES as u64
            || self.pixels > MAX_DERIVED_WORK
        {
            return Err(Error::Limit);
        }
        Ok(())
    }

    pub(super) fn apply(&mut self, node: &DerivedNode<'_>) -> Result<()> {
        self.transforms += node.orientation.len() + usize::from(node.item.clean_aperture.is_some());
        if self.transforms > MAX_DERIVED_TRANSFORMS {
            return Err(Error::Limit);
        }
        Ok(())
    }
}

impl DerivedImage<'_> {
    fn check_independent(&self, other: &Self) -> Result<()> {
        if self.nodes[0].item.kind != other.nodes[0].item.kind {
            return Err(Error::Unsupported("mixed derived image codecs"));
        }
        if other
            .nodes
            .iter()
            .any(|node| self.node(node.item.id).is_some())
        {
            return Err(Error::Unsupported("shared auxiliary graph item"));
        }
        Ok(())
    }

    fn validate(&mut self) -> Result<Work> {
        let mut costs: Vec<Work> = Vec::new();
        costs
            .try_reserve_exact(self.nodes.len())
            .map_err(|_| Error::Limit)?;
        for i in 0..self.nodes.len() {
            let node = &self.nodes[i];
            let item = &node.item;
            if item.width == 0 {
                return Err(Error::Missing("derived image dimensions"));
            }
            if &item.kind != b"iden" && item.data.is_empty() {
                return Err(Error::Missing("derived item data"));
            }
            let mut cost = Work::new(node);
            let mut common = None;
            for id in &node.inputs {
                let pos = self
                    .position(*id)
                    .ok_or(Error::Missing("derived image input"))?;
                let size = self.nodes[pos].display_size;
                if common
                    .replace(size)
                    .is_some_and(|previous| previous != size)
                {
                    return Err(Error::Invalid("inconsistent derived tile dimensions"));
                }
                cost.include(costs[pos])?;
            }
            cost.apply(node)?;
            costs.push(cost);
            if let Some((w, h)) = common {
                if &item.kind == b"iden" {
                    if (item.width, item.height) != (w, h) {
                        return Err(Error::Invalid("identity dimensions"));
                    }
                } else {
                    let (rows, columns) = grid::dimensions(item)?;
                    if node.inputs.len() != (rows * columns) as usize
                        || item.width.div_ceil(w) != columns
                        || item.height.div_ceil(h) != rows
                    {
                        return Err(Error::Invalid("derived grid coverage"));
                    }
                    self.nodes[i].rows = rows;
                    self.nodes[i].columns = columns;
                }
            }
        }
        costs.pop().ok_or(Error::Missing("derived root"))
    }
}
