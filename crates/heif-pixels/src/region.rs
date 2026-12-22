// SPDX-License-Identifier: LGPL-3.0-or-later
//! Packed and strided planes, in the same order as PlanarImage. See libheif
//! v1.23.7 image/pixelimage.cc, extract_image_area and crop.
use crate::{
    ChromaFilter, Format, Nclx, PixelError, PlanarImage, PlanarInfo, PlaneView, reserve_pixels,
};

impl Format {
    fn divisors(self, plane: usize) -> (usize, usize) {
        if plane == 0 {
            (1, 1)
        } else {
            (self.chroma_divisor(), self.chroma_divisor_y())
        }
    }

    fn row_layout(self, w: u32, h: u32, plane: usize) -> (usize, usize) {
        let (dx, dy) = self.divisors(plane);
        (
            (w as usize).div_ceil(dx) * self.bytes_per_sample(),
            (h as usize).div_ceil(dy),
        )
    }
}

// Padding after the last visible row is optional. Never require a full
// stride on that row, or allow an overflowing stride to wrap the extent.
fn check(rows: usize, width: usize, stride: usize, available: usize) -> Result<(), PixelError> {
    let end = stride
        .checked_mul(rows - 1)
        .and_then(|n| n.checked_add(width));
    if stride < width || !matches!(end, Some(n) if n <= available) {
        return Err(PixelError::Layout);
    }
    Ok(())
}

impl PlaneView<'_> {
    /// Write each visible plane to its own (slice, byte stride) pair, leaving
    /// padding untouched. All destination extents are checked before the first
    /// write. Wide samples use little-endian words, even on big-endian hosts.
    pub fn copy_to_planes(&self, planes: &mut [(&mut [u8], usize)]) -> Result<(), PixelError> {
        if planes.len() != self.format().plane_count() {
            return Err(PixelError::Layout);
        }
        for (i, (data, stride)) in planes.iter().enumerate() {
            let (width, h) = self.format().row_layout(self.width(), self.height(), i);
            check(h, width, *stride, data.len())?;
        }
        for (i, (data, stride)) in planes.iter_mut().enumerate() {
            let (width, h) = self.format().row_layout(self.width(), self.height(), i);
            for (y, row) in data.chunks_mut(*stride).take(h).enumerate() {
                let src = self.row(i, y).ok_or(PixelError::Layout)?;
                row[..width].copy_from_slice(src);
                if cfg!(target_endian = "big") && self.format().bytes_per_sample() == 2 {
                    for word in row[..width].chunks_exact_mut(2) {
                        word.swap(0, 1);
                    }
                }
            }
        }
        Ok(())
    }
}

impl PlanarImage {
    /// Pack Y and optional U/V from (slice, byte stride) pairs. Padding
    /// bytes are ignored. Wide samples must be little-endian with zero high bits.
    pub fn from_planes(
        width: u32,
        height: u32,
        format: Format,
        source_color: Nclx,
        planes: &[(&[u8], usize)],
    ) -> Result<Self, PixelError> {
        let len = PlanarInfo::required_bytes(width, height, format).ok_or(PixelError::Limit)?;
        if planes.len() != format.plane_count() {
            return Err(PixelError::Layout);
        }
        for (i, (data, stride)) in planes.iter().enumerate() {
            let (pitch, h) = format.row_layout(width, height, i);
            check(h, pitch, *stride, data.len())?;
        }
        let mut bytes = reserve_pixels(len)?;
        for (i, (data, stride)) in planes.iter().enumerate() {
            let (pitch, h) = format.row_layout(width, height, i);
            for row in data.chunks(*stride).take(h) {
                bytes.extend_from_slice(&row[..pitch]);
            }
        }
        let img = Self {
            width,
            height,
            format,
            source_color,
            bytes,
        };
        img.validate()?;
        Ok(img)
    }

    /// Copy a rectangle starting inside this picture. Subsampled origins
    /// round up in each chroma plane. Unavailable samples and areas beyond
    /// the right and bottom edges are filled with zero, including chroma.
    /// To realign chroma at an odd origin, use [`Self::crop`] instead.
    pub fn extract_area(
        &self,
        x: u32,
        y: u32,
        width: u32,
        height: u32,
    ) -> Result<Self, PixelError> {
        if x >= self.width || y >= self.height {
            return Err(PixelError::Layout);
        }
        let format = self.format;
        let len = PlanarInfo::required_bytes(width, height, format).ok_or(PixelError::Limit)?;
        self.validate()?;
        let mut bytes = reserve_pixels(len)?;
        let mut src = self.bytes.as_slice();
        for i in 0..format.plane_count() {
            let (pitch, rows) = format.row_layout(self.width, self.height, i);
            let (out_pitch, out_rows) = format.row_layout(width, height, i);
            let (dx, dy) = format.divisors(i);
            let col = (x as usize).div_ceil(dx) * format.bytes_per_sample();
            let start = (y as usize).div_ceil(dy);
            let copy = (pitch - col).min(out_pitch);
            let lines = (rows - start).min(out_rows);
            for line in start..start + lines {
                let offset = line * pitch + col;
                bytes.extend_from_slice(&src[offset..offset + copy]);
                bytes.resize(bytes.len() + out_pitch - copy, 0);
            }
            bytes.resize(bytes.len() + (out_rows - lines) * out_pitch, 0);
            src = &src[pitch * rows..];
        }
        debug_assert_eq!(len, bytes.len());
        Ok(Self {
            width,
            height,
            format,
            source_color: self.source_color,
            bytes,
        })
    }

    /// Remove margins, converting subsampled input to 4:4:4 by bilinear
    /// interpolation first if the new origin falls between chroma samples.
    pub fn crop(&self, left: u32, right: u32, top: u32, bottom: u32) -> Result<Self, PixelError> {
        let extent = |n: u32, start: u32, end: u32| {
            n.checked_sub(start)
                .and_then(|v| v.checked_sub(end))
                .filter(|&v| v > 0)
                .ok_or(PixelError::Layout)
        };
        let w = extent(self.width, left, right)?;
        let h = extent(self.height, top, bottom)?;
        let (dx, dy) = self.format.divisors(1);
        if left as usize % dx != 0 || top as usize % dy != 0 {
            let target = match self.format.bit_depth() {
                8 => Format::I444,
                10 => Format::I444p10,
                _ => Format::I444p12,
            };
            return self
                .resample_chroma(target, ChromaFilter::Bilinear)?
                .extract_area(left, top, w, h);
        }
        self.extract_area(left, top, w, h)
    }

    /// Grow without rescaling. Existing visible samples stay at the top left.
    pub fn extend_with_zero(&self, width: u32, height: u32) -> Result<Self, PixelError> {
        if width < self.width || height < self.height {
            return Err(PixelError::Layout);
        }
        self.extract_area(0, 0, width, height)
    }
}
