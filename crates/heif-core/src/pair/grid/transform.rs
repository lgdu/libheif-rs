// SPDX-License-Identifier: LGPL-3.0-or-later
//! Ordered transformative properties on the coded tiles and the derived canvas.
use super::{Invalid, Limit, Properties, Result, Size, Tiles, aligned};
use crate::{Orientation, grid_crop};

/// One ordered HEIF item property. Each item may have up to one aperture,
/// one rotation and one mirror. Coordinates refer to the image **after**
/// all preceding operations on that item.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GridTransform {
    /// Counterclockwise quarter turns from 0 to 3 (`irot`).
    Rotate(u8),
    /// Flip top and bottom (0) or left and right (1), as in libheif (`imir`).
    Mirror(u8),
    /// A non-empty in-bounds integer rectangle, written as a `clap`.
    Crop {
        left: u32,
        top: u32,
        width: u32,
        height: u32,
    },
    /// Raw big-endian `clap` payload for fractional apertures. Width, height
    /// and the two signed centre offsets are numerator/denominator pairs.
    /// [grid_crop] determines the resulting pixel rectangle.
    CleanAperture([u8; 32]),
}

impl GridTransform {
    /// Validate the ordered operations and return the displayed dimensions.
    /// This applies the same aperture rounding as the grid writer.
    pub fn display_size(size: (u32, u32), ops: &[Self]) -> Result<(u32, u32)> {
        super::check_size(size)?;
        Chain::new(ops, size, 3).map(|(_, display, _)| display)
    }

    /// The canonical rotation followed by mirror for an Exif orientation
    /// (1 through 8). For MIAF, place any crop before this sequence.
    pub fn from_exif_orientation(value: u8) -> Result<&'static [Self]> {
        use GridTransform::{Mirror, Rotate};
        Ok(match value {
            1 => &[],
            2 => &[Mirror(1)],
            3 => &[Rotate(2)],
            4 => &[Mirror(0)],
            5 => &[Rotate(3), Mirror(1)],
            6 => &[Rotate(3)],
            7 => &[Rotate(3), Mirror(0)],
            8 => &[Rotate(1)],
            _ => return Err(Invalid("Exif orientation")),
        })
    }

    /// Apply two Exif orientations in order. As with libheif's
    /// `heif_orientation_concat`, an out-of-range input gives identity (1).
    pub fn concat_orientation(first: u8, second: u8) -> u8 {
        // Encode as transpose, flip Y, flip X. The permutation converting
        // zero-based Exif indices to these bits is its own inverse.
        const CODE: [u8; 8] = [0, 1, 3, 2, 4, 5, 7, 6];
        let bits = |value: u8| CODE.get(value.wrapping_sub(1) as usize).copied();
        let (Some(mut a), Some(b)) = (bits(first), bits(second)) else {
            return 1;
        };
        if b & 4 != 0 {
            a = (a & 4) | ((a & 1) << 1) | ((a & 2) >> 1);
        }
        1 + CODE[(a ^ b) as usize]
    }
}

// Keep the geometry independent of the property IDs. Once validated, the
// same property IDs can be associated with the matching coverage items.
#[derive(Default)]
pub(in crate::pair) struct Chain {
    order: [Option<[u8; 4]>; 3],
    aperture: [u8; 32],
    rotation: [u8; 1],
    mirror: [u8; 1],
}

fn aperture((w, h): Size, left: u32, top: u32, width: u32, height: u32) -> Result<[u8; 32]> {
    if width == 0 || height == 0 || width > w || height > h || left > w - width || top > h - height
    {
        return Err(Invalid("grid crop rectangle"));
    }
    // Axes are bounded by the pixel limit. Express half-pixel centre offsets exactly.
    let dx = (2 * left + width) as i32 - w as i32;
    let dy = (2 * top + height) as i32 - h as i32;
    let mut out = [0; 32];
    let fields = [width, 1, height, 1, dx as u32, 2, dy as u32, 2];
    for (word, field) in out.chunks_exact_mut(4).zip(fields) {
        word.copy_from_slice(&field.to_be_bytes());
    }
    Ok(out)
}

impl Chain {
    pub(super) fn new(
        ops: &[GridTransform],
        mut size: Size,
        mut chroma: u8,
    ) -> Result<(Self, Size, u8)> {
        if ops.len() > 3 {
            return Err(Invalid("too many grid transforms"));
        }
        let mut chain = Self::default();
        for (i, &op) in ops.iter().enumerate() {
            let (w, h) = size;
            let (kind, orientation) = match op {
                GridTransform::Rotate(n @ 0..=3) => {
                    chain.rotation = [n];
                    (*b"irot", Some(Orientation::Rotate(n)))
                }
                GridTransform::Mirror(n @ 0..=1) => {
                    chain.mirror = [n];
                    (*b"imir", Some(Orientation::Mirror(n)))
                }
                GridTransform::Rotate(_) | GridTransform::Mirror(_) => {
                    return Err(Invalid("grid orientation"));
                }
                GridTransform::Crop {
                    left,
                    top,
                    width,
                    height,
                } => {
                    chain.aperture = aperture(size, left, top, width, height)?;
                    (*b"clap", None)
                }
                GridTransform::CleanAperture(payload) => {
                    chain.aperture = payload;
                    (*b"clap", None)
                }
            };
            if chain.order[..i].contains(&Some(kind)) {
                return Err(Invalid("duplicate grid transform"));
            }
            chain.order[i] = Some(kind);
            if let Some(op) = orientation {
                if op.needs_full_chroma(w, h, chroma) {
                    chroma = 3;
                }
                if matches!(op, Orientation::Rotate(1 | 3)) {
                    size = (h, w);
                }
            } else {
                let (x, y, cw, ch) = grid_crop(w, h, &chain.aperture)?;
                if !aligned(chroma, (x, y)) {
                    chroma = 3;
                }
                size = (cw, ch);
            }
        }
        Ok((chain, size, chroma))
    }

