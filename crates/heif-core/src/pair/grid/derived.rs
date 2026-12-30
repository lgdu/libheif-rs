// SPDX-License-Identifier: LGPL-3.0-or-later
//! Derived graphs preserve source apertures and use the display rectangle
//! of each input, including at intermediate levels.
use super::super::{
    PLANAR,
    gain::{Auxiliaries, ToneMap},
};
use super::transform::Chain;
use super::{
    GridTransform, Invalid, Item, Limit, MAX_BYTES, MAX_ITEMS, Properties, References, Result,
    Size, Source, aligned, check_size, descriptor, dimensions, ispe, write,
};
use crate::item::{MAX_DERIVED_DEPTH, MAX_DERIVED_TRANSFORMS, MAX_DERIVED_WORK};
use crate::{IsoGainMapMetadata, IsoPresentation, Nclx};

/// One entry of a [mux_derived] graph. IDs are one-based indices in the
/// supplied slice. Both forward references and repeated inputs are allowed.
#[derive(Clone, Copy, Debug)]
pub enum DerivedItem<'a> {
    /// A canonical opaque [crate::SingleImage] file, including its aperture.
    Coded(&'a [u8]),
    /// An `iden` item applying its own transforms to one displayed input.
    Identity {
        input: u32,
        transforms: &'a [GridTransform],
    },
    /// A row-major grid. The first displayed input and the untransformed
    /// canvas size determine the column and row counts. Transforms apply
    /// to the assembled canvas.
    Grid {
        size: (u32, u32),
        inputs: &'a [u32],
        transforms: &'a [GridTransform],
    },
}

enum Payload<'a> {
    Coded {
        packet: &'a [u8],
        config: &'a [u8],
    },
    Grid {
        descriptor: [u8; 8],
        inputs: &'a [u32],
    },
    Identity(u32),
}

struct Plan<'a> {
    size: [u8; 12],
    chain: Chain,
    payload: Payload<'a>,
}

pub(super) struct Builder<'a> {
    items: &'a [DerivedItem<'a>],
    pub(super) first: Source<'a>,
    plans: Vec<Option<Plan<'a>>>,
    path: Vec<u32>,
    pub(super) visits: usize,
    pub(super) bytes: usize,
    pub(super) pixels: u64,
    pub(super) depth: usize,
    pub(super) transforms: usize,
    pub(super) display: Size,
    role: Role,
}

#[derive(Clone, Copy)]
enum Role {
    Image,
    Overlay { icc: bool },
    ToneMapInput,
    IsoGain,
    Alpha,
    AppleGain,
}

impl Role {
    fn parse(self, file: &[u8]) -> Result<Source<'_>> {
        match self {
            Self::Overlay { icc } => Source::parse_overlay_with_icc(file, icc),
            // Match the single-texture writer. PQ/HLG are transfer
            // functions for a reverse mapping's base, not gain samples.
            Self::Alpha | Self::AppleGain | Self::IsoGain => Source::parse(file),
            _ => Source::parse_for(file, true),
        }
    }
}

