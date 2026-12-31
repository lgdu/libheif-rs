// SPDX-License-Identifier: LGPL-3.0-or-later
//! Assemble a HEIF ISO 21496-1 tone-mapped alternative. Never transform
//! or reinterpret the compressed HEVC or AV1 samples.
use super::{
    AV1_ALPHA, HEVC_ALPHA, Invalid, Limit, PLANAR, Result, Source, Unsupported,
    collection::Properties,
    dimensions,
    grid::{
        GridView, Item, References, Size, Tiles, Transforms, check_size, descriptor, ispe, write,
    },
};
use crate::{IsoGainMapMetadata, IsoPresentation, Nclx, item::MAX_ITEMS};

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
    /// Check the two displayed dimensions before allocating or encoding
    /// a texture. A scalar map is full, half or quarter size. Three-channel
    /// HEVC maps preserve aspect ratio in 1:4..=1:1. AV1 colour maps have
    /// independent 1:8..=2:1 bounds on each axis.
    pub fn supports_dimensions(
        &self,
        codec: [u8; 4],
        base: (u32, u32),
        texture: (u32, u32),
    ) -> bool {
        let [w, h, x, y] = [base.0, base.1, texture.0, texture.1].map(u64::from);
        if [w, h, x, y].contains(&0) || !matches!(&codec, b"av01" | b"hvc1") {
            return false;
        }
        match self.channels {
            1 => [1, 2, 4].into_iter().any(|s| (w, h) == (s * x, s * y)),
            3 if &codec == b"av01" => x <= 2 * w && y <= 2 * h && w <= 8 * x && h <= 8 * y,
            3 => x <= w && w <= 4 * x && w * y == h * x,
            _ => false,
        }
    }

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
/// 8-bit SDR or 8/10-bit DCI-P3 ST 428 base for forward mapping,
/// or a 10-bit PQ/HLG base for reverse mapping.
/// Multi-tile AVIF requires tiles of at least 64×64 pixels aligned to
/// chroma subsampling. Gains are 8-bit monochrome for
/// one parameter set or 8/10-bit colour for three sets. The alternate NCLX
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
    mux(
        base_tiles,
        Some(GridView::new(size)),
        gain,
        None,
        metadata,
        alternate,
    )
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
        Some(GridView::new(size)),
        gain,
        Some((alpha, premultiplied)),
        metadata,
        alternate,
    )
}

/// Like [mux_iso_gain_map_grid], with ordered base tile and canvas transforms.
/// The gain texture is sampled relative to the **displayed** base. Optional
/// alpha is a separate full-canvas monochrome image in those final coordinates.
/// Its flag states whether the stored colour samples are already associated.
/// Neither gain nor alpha inherits the base properties a second time.
/// The writer copies all coded packets without transcoding.
pub fn mux_iso_gain_map_grid_with_transforms(
    base_tiles: &[&[u8]],
    view: GridView<'_>,
    gain: &[u8],
    alpha: Option<(&[u8], bool)>,
    metadata: &IsoGainMapMetadata,
    alternate: Nclx,
) -> Result<Vec<u8>> {
    mux(base_tiles, Some(view), gain, alpha, metadata, alternate)
}

fn mux(
    base_tiles: &[&[u8]],
    grid: Option<GridView<'_>>,
    gain: &[u8],
    alpha: Option<(&[u8], bool)>,
    metadata: &IsoGainMapMetadata,
    alternate: Nclx,
) -> Result<Vec<u8>> {
    mux_iso_gain_map_with_presentation(
        base_tiles,
        grid,
        gain,
        alpha,
        metadata,
        alternate,
        IsoPresentation::default(),
    )
}