    // The operations supplied by the caller refer to the visible picture.
    // HEVC may have already used the sole permitted clap to hide padding.
    // If a new aperture is requested, express its effective pixel rectangle
    // in the padded raster at the same position in the operation sequence.
    pub(in crate::pair) fn single(
        ops: &[GridTransform],
        visible: Size,
        coded: Size,
        chroma: u8,
    ) -> Result<Self> {
        let (mut chain, _, _) = Self::new(ops, visible, chroma)?;
        if visible != coded {
            let (mut w, mut h) = visible;
            // Keep the four margins in clockwise order from the left edge.
            let mut margins = [0, 0, coded.0 - w, coded.1 - h];
            for &op in ops {
                match op {
                    GridTransform::Rotate(n) => {
                        margins.rotate_left(usize::from(n));
                        if n % 2 != 0 {
                            std::mem::swap(&mut w, &mut h);
                        }
                    }
                    GridTransform::Mirror(0) => margins.swap(1, 3),
                    GridTransform::Mirror(_) => margins.swap(0, 2),
                    GridTransform::Crop { .. } | GridTransform::CleanAperture(_) => {
                        let (x, y, cw, ch) = grid_crop(w, h, &chain.aperture)?;
                        let [left, top, right, bottom] = margins;
                        let size = (w + left + right, h + top + bottom);
                        chain.aperture = aperture(size, x + left, y + top, cw, ch)?;
                        break;
                    }
                }
            }
        }
        Ok(chain)
    }

    pub(in crate::pair) fn ids<'a>(&'a self, properties: &mut Properties<'a>) -> Result<[u8; 3]> {
        let mut ids = [0; 3];
        for (id, kind) in ids.iter_mut().zip(self.order.into_iter().flatten()) {
            let payload: &[u8] = match &kind {
                b"irot" => &self.rotation,
                b"imir" => &self.mirror,
                _ => &self.aperture,
            };
            *id = 0x80 | properties.field(kind, payload)?;
        }
        Ok(ids)
    }
}

pub(in crate::pair) struct Transforms {
    pub(in crate::pair) display: Size,
    canvas: Chain,
    tiles: Vec<Chain>,
}

impl Transforms {
    pub(in crate::pair) fn new(
        color: &Tiles<'_>,
        canvas: &[GridTransform],
        children: &[&[GridTransform]],
    ) -> Result<Self> {
        if !children.is_empty() && children.len() != color.files.len() {
            return Err(Invalid("grid transform count"));
        }
        let chroma = color.first.layout.chroma;
        let mut tiles = Vec::new();
        tiles.try_reserve_exact(children.len()).map_err(|_| Limit)?;
        let mut common = None;
        for ops in children {
            let (chain, extent, sampling) = Chain::new(ops, color.tile, chroma)?;
            if common
                .replace((extent, sampling))
                .is_some_and(|old| old != (extent, sampling))
            {
                return Err(Invalid("inconsistent transformed grid tiles"));
            }
            tiles.push(chain);
        }
        let ((w, h), sampling) = common.unwrap_or((color.tile, chroma));
        if color.size.0.div_ceil(w) != color.cols || color.size.1.div_ceil(h) != color.rows {
            return Err(Invalid("transformed grid coverage"));
        }
        if !aligned(
            sampling,
            (
                if color.cols > 1 { w } else { 0 },
                if color.rows > 1 { h } else { 0 },
            ),
        ) {
            return Err(Invalid("transformed grid chroma alignment"));
        }
        if !children.is_empty()
            && &color.first.kind == b"av01"
            && (w.min(h) < 64 || !aligned(chroma, (w, h)))
        {
            return Err(Invalid("transformed AVIF grid tile dimensions"));
        }
        let (canvas, display, _) = Chain::new(canvas, color.size, sampling)?;
        Ok(Self {
            canvas,
            tiles,
            display,
        })
    }

    pub(in crate::pair) fn attach<'a>(
        &'a self,
        items: &mut [super::Item<'_>],
        properties: &mut Properties<'a>,
    ) -> Result<()> {
        let (parent, tiles) = items.split_first_mut().ok_or(Invalid("empty grid"))?;
        parent.transforms = self.canvas.ids(properties)?;
        for (tile, chain) in tiles.iter_mut().zip(&self.tiles) {
            tile.transforms = chain.ids(properties)?;
        }
        Ok(())
    }
}
