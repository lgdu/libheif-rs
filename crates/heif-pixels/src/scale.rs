// SPDX-License-Identifier: LGPL-3.0-or-later
//! Nearest-neighbour scaling compatible with libheif v1.23.7,
//! HeifPixelImage::scale_nearest_neighbor (image/pixelimage.cc).
use crate::{Image, MAX_PIXELS, PixelError, PlanarImage, PlanarInfo, reserve_pixels};

/// Append a complete packed plane. B counts bytes in a sample or RGB pixel.
/// The source and target lengths are checked before scaling the first plane.
fn append_plane<const B: usize>(
    dst: &mut Vec<u8>,
    src: &[u8],
    (width, height): (usize, usize),
    (target_w, target_h): (usize, usize),
    (dx, dy): (usize, usize),
) {
    let stride = width.div_ceil(dx) * B;
    let cols = target_w.div_ceil(dx);
    let rows = target_h.div_ceil(dy);
    let pitch = cols * B;
    if (width, height) == (target_w, target_h) {
        dst.extend_from_slice(src);
        return;
    }

    // Even chroma samples use the full-image ratio. For subsampling by d,
    // x < ceil(target_w/d) implies x * width / target_w < width/d, so the
    // integer index always fits a source row of ceil(width/d) samples.
    let step = width / target_w;
    let fraction = width % target_w;
    let mut previous = None;
    for y in 0..rows {
        let iy = (y as u64 * height as u64 / target_h as u64) as usize;
        if previous == Some(iy) {
            dst.extend_from_within(dst.len() - pitch..);
            continue;
        }
        previous = Some(iy);
        let row = &src[iy * stride..][..stride];
        if width == target_w {
            dst.extend_from_slice(row);
            continue;
        }
        // Increment floor(x * width / target_w) exactly. This avoids both
        // per-pixel division and an auxiliary allocation for column indices.
        let (mut ix, mut remainder) = (0, 0);
        for _ in 0..cols {
            dst.extend_from_slice(&row[ix * B..][..B]);
            ix += step;
            remainder += fraction;
            if remainder >= target_w {
                remainder -= target_w;
                ix += 1;
            }
        }
    }
}

impl Image {
    /// Return a nearest-neighbour RGB8 thumbnail inside a square bound,
    /// or `None` if the image already fits. Following libheif, each scaled
    /// dimension rounds down to an even number. A zero dimension is invalid.
    pub fn thumbnail(&self, max_edge: u32) -> Result<Option<Self>, PixelError> {
        let (w, h) = (self.width, self.height);
        let pixels = w
            .checked_mul(h)
            .filter(|&n| (1..=MAX_PIXELS).contains(&n))
            .ok_or(PixelError::Limit)?;
        if self.rgb.len() != pixels as usize * 3 {
            return Err(PixelError::Layout);
        }
        let longest = w.max(h);
        if longest <= max_edge {
            return Ok(None);
        }
        let even = |n: u32| (u64::from(n) * u64::from(max_edge) / u64::from(longest)) as u32 & !1;
        let (width, height) = (even(w), even(h));
        if width == 0 || height == 0 {
            return Err(PixelError::Layout);
        }
        self.scale(width, height).map(Some)
    }

    /// Scale packed RGB8 by nearest neighbour into a new owned image.
    /// Coordinates start at the top-left pixel and round down. The source
    /// color description is preserved. Both sizes must be nonempty and
    /// within [`MAX_PIXELS`]. The source must contain exactly three bytes
    /// per pixel.
    pub fn scale(&self, width: u32, height: u32) -> Result<Self, PixelError> {
        let len = |w: u32, h: u32| {
            w.checked_mul(h)
                .filter(|&pixels| (1..=MAX_PIXELS).contains(&pixels))
                .map(|pixels| pixels as usize * 3)
                .ok_or(PixelError::Limit)
        };
        if self.rgb.len() != len(self.width, self.height)? {
            return Err(PixelError::Layout);
        }
        let mut rgb = reserve_pixels(len(width, height)?)?;
        append_plane::<3>(
            &mut rgb,
            &self.rgb,
            (self.width as usize, self.height as usize),
            (width as usize, height as usize),
            (1, 1),
        );
        Ok(Self {
            width,
            height,
            source_color: self.source_color,
            rgb,
        })
    }
}

impl PlanarImage {
    /// Scale into new tightly packed planes, preserving the format, source
    /// color description and all 8, 10 or 12 sample bits. Each output plane
    /// uses the full image's nearest-neighbour ratio, including when chroma
    /// dimensions round up at an odd edge.
    ///
    /// Both sizes must be nonempty and within [`MAX_PIXELS`]. A wrong byte
    /// count or nonzero unused sample bits return [`PixelError::Layout`].
    pub fn scale(&self, width: u32, height: u32) -> Result<Self, PixelError> {
        let format = self.format;
        let size = PlanarInfo::required_bytes(width, height, format).ok_or(PixelError::Limit)?;
        self.validate()?;
        let mut bytes = reserve_pixels(size)?;
        let source = (self.width as usize, self.height as usize);
        let target = (width as usize, height as usize);
        let mut data = self.bytes.as_slice();
        for plane in 0..format.plane_count() {
            let (dx, dy) = if plane == 0 {
                (1, 1)
            } else {
                (format.chroma_divisor(), format.chroma_divisor_y())
            };
            let count = source.0.div_ceil(dx) * source.1.div_ceil(dy);
            let (src, rest) = data.split_at(count * format.bytes_per_sample());
            data = rest;
            if format.bytes_per_sample() == 1 {
                append_plane::<1>(&mut bytes, src, source, target, (dx, dy));
            } else {
                append_plane::<2>(&mut bytes, src, source, target, (dx, dy));
            }
        }
        debug_assert_eq!(bytes.len(), size);
        Ok(Self {
            width,
            height,
            format,
            source_color: self.source_color,
            bytes,
        })
    }
}
