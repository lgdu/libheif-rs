// SPDX-License-Identifier: LGPL-3.0-or-later
//! Explicit YCbCr resampling. The bilinear and average kernels follow
//! libheif v1.23.7 color-conversion/chroma_sampling.cc (© 2023 Dirk Farin).
use crate::{Format, PixelError, PlanarImage, PlanarInfo, reserve_pixels};

/// Filter for [`PlanarImage::resample_chroma`]. No implicit fallback.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChromaFilter {
    /// Replicate each 4:2:0 or 4:2:2 sample to produce 4:4:4.
    Nearest,
    /// Interpolate centered 4:2:0 or 4:2:2 samples to produce 4:4:4.
    Bilinear,
    /// Average 4:4:4 samples over 2×2 (4:2:0) or 2×1 (4:2:2) blocks.
    Average,
}

mod encoder;
mod location;

impl PlanarImage {
    /// Apply libheif's preferred encoder chroma conversion (bilinear upsampling,
    /// average downsampling) without changing the bit depth or color tags.
    /// Like `only_use_preferred_chroma_algorithm`, this keeps 4:2:0 ↔ 4:2:2
    /// conversion in YCbCr even if a path via RGB is available.
    /// The target is a [`Format::chroma_id`] of 1, 2, or 3. Returns `None`
    /// when the input is monochrome or already has the requested layout.
    pub fn convert_chroma(&self, chroma: u8) -> Result<Option<Self>, PixelError> {
        self.convert_encoder_chroma(chroma, true)
    }

    /// Convert an encoder input with libheif 1.23.7's default filters.
    /// With `only_use_preferred_chroma_algorithm` set to false, 4:2:0 ↔
    /// 4:2:2 may pass through RGB, including clipping and changes to Y.
    /// Set it to true to preserve Y, as in [`Self::convert_chroma`].
    /// The target is a [`Format::chroma_id`] of 1, 2 or 3. Monochrome
    /// and unchanged layouts are validated and return `None`.
    pub fn convert_encoder_chroma(
        &self,
        chroma: u8,
        only_use_preferred_chroma_algorithm: bool,
    ) -> Result<Option<Self>, PixelError> {
        use Format::*;
        let formats = match chroma {
            1 => [I420, I420p10, I420p12],
            2 => [I422, I422p10, I422p12],
            3 => [I444, I444p10, I444p12],
            _ => return Err(PixelError::Layout),
        };
        if self.format.chroma_id() == 0 {
            self.validate()?;
            return Ok(None);
        }
        let target = match self.format.bit_depth() {
            8 => formats[0],
            10 => formats[1],
            _ => formats[2],
        };
        if !only_use_preferred_chroma_algorithm
            && matches!((self.format.chroma_id(), chroma), (1, 2) | (2, 1))
        {
            if let Some(converted) = encoder::via_rgb(self, target)? {
                return Ok(Some(converted));
            }
        }
        crate::SequenceProfile::default().convert(self, target)
    }

    /// Resample U and V at the original bit depth. Y, dimensions, and
    /// source color are preserved. The result owns its tightly packed bytes.
    /// This operation leaves the default RGB decoding path unchanged.
    ///
    /// Only the directions specified by [`ChromaFilter`] are supported.
    /// Other layouts, bit-depth changes and malformed input return
    /// [`PixelError::Layout`]. Identity-matrix GBR returns
    /// [`PixelError::UnsupportedMatrix`]. For odd dimensions, partial
    /// averaging blocks include just the available samples.
    pub fn resample_chroma(
        &self,
        target: Format,
        filter: ChromaFilter,
    ) -> Result<Self, PixelError> {
        self.resample_channels(target, filter, false)
    }

