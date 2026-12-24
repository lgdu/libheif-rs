// SPDX-License-Identifier: LGPL-3.0-or-later
//! Derived graphs preserve source apertures and use the display rectangle
//! of each input, including at intermediate levels.
use super::super::{PLANAR, gain::Auxiliaries};
use super::transform::Chain;
use super::{
    GridTransform, Invalid, Item, Limit, MAX_BYTES, MAX_ITEMS, Properties, References, Result,
    Size, Source, aligned, check_size, descriptor, dimensions, ispe, write,
};
use crate::item::{MAX_DERIVED_DEPTH, MAX_DERIVED_TRANSFORMS, MAX_DERIVED_WORK};
use crate::{IsoGainMapMetadata, Nclx};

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

struct Builder<'a> {
    items: &'a [DerivedItem<'a>],
    first: Source<'a>,
    plans: Vec<Option<Plan<'a>>>,
    path: Vec<u32>,
    visits: usize,
    bytes: usize,
    pixels: u64,
}

impl Builder<'_> {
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
        if id == 0 || id as usize > self.items.len() || self.path.contains(&id) {
            return Err(Invalid("derived image reference"));
        }
        self.path.push(id);
        let index = id as usize - 1;
        let clap;
        let (size, chroma, transforms, payload) = match self.items[index] {
            DerivedItem::Coded(file) => {
                let source = Source::parse_for(file, true)?;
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
    if items.len() > MAX_ITEMS {
        return Err(Limit);
    }
    if matches!(items.first(), None | Some(DerivedItem::Coded(_))) {
        return Err(Invalid("expected a derived primary"));
    }
    let first = items
        .iter()
        .find_map(|item| match item {
            DerivedItem::Coded(file) => Some(Source::parse_for(file, true)),
            _ => None,
        })
        .ok_or(Invalid("missing coded source"))??;
    let mut builder = Builder {
        items,
        first,
        plans: (0..items.len()).map(|_| None).collect(),
        path: Vec::new(),
        visits: 0,
        bytes: 0,
        pixels: 0,
    };
    let (display, _) = builder.visit(1, 0)?;
    let extra = Auxiliaries::new(&builder.first, display, alpha, gain)?;
    if builder.visits + extra.count() > MAX_ITEMS {
        return Err(Limit);
    }
    extra.charge(|size, bytes| builder.charge(size, bytes))?;
    let first = builder.first;
    let av1 = first.kind == *b"av01";
    let mut output = Vec::with_capacity(items.len() + extra.count());
    let mut properties = Properties::default();
    // ISO gain maps require an explicit base profile. Otherwise leave
    // the colour description in the bitstream if there was no override.
    let profile = match first.fields.colr.or(gain.is_some().then_some(PLANAR)) {
        Some(colr) => properties.field(*b"colr", colr)?,
        None => 0,
    };
    let depth = properties.field(*b"pixi", first.fields.pixi)?;
    let mut refs = References::default();
    for (id, plan) in (1u16..).zip(&builder.plans) {
        let plan = plan
            .as_ref()
            .ok_or(Invalid("unreachable derived image item"))?;
        let size = properties.field(*b"ispe", &plan.size)?;
        let mut props = [size, profile, depth, 0];
        let (kind, packet): (_, &[u8]) = match &plan.payload {
            Payload::Identity(input) => {
                refs.derived(id, std::iter::once(*input as u16));
                (b"iden", &[])
            }
            Payload::Grid { descriptor, inputs } => {
                refs.derived(id, inputs.iter().map(|&v| v as u16));
                (b"grid", descriptor)
            }
            Payload::Coded { packet, config } => {
                props[3] =
                    0x80 | properties.field(if av1 { *b"av1C" } else { *b"hvcC" }, config)?;
                (if av1 { b"av01" } else { b"hvc1" }, packet)
            }
        };
        output.push(Item {
            kind,
            packet,
            props,
            transforms: plan.chain.ids(&mut properties)?,
        });
    }
    let tmap = extra.append(&mut output, &mut properties, &mut refs)?;
    write(&output, properties, refs, av1, extra.main, tmap)
}