/// Write the base and alternate display properties in the same operation
/// as the tone map. With no grid supply exactly one base file. A grid uses
/// the same tile, transform and coverage rules as
/// [mux_iso_gain_map_grid_with_transforms].
pub fn mux_iso_gain_map_with_presentation(
    base_tiles: &[&[u8]],
    grid: Option<GridView<'_>>,
    gain: &[u8],
    alpha: Option<(&[u8], bool)>,
    metadata: &IsoGainMapMetadata,
    alternate: Nclx,
    presentation: IsoPresentation<'_>,
) -> Result<Vec<u8>> {
    if grid.is_none() && base_tiles.len() != 1 {
        return Err(Invalid("expected one base image"));
    }
    if base_tiles.is_empty() || base_tiles.len() > MAX_ITEMS - 3 {
        return Err(Limit);
    }
    let first = Source::parse_for(base_tiles[0], true)?;
    let view = grid.unwrap_or_else(|| GridView::new(first.layout.visible));
    let size = view.size;
    check_size(size)?;
    let av1 = &first.kind == b"av01";
    let direct = av1 && grid.is_none();
    let tiles = Tiles::new(base_tiles, first, size)?;
    if av1 && base_tiles.len() > 1 && !tiles.valid_avif_tile() {
        return Err(Invalid("AVIF grid tile dimensions"));
    }
    let first = &tiles.first;
    let transforms = Transforms::new(&tiles, view.canvas, view.tiles)?;
    let display = transforms.display;

    let extra = Auxiliaries::new(first, display, alpha, Some((gain, metadata, alternate)))?;
    let count = base_tiles.len() + usize::from(!direct) + extra.count();
    if count > MAX_ITEMS {
        return Err(Limit);
    }
    let base_grid = tiles.descriptor();
    let canvas = ispe(size);
    let mut properties = Properties::default();
    let mut items = Vec::with_capacity(count);
    let base_size = properties.field(*b"ispe", &canvas[..])?;
    let base_colour = properties.field(*b"colr", first.fields.colr.unwrap_or(PLANAR))?;
    let base_depth = properties.field(*b"pixi", first.fields.pixi)?;
    if !direct {
        items.push(Item {
            icc: 0,
            transforms: [0; 3],
            kind: b"grid",
            packet: &base_grid,
            props: [base_size, base_colour, base_depth, 0],
        });
    }
    tiles.append(
        &mut items,
        &mut properties,
        Some(base_colour),
        base_depth,
        view.tiles,
    )?;
    if !direct {
        transforms.attach(&mut items, &mut properties)?;
    }
    let mut refs = References::default();
    if !direct {
        refs.derived(1, 2..items.len() as u16 + 1);
    }
    let tmap = extra.append(&mut items, &mut properties, &mut refs)?;
    debug_assert_eq!(items.len(), count);
    write(
        &items,
        properties,
        refs,
        av1,
        extra.main,
        tmap.map(|id| (id, presentation)),
    )
}

// Plain grids and nested derived images share the same auxiliary layout.
// All auxiliary coordinates are relative to the displayed primary.
pub(super) struct Auxiliaries<'a> {
    alpha: Option<(Source<'a>, bool)>,
    gain: Option<Gain<'a>>,
    rendered: [u8; 12],
    alpha_grid: [u8; 8],
    av1: bool,
    pub(super) main: bool,
}

struct Gain<'a> {
    source: Source<'a>,
    tone: ToneMap,
    canvas: [u8; 12],
    grid: [u8; 8],
}

impl<'a> Gain<'a> {
    fn new(
        first: &Source<'_>,
        display: Size,
        gain: &'a [u8],
        metadata: &IsoGainMapMetadata,
        alternate: Nclx,
    ) -> Result<Self> {
        let source = Source::parse(gain)?;
        let size = source.layout.visible;
        let tone = ToneMap::new(first, display, &source, size, metadata, alternate)?;
        Ok(Self {
            source,
            tone,
            canvas: ispe(size),
            grid: descriptor(size, 1, 1),
        })
    }
}