    // The general converter also accepts legacy subsampled G/B/R. Only
    // nearest-neighbour expansion is defined for that representation.
    pub(super) fn resample_channels(
        &self,
        target: Format,
        filter: ChromaFilter,
        allow_gbr: bool,
    ) -> Result<Self, PixelError> {
        use ChromaFilter::*;
        if self.format.bit_depth() != target.bit_depth()
            || !matches!(
                (self.format.chroma_id(), target.chroma_id(), filter),
                (1 | 2, 3, Nearest | Bilinear) | (3, 1 | 2, Average)
            )
        {
            return Err(PixelError::Layout);
        }
        if self.source_color.matrix == 0 && !(allow_gbr && filter == Nearest) {
            return Err(PixelError::UnsupportedMatrix);
        }
        self.validate()?;
        let size =
            PlanarInfo::required_bytes(self.width, self.height, target).ok_or(PixelError::Limit)?;
        let mut bytes = reserve_pixels(size)?;
        let (w, h) = (self.width as usize, self.height as usize);
        let b = self.format.bytes_per_sample();
        let (y, uv) = self.bytes.split_at(w * h * b);
        bytes.extend_from_slice(y);
        let vertical = if filter == Average {
            target.chroma_divisor_y()
        } else {
            self.format.chroma_divisor_y()
        };
        for plane in uv.chunks_exact(uv.len() / 2) {
            if b == 1 {
                resample::<1>(&mut bytes, plane, w, h, vertical, filter);
            } else {
                resample::<2>(&mut bytes, plane, w, h, vertical, filter);
            }
        }
        debug_assert_eq!(bytes.len(), size);
        Ok(Self {
            width: self.width,
            height: self.height,
            source_color: self.source_color,
            format: target,
            bytes,
        })
    }
}

#[inline]
fn get<const B: usize>(row: &[u8], x: usize) -> u32 {
    if B == 1 {
        u32::from(row[x])
    } else {
        u32::from(u16::from_le_bytes([row[2 * x], row[2 * x + 1]]))
    }
}

#[inline]
fn put<const B: usize>(dst: &mut Vec<u8>, value: u32) {
    dst.extend_from_slice(&(value as u16).to_le_bytes()[..B]);
}

fn resample<const B: usize>(
    dst: &mut Vec<u8>,
    src: &[u8],
    width: usize,
    height: usize,
    dy: usize,
    filter: ChromaFilter,
) {
    let cw = width.div_ceil(2);
    match filter {
        ChromaFilter::Nearest => {
            for (y, row) in src.chunks_exact(cw * B).enumerate() {
                for pixel in row.chunks_exact(B).take(width / 2) {
                    dst.extend_from_slice(pixel);
                    dst.extend_from_slice(pixel);
                }
                if width % 2 != 0 {
                    dst.extend_from_slice(&row[row.len() - B..]);
                }
                if dy == 2 && 2 * y + 1 < height {
                    dst.extend_from_within(dst.len() - width * B..);
                }
            }
        }
        ChromaFilter::Bilinear => {
            let rows = height.div_ceil(dy);
            for y in 0..height {
                let cy = y / dy;
                let other = if dy == 1 {
                    cy
                } else if y % 2 == 0 {
                    cy.saturating_sub(1)
                } else {
                    (cy + 1).min(rows - 1)
                };
                let near = &src[cy * cw * B..][..cw * B];
                let far = &src[other * cw * B..][..cw * B];
                // Keep both fractional bits until the final horizontal
                // interpolation. Rounding between passes changes samples.
                let column = |x| 3 * get::<B>(near, x) + get::<B>(far, x);
                let mut left = column(0);
                put::<B>(dst, (left + 2) / 4);
                for x in 1..cw {
                    let right = column(x);
                    put::<B>(dst, (3 * left + right + 8) / 16);
                    put::<B>(dst, (left + 3 * right + 8) / 16);
                    left = right;
                }
                if width % 2 == 0 {
                    put::<B>(dst, (left + 2) / 4);
                }
            }
        }
        ChromaFilter::Average => {
            let pitch = width * B;
            for chunk in src.chunks(pitch * dy) {
                let top = &chunk[..pitch];
                let bottom = &chunk[chunk.len() - pitch..];
                let sum = |x| get::<B>(top, x) + get::<B>(bottom, x);
                for x in (0..width - 1).step_by(2) {
                    put::<B>(dst, (sum(x) + sum(x + 1) + 2) / 4);
                }
                if width % 2 != 0 {
                    // v1.23.7 skips the bottom-right chroma sample on
                    // odd-width 4:4:4 → 4:2:2. Always write the edge here.
                    put::<B>(dst, sum(width - 1).div_ceil(2));
                }
            }
        }
    }
}
