// SPDX-License-Identifier: LGPL-3.0-or-later
//! Independent, lossless opacity grids for forward and reverse ISO gain maps.
use super::*;
use heif_core::uncompressed::RasterTransform;

/// An independently stored alpha image. The plane has one sample per pixel
/// of `size`. Its own transforms are applied before scaling to the displayed
/// base by nearest neighbour. Set `grids.alpha_tile_size` for this layer.
/// The base RGB passed to the encoder is straight for both storage modes.
///
/// Different resolutions are supported by libheif. For readers requiring
/// equal display sizes, use [encode_iso_gain_map_with_presentation] instead.
#[derive(Clone, Copy, Debug)]
pub struct IsoAlphaGrid<'a> {
    pub size: (u32, u32),
    pub plane: IsoAlphaInput<'a>,
    pub transforms: &'a [GridTransform],
}

#[derive(Clone, Copy)]
pub(super) enum Coverage<'a> {
    Matched(IsoAlphaInput<'a>),
    Grid(IsoAlphaGrid<'a>),
}

impl IsoAlphaGrid<'_> {
    /// Encode a base and a scalar or three-channel 8-bit gain texture.
    pub fn encode_iso_gain_map(
        self,
        base: IsoBase<'_>,
        gain: IsoGainInput<'_>,
        options: IsoEncodeOptions,
        grids: IsoGridOptions<'_>,
        tile_workers: u32,
        presentation: IsoPresentation<'_>,
    ) -> Result<Vec<u8>, EncodeError> {
        encode_texture(
            base,
            (gain, false),
            Some(Coverage::Grid(self)),
            options,
            Some(grids),
            tile_workers,
            presentation,
        )
    }

    /// Encode a base with a lossless three-channel 10-bit gain texture.
    pub fn encode_iso_gain_map_rgb10(
        self,
        base: IsoBase<'_>,
        gain: IsoRgb10Input<'_>,
        options: IsoEncodeOptions,
        grids: IsoGridOptions<'_>,
        tile_workers: u32,
        presentation: IsoPresentation<'_>,
    ) -> Result<Vec<u8>, EncodeError> {
        encode_texture(
            base,
            (wide_input(gain, options)?, true),
            Some(Coverage::Grid(self)),
            options,
            Some(grids),
            tile_workers,
            presentation,
        )
    }

    // Reproject only when associating colour. Keep the original coverage
    // packet at its native resolution and bit depth for the writer.
    pub(super) fn for_association(
        self,
        base_size: (u32, u32),
        base_ops: &[GridTransform],
    ) -> Result<Vec<u8>, EncodeError> {
        let base = RasterTransform::new(base_size, base_ops).map_err(container_error)?;
        let mask = RasterTransform::new(self.size, self.transforms).map_err(container_error)?;
        let (cw, ch) = base.display_size();
        let (aw, ah) = mask.display_size();
        let bpp = usize::from(self.plane.bit_depth).div_ceil(8);
        let len = (base_size.0 as usize)
            .checked_mul(base_size.1 as usize)
            .and_then(|v| v.checked_mul(bpp))
            .ok_or(Limit)?;
        let mut data = Vec::new();
        data.try_reserve_exact(len).map_err(|_| Limit)?;
        // Extend the nearest visible coverage over any cropped margins.
        // This also defines the neighbours used by chroma subsampling.
        let scale = |i: i64, from: u32, to: u32| {
            (i.clamp(0, i64::from(from) - 1) as u64 * u64::from(to) / u64::from(from)) as u32
        };
        for y in 0..base_size.1 {
            for x in 0..base_size.0 {
                let (u, v) = base.display(x, y);
                let (a, b) = mask.original(scale(u, cw, aw), scale(v, ch, ah));
                // Both affine transforms validate their visible corners.
                let start = (b as usize * self.size.0 as usize + a as usize) * bpp;
                data.extend_from_slice(&self.plane.samples[start..start + bpp]);
            }
        }
        Ok(data)
    }
}
