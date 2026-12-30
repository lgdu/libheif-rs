// SPDX-License-Identifier: LGPL-3.0-or-later
//! Borrow compressed tiles directly, without building or parsing intermediate grids.
use super::{EncodeError, GridEncoder, GridTransform, Invalid, Limit, Nclx};
use heif_core::{DerivedItem, IsoGainMapMetadata, IsoPresentation, ItemError};

/// One independent image in a multi-grid still. The encoder retains the
/// compressed tiles. Creating another view never re-encodes the samples.
#[derive(Clone, Copy)]
pub struct GridLayer<'a> {
    grid: &'a GridEncoder,
    transforms: &'a [GridTransform],
}

impl GridEncoder {
    /// Borrow a tiled image for use as a base, gain or coverage layer.
    /// Operations apply in order to this canvas after edge padding is clipped.
    /// Incomplete encoders can be viewed but cannot be written.
    pub fn layer<'a>(&'a self, transforms: &'a [GridTransform]) -> GridLayer<'a> {
        GridLayer {
            grid: self,
            transforms,
        }
    }
}

type Graph<'a> = [DerivedItem<'a>];
type Mask<'a> = Option<(&'a Graph<'a>, bool)>;

impl GridLayer<'_> {
    /// Attach a separately tiled monochrome coverage image to an opaque
    /// base. The visible dimensions must match after each canvas's own
    /// transforms. The flag describes already premultiplied samples.
    pub fn finish_with_alpha(
        self,
        alpha: Self,
        premultiplied: bool,
    ) -> Result<Vec<u8>, EncodeError> {
        self.write(Some((alpha, premultiplied)), None, |base, mask, _| {
            heif_core::mux_derived_with_graphs(base, mask, None)
        })
    }

    /// Write an ISO 21496-1 image from a completed base and a separately
    /// tiled gain texture. A scalar gain uses Y8, a three-channel gain
    /// uses 8- or 10-bit colour. Base profiles and scale constraints are the same
    /// as [heif_core::mux_derived_with_presentation].
    ///
    /// An RGBA or planar-with-alpha base supplies its own coverage.
    /// Alternatively pass an independent 8/10/12-bit monochrome grid
    /// with a flag indicating whether the colour is already associated.
    /// All supplied grids may have different tile sizes. The files are
    /// assembled in display coordinates without changing the samples.
    pub fn finish_iso(
        self,
        gain: Self,
        alpha: Option<(Self, bool)>,
        metadata: &IsoGainMapMetadata,
        alternate: Nclx,
        presentation: IsoPresentation<'_>,
    ) -> Result<Vec<u8>, EncodeError> {
        self.write(alpha, Some(gain), |base, mask, texture| {
            heif_core::mux_derived_with_presentation(
                base,
                mask,
                (texture, metadata, alternate),
                presentation,
            )
        })
    }

    /// Like [Self::finish_iso], but permit the supplied monochrome grid
    /// to have its own display resolution. No layer is re-encoded. Set
    /// the association flag only if the stored colour already uses the
    /// scaled coverage described by [heif_core::mux_derived_with_scaled_alpha].
    pub fn finish_iso_with_scaled_alpha(
        self,
        gain: Self,
        alpha: (Self, bool),
        metadata: &IsoGainMapMetadata,
        alternate: Nclx,
        presentation: IsoPresentation<'_>,
    ) -> Result<Vec<u8>, EncodeError> {
        self.write(Some(alpha), Some(gain), |base, mask, texture| {
            heif_core::mux_derived_with_scaled_alpha(
                base,
                mask.ok_or(ItemError::Missing("alpha grid"))?,
                (texture, metadata, alternate),
                presentation,
            )
        })
    }

    /// Write an Apple HEIC with a half-resolution Y8 gain layer and an
    /// XMP headroom ratio in 1..=128. Coverage follows [Self::finish_iso].
    #[cfg(not(heif_av1))]
    pub fn finish_apple(
        self,
        gain: Self,
        alpha: Option<(Self, bool)>,
        headroom: f32,
    ) -> Result<Vec<u8>, EncodeError> {
        self.write(alpha, Some(gain), |base, mask, texture| {
            heif_core::mux_derived_with_apple_gain_map(base, mask, texture, headroom)
        })
    }

    fn write(
        self,
        alpha: Option<(Self, bool)>,
        gain: Option<Self>,
        mux: impl FnOnce(&Graph<'_>, Mask<'_>, &Graph<'_>) -> Result<Vec<u8>, ItemError>,
    ) -> Result<Vec<u8>, EncodeError> {
        let associated = self.grid.input.association();
        if associated.is_some() && alpha.is_some() {
            return Err(Invalid("duplicate grid alpha"));
        }
        let mut count = 1 + self.grid.tiles.len() + usize::from(gain.is_some());
        if associated.is_some() {
            count += 1 + self.grid.tiles.len();
        }
        for layer in gain.into_iter().chain(alpha.map(|(mask, _)| mask)) {
            if layer.grid.input.association().is_some() {
                return Err(Invalid("auxiliary grid has alpha"));
            }
            if layer.grid.remaining != 0 {
                return Err(Invalid("incomplete auxiliary grid"));
            }
            count += 1 + layer.grid.tiles.len();
        }
        if self.grid.remaining != 0 {
            return Err(Invalid("incomplete grid"));
        }
        if count > 1000 {
            return Err(Limit);
        }

        // The three graphs use local IDs. Each root is 1, followed by
        // its tiles in raster order, regardless of submission order.
        let ids: Vec<u32> = (2..=count as u32).collect();
        let packets = |layer: Self, mask: bool| {
            let tiles = &layer.grid.tiles;
            let mut graph = Vec::with_capacity(tiles.len() + 1);
            graph.push(DerivedItem::Grid {
                size: layer.grid.size,
                inputs: &ids[..tiles.len()],
                transforms: layer.transforms,
            });
            for tile in tiles {
                let data = if mask {
                    tile.1.as_deref().ok_or(Invalid("missing alpha tile"))?
                } else {
                    tile.0.as_slice()
                };
                graph.push(DerivedItem::Coded(data));
            }
            Ok::<_, EncodeError>(graph)
        };
        let base = packets(self, false)?;
        let mask = match (associated, alpha) {
            (Some(prem), _) => Some((packets(self, true)?, prem)),
            (None, Some((layer, prem))) => Some((packets(layer, false)?, prem)),
            _ => None,
        };
        let texture = gain.map(|layer| packets(layer, false)).transpose()?;
        mux(
            &base,
            mask.as_ref().map(|(items, prem)| (items.as_slice(), *prem)),
            texture.as_deref().unwrap_or_default(),
        )
        .map_err(|error| match error {
            ItemError::Limit => Limit,
            ItemError::Invalid(reason) | ItemError::Unsupported(reason) => Invalid(reason),
            _ => EncodeError::Packet,
        })
    }
}