// Validation depends on the displayed texture size and its coded format,
// independently of the derivation that produced the texture.
pub(super) struct ToneMap {
    pub(super) tmap: Vec<u8>,
    alt: [u8; 11],
    sdr: bool,
}

impl ToneMap {
    pub(super) fn new(
        first: &Source<'_>,
        display: Size,
        gain: &Source<'_>,
        gain_display: Size,
        metadata: &IsoGainMapMetadata,
        alternate: Nclx,
    ) -> Result<Self> {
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
        if !matches!(
            (alternate.primaries, alternate.transfer),
            (11, 13 | 16 | 17) | (1 | 9 | 12, 13 | 16 | 18)
        ) || !matches!(alternate.matrix, 0 | 1 | 5 | 6 | 9)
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

        if gain.kind != first.kind
            || first.layout.chroma == 0
            || if first.fields.cinema() {
                b > a || !matches!(first.layout.depth, 8 | 10)
            } else {
                first.layout.depth != if b > a { 10 } else { 8 }
            }
            || first.layout.depth == 10 && (first.layout.planar || first.layout.chroma != 1)
            || !(gain.layout.depth == 8 || gain.layout.depth == 10 && metadata.channels == 3)
            || (gain.layout.chroma == 0) != (metadata.channels == 1)
        {
            return Err(Unsupported("tmap image format"));
        }
        check_size(dimensions(gain.fields.ispe, None)?)?;
        if !metadata.supports_dimensions(first.kind, display, gain_display) {
            return Err(Unsupported("tone map scale"));
        }
        Ok(Self {
            tmap,
            alt,
            sdr: alternate.transfer == 13,
        })
    }

    pub(super) fn item<'a>(
        &'a self,
        display_size: u8,
        properties: &mut Properties<'a>,
    ) -> Result<Item<'a>> {
        let depths = if self.sdr {
            &[0, 0, 0, 0, 3, 8, 8, 8]
        } else {
            &[0, 0, 0, 0, 3, 10, 10, 10]
        };
        Ok(Item {
            icc: 0,
            transforms: [0; 3],
            kind: b"tmap",
            packet: &self.tmap,
            props: [
                display_size,
                properties.field(*b"colr", &self.alt)?,
                properties.field(*b"pixi", depths)?,
                0,
            ],
        })
    }
}