impl<'a> Builder<'a> {
    pub(super) fn new(items: &'a [DerivedItem<'a>]) -> Result<Self> {
        if matches!(items.first(), None | Some(DerivedItem::Coded(_))) {
            return Err(Invalid("expected a derived primary"));
        }
        Self::graph(items, Role::Image)
    }

    pub(super) fn overlay(items: &'a [DerivedItem<'a>], icc: bool) -> Result<Self> {
        if matches!(items.first(), None | Some(DerivedItem::Coded(_))) {
            return Err(Invalid("expected a derived overlay input"));
        }
        Self::graph(items, Role::Overlay { icc })
    }

    pub(super) fn alpha(&self, items: &'a [DerivedItem<'a>]) -> Result<Self> {
        let mask = self.independent_alpha(items)?;
        if mask.display != self.display {
            return Err(Invalid("derived alpha layout"));
        }
        Ok(mask)
    }

    fn independent_alpha(&self, items: &'a [DerivedItem<'a>]) -> Result<Self> {
        let mask = Self::graph(items, Role::Alpha)?;
        if mask.first.kind != self.first.kind || mask.first.layout.chroma != 0 {
            return Err(Invalid("derived alpha layout"));
        }
        Ok(mask)
    }

    fn graph(items: &'a [DerivedItem<'a>], role: Role) -> Result<Self> {
        if items.len() > MAX_ITEMS {
            return Err(Limit);
        }
        let first = items
            .iter()
            .find_map(|item| match item {
                DerivedItem::Coded(file) => Some(role.parse(file)),
                _ => None,
            })
            .ok_or(Invalid("missing coded source"))??;
        let mut builder = Self {
            items,
            first,
            plans: (0..items.len()).map(|_| None).collect(),
            path: Vec::new(),
            visits: 0,
            bytes: 0,
            pixels: 0,
            depth: 0,
            transforms: 0,
            display: (0, 0),
            role,
        };
        builder.display = builder.visit(1, 0)?.0;
        if builder.plans.iter().any(Option::is_none) {
            return Err(Invalid("unreachable derived image item"));
        }
        Ok(builder)
    }

    // Walk shared subtrees for every use so the budgets account for actual
    // decode work. Only the final plans and packets are stored once per ID.
    fn visit(&mut self, id: u32, ops: usize) -> Result<(Size, u8)> {
        if self.visits == MAX_ITEMS
            || self.path.len() > MAX_DERIVED_DEPTH
            || ops > MAX_DERIVED_TRANSFORMS
        {
            return Err(Limit);
        }
        self.visits += 1;
        self.depth = self.depth.max(self.path.len());
        if id == 0 || id as usize > self.items.len() || self.path.contains(&id) {
            return Err(Invalid("derived image reference"));
        }
        self.path.push(id);
        let index = id as usize - 1;
        let clap;
        let (size, chroma, transforms, payload) = match self.items[index] {
            DerivedItem::Coded(file) => {
                let source = self.role.parse(file)?;
                let first = &self.first;
                if source.kind != first.kind
                    || source.layout.chroma != first.layout.chroma
                    || source.fields.pixi != first.fields.pixi
                    || source.fields.colr != first.fields.colr
                    || source.kind == *b"av01" && source.fields.config != first.fields.config
                {
                    return Err(Invalid("inconsistent derived image sources"));
                }
                let size = dimensions(source.fields.ispe, None)?;
                check_size(size)?;
                clap = source
                    .fields
                    .clap
                    .map(|bytes| {
                        bytes
                            .try_into()
                            .map(GridTransform::CleanAperture)
                            .map_err(|_| Invalid("image aperture"))
                    })
                    .transpose()?;
                let payload = Payload::Coded {
                    packet: source.packet,
                    config: source.fields.config,
                };
                (size, source.layout.chroma, clap.as_slice(), payload)
            }
            DerivedItem::Identity { input, transforms } => {
                let (size, chroma) = self.visit(input, ops + transforms.len())?;
                (size, chroma, transforms, Payload::Identity(input))
            }
            DerivedItem::Grid {
                size,
                inputs,
                transforms,
            } => {
                check_size(size)?;
                let (chroma, data) = self.grid(size, inputs, ops + transforms.len())?;
                (
                    size,
                    chroma,
                    transforms,
                    Payload::Grid {
                        descriptor: data,
                        inputs,
                    },
                )
            }
        };
        if ops + transforms.len() > MAX_DERIVED_TRANSFORMS {
            return Err(Limit);
        }
        self.transforms = self.transforms.max(ops + transforms.len());
        let (chain, display, sampling) = Chain::new(transforms, size, chroma)?;
        let bytes = match &payload {
            Payload::Identity(_) => 0,
            Payload::Grid { descriptor, .. } => descriptor.len(),
            Payload::Coded { packet, .. } => packet.len(),
        };
        self.charge(size, bytes)?;
        self.plans[index] = Some(Plan {
            size: ispe(size),
            chain,
            payload,
        });
        self.path.pop();
        Ok((display, sampling))
    }

    fn charge(&mut self, (w, h): Size, bytes: usize) -> Result<()> {
        self.pixels += u64::from(w) * u64::from(h);
        self.bytes = self.bytes.checked_add(bytes).ok_or(Limit)?;
        if self.pixels > MAX_DERIVED_WORK || self.bytes > MAX_BYTES {
            return Err(Limit);
        }
        Ok(())
    }

    fn grid(&mut self, size: Size, inputs: &[u32], ops: usize) -> Result<(u8, [u8; 8])> {
        let (&first, rest) = inputs.split_first().ok_or(Invalid("empty grid"))?;
        let ((w, h), chroma) = self.visit(first, ops)?;
        let cols = size.0.div_ceil(w);
        let rows = size.1.div_ceil(h);
        if cols > 256 || rows > 256 || (cols * rows) as usize != inputs.len() {
            return Err(Invalid("derived grid coverage"));
        }
        if !aligned(
            chroma,
            (if cols > 1 { w } else { 0 }, if rows > 1 { h } else { 0 }),
        ) {
            return Err(Invalid("derived grid chroma alignment"));
        }
        let sampling = self.first.layout.chroma;
        if self.first.kind == *b"av01"
            && (w.min(h) < 64 || !aligned(sampling, (w, h)) || !aligned(sampling, size))
        {
            return Err(Invalid("AVIF grid tile dimensions"));
        }
        for &input in rest {
            if self.visit(input, ops)? != ((w, h), chroma) {
                return Err(Invalid("inconsistent derived grid tiles"));
            }
        }
        Ok((chroma, descriptor(size, cols, rows)))
    }
    // A subgraph has local one-based IDs. Compound writers can reserve
    // the root ID separately from its consecutive hidden descendants.
    pub(super) fn emit<'b>(
        &'b self,
        root: u16,
        children: u16,
        properties: &mut Properties<'b>,
        refs: &mut References,
        mut push: impl FnMut(Item<'b>),
    ) -> Result<()> {
        let first = &self.first;
        let av1 = first.kind == *b"av01";
        let map = |id: u32| {
            if id == 1 {
                root
            } else {
                children + (id - 2) as u16
            }
        };
        let colr = match self.role {
            Role::Image | Role::Overlay { .. } => first.fields.colr,
            Role::ToneMapInput | Role::IsoGain => Some(first.fields.colr.unwrap_or(PLANAR)),
            Role::Alpha | Role::AppleGain => None,
        };
        let profile = match colr {
            Some(colr) => properties.field(*b"colr", colr)?,
            None => 0,
        };
        let depth = properties.field(*b"pixi", first.fields.pixi)?;
        for (local, plan) in (1u32..).zip(&self.plans) {
            let id = map(local);
            let plan = plan
                .as_ref()
                .ok_or(Invalid("unreachable derived image item"))?;
            let size = properties.field(*b"ispe", &plan.size)?;
            let mut props = [size, profile, depth, 0];
            if local == 1 && matches!(self.role, Role::Alpha | Role::AppleGain) {
                props[1] = 0x80
                    | properties.field(
                        *b"auxC",
                        if matches!(self.role, Role::AppleGain) {
                            b"\0\0\0\0urn:com:apple:photo:2020:aux:hdrgainmap\0"
                        } else if av1 {
                            super::AV1_ALPHA
                        } else {
                            super::HEVC_ALPHA
                        },
                    )?;
            }
            let (kind, packet): (_, &[u8]) = match &plan.payload {
                Payload::Identity(input) => {
                    refs.derived(id, std::iter::once(map(*input)));
                    (b"iden", &[])
                }
                Payload::Grid { descriptor, inputs } => {
                    refs.derived(id, inputs.iter().copied().map(map));
                    (b"grid", descriptor)
                }
                Payload::Coded { packet, config } => {
                    props[3] =
                        0x80 | properties.field(if av1 { *b"av1C" } else { *b"hvcC" }, config)?;
                    (if av1 { b"av01" } else { b"hvc1" }, packet)
                }
            };
            push(Item {
                kind,
                packet,
                props,
                icc: 0,
                transforms: plan.chain.ids(properties)?,
            });
        }
        Ok(())
    }
}

