// SPDX-License-Identifier: LGPL-3.0-or-later
//! Pixel operations shared by the HEIC and AVIF decoders. Codec adapters
//! keep ownership of their native picture while rows are being consumed.
use heif_core::Nclx;

mod color;
mod i420;
pub use i420::{I420, i420_kernel, rgb_to_i420, rgb_to_i420_padded};

/// Shared ceiling for an 8-bit picture before any container crop.
pub const MAX_PIXELS: u32 = 142_606_336;

/// A single live I420 picture. Return only visible, initialized samples
/// for each row. Chroma rows and columns use ceiling division by two.
pub trait Planes {
    fn row(&self, plane: usize, row: usize) -> &[u8];
}

#[derive(Debug)]
pub enum PixelError {
    Limit,
    UnsupportedMatrix,
    Layout,
}

/// Tightly packed, top-down RGB8. The color description identifies the
/// source YCbCr signal. No display-profile transform is applied.
#[derive(Debug)]
pub struct Image {
    pub width: u32,
    pub height: u32,
    pub source_color: Nclx,
    pub rgb: Vec<u8>,
}

/// The normal output is RGB8. The benchmark can additionally request the
/// visible I420 rows for byte comparison in a separate validation process.
pub struct Output {
    pub width: u32,
    pub height: u32,
    pub bytes: Vec<u8>,
    pub color: Nclx,
}

impl Output {
    /// Call for RGB8 output only.
    pub fn into_rgb(self) -> Image {
        Image {
            width: self.width,
            height: self.height,
            source_color: self.color,
            rgb: self.bytes,
        }
    }
}

/// The all-unspecified full-range tuple is libheif's undefined sentinel.
pub fn source_color(container: Option<Nclx>, bitstream: Nclx) -> Nclx {
    container
        .filter(|p| (p.primaries, p.transfer, p.matrix, p.full_range) != (2, 2, 2, true))
        .unwrap_or(bitstream)
}

pub fn render(
    planes: &impl Planes,
    width: u32,
    height: u32,
    color: Nclx,
    planar: bool,
) -> Result<Output, PixelError> {
    if width == 0 || height == 0 || width.checked_mul(height).ok_or(PixelError::Limit)? > MAX_PIXELS
    {
        return Err(PixelError::Limit);
    }
    let (w, h) = (width as usize, height as usize);
    let bytes = if planar {
        let mut pixels = Vec::new();
        pixels
            .try_reserve_exact(w * h + 2 * w.div_ceil(2) * h.div_ceil(2))
            .map_err(|_| PixelError::Limit)?;
        for i in 0..3 {
            let scale = if i == 0 { 1 } else { 2 };
            for y in 0..h.div_ceil(scale) {
                let row = planes.row(i, y);
                if row.len() != w.div_ceil(scale) {
                    return Err(PixelError::Layout);
                }
                pixels.extend_from_slice(row);
            }
        }
        pixels
    } else {
        color::rgb(planes, w, h, color)?
    };
    Ok(Output {
        width,
        height,
        bytes,
        color,
    })
}

pub fn color_kernel() -> &'static str {
    if color::vectorized() {
        "avx2"
    } else {
        "scalar"
    }
}