impl<'a> Auxiliaries<'a> {
    pub(super) fn new(
        first: &Source<'_>,
        display: Size,
        alpha: Option<(&'a [u8], bool)>,
        gain: Option<(&'a [u8], &IsoGainMapMetadata, Nclx)>,
    ) -> Result<Self> {
        let gain = gain
            .map(|(file, metadata, alt)| Gain::new(first, display, file, metadata, alt))
            .transpose()?;
        let alpha = if let Some((file, premultiplied)) = alpha {
            let mask = Source::parse(file)?;
            if mask.kind != first.kind || mask.layout.chroma != 0 || mask.layout.visible != display
            {
                return Err(Invalid("tone map alpha layout"));
            }
            check_size(dimensions(mask.fields.ispe, None)?)?;
            Some((mask, premultiplied))
        } else {
            None
        };
        // Monochrome HEVC alpha can require range extensions.
        let main = first.layout.chroma == 1
            && first.layout.depth == 8
            && gain
                .as_ref()
                .is_none_or(|map| map.source.layout.chroma == 1)
            && alpha.is_none();
        Ok(Self {
            alpha,
            gain,
            rendered: ispe(display),
            alpha_grid: descriptor(display, 1, 1),
            av1: &first.kind == b"av01",
            main,
        })
    }

    pub(super) fn count(&self) -> usize {
        self.gain
            .as_ref()
            .map_or(0, |map| 2 + usize::from(map.source.fields.clap.is_some()))
            + self
                .alpha
                .as_ref()
                .map_or(0, |(mask, _)| 1 + usize::from(mask.fields.clap.is_some()))
    }

    // Charge the supplementary items once against a derived graph's
    // existing expanded budget. Account for the physical coded image
    // and any one-tile canvas that clips its padding.
    pub(super) fn charge(&self, mut add: impl FnMut(Size, usize) -> Result<()>) -> Result<()> {
        if let Some(map) = &self.gain {
            add(dimensions(&self.rendered, None)?, map.tone.tmap.len())?;
        }
        for source in self
            .alpha
            .iter()
            .map(|(source, _)| source)
            .chain(self.gain.iter().map(|map| &map.source))
        {
            add(dimensions(source.fields.ispe, None)?, source.packet.len())?;
            if source.fields.clap.is_some() {
                add(source.layout.visible, self.alpha_grid.len())?;
            }
        }
        Ok(())
    }

    pub(super) fn append<'b>(
        &'b self,
        items: &mut Vec<Item<'b>>,
        properties: &mut Properties<'b>,
        refs: &mut References,
    ) -> Result<Option<u16>> {
        if self.alpha.is_none() && self.gain.is_none() {
            return Ok(None);
        }
        let av1 = self.av1;
        let codec = if av1 { b"av01" } else { b"hvc1" };
        let config = if av1 { b"av1C" } else { b"hvcC" };
        let display_size = properties.field(*b"ispe", &self.rendered)?;
        let tmap = if let Some(map) = &self.gain {
            let gain = &map.source;
            let wrapped = gain.fields.clap.is_some();
            let gid = items.len() as u16 + 1;
            let gain_colour = properties.field(*b"colr", gain.fields.colr.unwrap_or(PLANAR))?;
            let gain_depth = properties.field(*b"pixi", gain.fields.pixi)?;
            items.push(Item {
                icc: 0,
                transforms: [0; 3],
                kind: codec,
                packet: gain.packet,
                props: [
                    properties.field(*b"ispe", gain.fields.ispe)?,
                    gain_colour,
                    gain_depth,
                    0x80 | properties.field(*config, gain.fields.config)?,
                ],
            });
            items.push(map.tone.item(display_size, properties)?);
            if wrapped {
                items.push(Item {
                    icc: 0,
                    transforms: [0; 3],
                    kind: b"grid",
                    packet: &map.grid,
                    props: [
                        properties.field(*b"ispe", &map.canvas)?,
                        gain_colour,
                        gain_depth,
                        0,
                    ],
                });
                refs.derived(gid + 2, [gid].into_iter());
            }
            refs.derived(
                gid + 1,
                [1, if wrapped { gid + 2 } else { gid }].into_iter(),
            );
            Some(gid + 1)
        } else {
            None
        };
        // The alpha is attached to the primary, after all the tmap inputs so
        // the base and gain item IDs and the ordered dimg pair remain stable.
        if let Some((mask, premultiplied)) = &self.alpha {
            let aux =
                0x80 | properties.field(*b"auxC", if av1 { AV1_ALPHA } else { HEVC_ALPHA })?;
            let depth = properties.field(*b"pixi", mask.fields.pixi)?;
            let padded = mask.fields.clap.is_some();
            // Drop the temporary colour profile. Attach essential auxC to
            // the displayed alpha image, never to its padded source tile.
            items.push(Item {
                icc: 0,
                transforms: [0; 3],
                kind: codec,
                packet: mask.packet,
                props: [
                    properties.field(*b"ispe", mask.fields.ispe)?,
                    depth,
                    0x80 | properties.field(*config, mask.fields.config)?,
                    if padded { 0 } else { aux },
                ],
            });
            if padded {
                items.push(Item {
                    icc: 0,
                    transforms: [0; 3],
                    kind: b"grid",
                    packet: &self.alpha_grid,
                    props: [display_size, depth, aux, 0],
                });
            }
            let id = items.len() as u16;
            if padded {
                refs.derived(id, [id - 1].into_iter());
            }
            refs.alpha(id, *premultiplied);
        }
        Ok(tmap)
    }
}