/// Write an opaque HEIC or AVIF graph without transcoding. The first item
/// must be a grid or identity and is the sole visible image. Every other
/// item must be reachable from it. All coded sources must share the codec,
/// bit depth, sampling and colour description. Grids require equal displayed
/// tile dimensions and sampling. Nested derivations need not be MIAF
/// conformant, so this writer never advertises the `miaf` brand.
///
/// The graph is limited to 32 derived levels, 32 transforms on a path,
/// 1000 expanded item visits, 570,425,344 total pre-crop pixels and 256 MiB
/// of expanded data. The output also inherits the size, property and file
/// limits of [super::mux_grid].
pub fn mux_derived(items: &[DerivedItem<'_>]) -> Result<Vec<u8>> {
    mux_derived_with_auxiliaries(items, None, None)
}

/// Like [mux_derived], with optional full-image alpha and an ISO 21496-1
/// tone-mapped rendition. Both inputs are independent canonical single
/// images of the base codec. The graph's item IDs stay unchanged.
///
/// The alpha image is monochrome at 8, 10 or 12 bits, at the final display
/// size. Set its flag only when the base samples are already premultiplied.
/// The gain tuple supplies the texture, its metadata and the alternate
/// colour description, as in [crate::mux_iso_gain_map_grid]. Both textures
/// are in display coordinates, after all base crops and orientations.
/// HEVC padding is clipped by wrapping each affected input in a one-tile
/// grid. All extra items count towards the same expanded resource limits.
pub fn mux_derived_with_auxiliaries(
    items: &[DerivedItem<'_>],
    alpha: Option<(&[u8], bool)>,
    gain: Option<(&[u8], &IsoGainMapMetadata, Nclx)>,
) -> Result<Vec<u8>> {
    let mut builder = Builder::new(items)?;
    let display = builder.display;
    if gain.is_some() {
        builder.role = Role::ToneMapInput;
    }
    let extra = Auxiliaries::new(&builder.first, display, alpha, gain)?;
    if builder.visits + extra.count() > MAX_ITEMS {
        return Err(Limit);
    }
    extra.charge(|size, bytes| builder.charge(size, bytes))?;
    let av1 = builder.first.kind == *b"av01";
    let mut output = Vec::with_capacity(items.len() + extra.count());
    let mut properties = Properties::default();
    let mut refs = References::default();
    builder.emit(1, 2, &mut properties, &mut refs, |item| output.push(item))?;
    let tmap = extra.append(&mut output, &mut properties, &mut refs)?;
    write(
        &output,
        properties,
        refs,
        av1,
        extra.main,
        tmap.map(|id| (id, IsoPresentation::default())),
    )
}

/// Assemble a primary, optional independent alpha and optional ISO 21496-1
/// gain texture from separate graphs. Each slice uses its own one-based
/// IDs, with item 1 as its root. A single coded item is also a valid graph.
/// The file stores the primary graph first, then the gain graph and tone
/// map, then the alpha graph. Each graph's internal item order is preserved.
///
/// Each input reaches its own final display rectangle before joining.
/// Alpha is monochrome at 8, 10 or 12 bits, with the displayed dimensions
/// of the primary. Set its flag only for already premultiplied colour.
/// Gain format and scaling requirements follow [crate::mux_iso_gain_map_grid].
/// All graphs share the expanded work and file limits of [mux_derived].
pub fn mux_derived_with_graphs(
    items: &[DerivedItem<'_>],
    alpha: Option<(&[DerivedItem<'_>], bool)>,
    gain: Option<(&[DerivedItem<'_>], &IsoGainMapMetadata, Nclx)>,
) -> Result<Vec<u8>> {
    mux_graphs(items, alpha, gain, IsoPresentation::default(), false)
}

/// Write independent base, gain and optional alpha graphs as in
/// [mux_derived_with_graphs], with display properties on the two renditions.
pub fn mux_derived_with_presentation(
    items: &[DerivedItem<'_>],
    alpha: Option<(&[DerivedItem<'_>], bool)>,
    gain: (&[DerivedItem<'_>], &IsoGainMapMetadata, Nclx),
    presentation: IsoPresentation<'_>,
) -> Result<Vec<u8>> {
    mux_graphs(items, alpha, Some(gain), presentation, false)
}

/// Like [mux_derived_with_presentation], with an independent opacity
/// raster. After applying the two sets of transforms, each base pixel
/// at (x,y) uses mask sample (floor(x * mask_w / base_w),
/// floor(y * mask_h / base_h)). The flag indicates that stored colour
/// samples have already been multiplied by that coverage. Readers which
/// require identical display dimensions may reject this layout.
pub fn mux_derived_with_scaled_alpha(
    items: &[DerivedItem<'_>],
    alpha: (&[DerivedItem<'_>], bool),
    gain: (&[DerivedItem<'_>], &IsoGainMapMetadata, Nclx),
    presentation: IsoPresentation<'_>,
) -> Result<Vec<u8>> {
    mux_graphs(items, Some(alpha), Some(gain), presentation, true)
}

fn mux_graphs(
    items: &[DerivedItem<'_>],
    alpha: Option<(&[DerivedItem<'_>], bool)>,
    gain: Option<(&[DerivedItem<'_>], &IsoGainMapMetadata, Nclx)>,
    presentation: IsoPresentation<'_>,
    scaled_coverage: bool,
) -> Result<Vec<u8>> {
    let role = if gain.is_some() {
        Role::ToneMapInput
    } else {
        Role::Image
    };
    let mut base = Builder::graph(items, role)?;
    let av1 = base.first.kind == *b"av01";
    let map = if let Some((items, metadata, alt)) = gain {
        let texture = Builder::graph(items, Role::IsoGain)?;
        let tone = ToneMap::new(
            &base.first,
            base.display,
            &texture.first,
            texture.display,
            metadata,
            alt,
        )?;
        base.charge(base.display, tone.tmap.len())?;
        base.visits += 1;
        Some((texture, tone))
    } else {
        None
    };
    let coverage = if let Some((items, prem)) = alpha {
        let mask = if scaled_coverage {
            base.independent_alpha(items)?
        } else {
            base.alpha(items)?
        };
        if mask.display != base.display {
            base.charge(base.display, 0)?;
        }
        Some((mask, prem))
    } else {
        None
    };
    let count = check_work(
        &base,
        map.as_ref().map(|(g, _)| g),
        coverage.as_ref().map(|(g, _)| g),
    )?;
    let main = base.first.layout.chroma == 1
        && base.first.layout.depth == 8
        && map
            .as_ref()
            .is_none_or(|(graph, _)| graph.first.layout.chroma == 1)
        && coverage.is_none();
    let rendered = ispe(base.display);
    let mut properties = Properties::default();
    let mut refs = References::default();
    let mut output = Vec::with_capacity(count);
    base.emit(1, 2, &mut properties, &mut refs, |item| output.push(item))?;
    let tmap = if let Some((texture, tone)) = &map {
        let gain_id = output.len() as u16 + 1;
        texture.emit(gain_id, gain_id + 1, &mut properties, &mut refs, |item| {
            output.push(item)
        })?;
        let display_id = properties.field(*b"ispe", &rendered)?;
        output.push(tone.item(display_id, &mut properties)?);
        let tmap_id = output.len() as u16;
        refs.derived(tmap_id, [1, gain_id].into_iter());
        Some(tmap_id)
    } else {
        None
    };
    if let Some((mask, prem)) = &coverage {
        let mask_id = output.len() as u16 + 1;
        mask.emit(mask_id, mask_id + 1, &mut properties, &mut refs, |item| {
            output.push(item)
        })?;
        refs.alpha(mask_id, *prem);
    }
    debug_assert_eq!(output.len(), count);
    write(
        &output,
        properties,
        refs,
        av1,
        main,
        tmap.map(|id| (id, presentation)),
    )
}

// One metadata or tone-map item accompanies a gain graph. Its byte and
// visit costs are charged on the parent before summing the three graphs.
fn check_work(
    base: &Builder<'_>,
    map: Option<&Builder<'_>>,
    alpha: Option<&Builder<'_>>,
) -> Result<usize> {
    let mut count = base.items.len() + usize::from(map.is_some());
    let (mut visits, mut bytes, mut pixels) = (base.visits, base.bytes, base.pixels);
    for graph in map.into_iter().chain(alpha) {
        count += graph.items.len();
        visits += graph.visits;
        bytes = bytes.checked_add(graph.bytes).ok_or(Limit)?;
        pixels += graph.pixels;
    }
    if visits > MAX_ITEMS || pixels > MAX_DERIVED_WORK || bytes > MAX_BYTES {
        return Err(Limit);
    }
    Ok(count)
}

/// Assemble an HEVC SDR rendition and a half-resolution Apple Y8 gain map.
/// Every slice uses local, one-based input IDs. Crops and rotations precede
/// the size comparison. A supplied coverage graph must contain monochrome
/// 8/10/12-bit samples. Set the flag only for already associated colour.
///
/// The headroom is the linear ratio of peak to SDR white, in 1..=128.
/// Only the gain root carries the auxiliary type and its XMP reference.
/// This emits no ISO tone map and makes no claim about device playback.
pub fn mux_derived_with_apple_gain_map(
    items: &[DerivedItem<'_>],
    alpha: Option<(&[DerivedItem<'_>], bool)>,
    gain: &[DerivedItem<'_>],
    headroom: f32,
) -> Result<Vec<u8>> {
    if !(1.0..=128.0).contains(&headroom) {
        return Err(Invalid("Apple gain map headroom"));
    }
    let mut base = Builder::graph(items, Role::ToneMapInput)?;
    let map = Builder::graph(gain, Role::AppleGain)?;
    if base.first.kind != *b"hvc1"
        || base.first.layout.depth != 8
        || base.first.layout.chroma == 0
        || map.first.kind != *b"hvc1"
        || map.first.layout.depth != 8
        || map.first.layout.chroma != 0
        || (map.display.0 * 2, map.display.1 * 2) != base.display
    {
        return Err(Invalid("Apple gain map layout"));
    }
    let coverage = match alpha {
        Some((mask, prem)) => Some((base.alpha(mask)?, prem)),
        None => None,
    };
    let xmp = format!(
        "<x:xmpmeta xmlns:x=\"adobe:ns:meta/\">\
         <rdf:RDF xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\">\
         <rdf:Description xmlns:HDRGainMap=\"http://ns.apple.com/HDRGainMap/1.0/\" \
         HDRGainMap:HDRGainMapVersion=\"131072\" HDRGainMap:HDRGainMapHeadroom=\"{headroom}\"/>\
         </rdf:RDF></x:xmpmeta>"
    );
    base.charge((0, 0), xmp.len())?;
    base.visits += 1;
    let count = check_work(&base, Some(&map), coverage.as_ref().map(|(g, _)| g))?;
    let mut properties = Properties::default();
    let mut refs = References::default();
    let mut output = Vec::with_capacity(count);
    base.emit(1, 2, &mut properties, &mut refs, |item| output.push(item))?;
    let gain_id = output.len() as u16 + 1;
    map.emit(gain_id, gain_id + 1, &mut properties, &mut refs, |item| {
        output.push(item)
    })?;
    refs.link(b"auxl", gain_id, 1);
    if let Some((mask, prem)) = &coverage {
        let id = output.len() as u16 + 1;
        mask.emit(id, id + 1, &mut properties, &mut refs, |item| {
            output.push(item)
        })?;
        refs.alpha(id, *prem);
    }
    output.push(Item {
        kind: b"mime",
        packet: xmp.as_bytes(),
        props: [0; 4],
        icc: 0,
        transforms: [0; 3],
    });
    debug_assert_eq!(count, output.len());
    refs.link(b"cdsc", count as u16, gain_id);
    write(&output, properties, refs, false, false, None)
}
