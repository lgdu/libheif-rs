// SPDX-License-Identifier: LGPL-3.0-or-later
//! Pixel operations shared by the HEIC and AVIF decoders. Codec adapters
//! keep ownership of their native picture while rows are being consumed.
use heif_core::Nclx;

mod color;
mod i420;
pub use i420::{I420, i420_kernel, rgb_to_i420, rgb_to_i420_padded};

/// Shared ceiling for a decoded picture before any container crop.
pub const MAX_PIXELS: u32 = 142_606_336;

/// Sampling and storage of three full-resolution or subsampled Y, U, V planes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    /// 8-bit 4:2:0.
    I420,
    /// 10-bit 4:2:0, one 16-bit word per sample.
    I420p10,
    /// 8-bit 4:4:4.
    I444,
    /// 10-bit 4:4:4, one 16-bit word per sample.
    I444p10,
}

impl Format {
    pub fn bit_depth(self) -> u8 {
        match self {
            Self::I420p10 | Self::I444p10 => 10,
            Self::I420 | Self::I444 => 8,
        }
    }

    pub fn bytes_per_sample(self) -> usize {
        usize::from(self.bit_depth()).div_ceil(8)
    }

    /// Round up after dividing each luma dimension by this value.
    pub fn chroma_divisor(self) -> usize {
        match self {
            Self::I444 | Self::I444p10 => 1,
            Self::I420 | Self::I420p10 => 2,
        }
    }
}

/// A single live YUV picture. Return only visible, initialized rows as
/// bytes. 10-bit samples occupy the low bits of native-endian u16 words.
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

/// Visible Y, U and V planes in order, tightly packed in top-down rows.
/// In 4:2:0 each chroma dimension is half the luma dimension, rounded up.
/// 10-bit samples occupy the low bits of little-endian u16 words.
#[derive(Debug)]
pub struct PlanarImage {
    pub width: u32,
    pub height: u32,
    pub source_color: Nclx,
    pub format: Format,
    pub bytes: Vec<u8>,
}

/// Decoded bytes, either packed RGB8 or visible Y, U, V rows.
/// In both cases format describes the original decoder frame.
pub struct Output {
    pub width: u32,
    pub height: u32,
    pub bytes: Vec<u8>,
    pub color: Nclx,
    pub format: Format,
}

impl Output {
    /// Call for planar output only.
    pub fn into_planar(self) -> PlanarImage {
        PlanarImage {
            width: self.width,
            height: self.height,
            source_color: self.color,
            format: self.format,
            bytes: self.bytes,
        }
    }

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
    render_format(planes, width, height, color, planar, Format::I420)
}

/// Convert a live frame or copy its visible planes in Y, U, V order.
/// The packed planar representation uses little-endian words for 10 bits.
pub fn render_format(
    planes: &impl Planes,
    width: u32,
    height: u32,
    color: Nclx,
    planar: bool,
    format: Format,
) -> Result<Output, PixelError> {
    if width == 0 || height == 0 || width.checked_mul(height).ok_or(PixelError::Limit)? > MAX_PIXELS
    {
        return Err(PixelError::Limit);
    }
    let (w, h) = (width as usize, height as usize);
    let bytes = if planar {
        let mut pixels = Vec::new();
        let div = format.chroma_divisor();
        let bytes = format.bytes_per_sample();
        pixels
            .try_reserve_exact(bytes * (w * h + 2 * w.div_ceil(div) * h.div_ceil(div)))
            .map_err(|_| PixelError::Limit)?;
        for i in 0..3 {
            let scale = if i == 0 { 1 } else { div };
            for y in 0..h.div_ceil(scale) {
                let row = planes.row(i, y);
                if row.len() != bytes * w.div_ceil(scale) {
                    return Err(PixelError::Layout);
                }
                if cfg!(target_endian = "big") && bytes == 2 {
                    for word in row.chunks_exact(2) {
                        pixels.extend_from_slice(&[word[1], word[0]]);
                    }
                } else {
                    pixels.extend_from_slice(row);
                }
            }
        }
        pixels
    } else {
        color::rgb(planes, w, h, color, format)?
    };
    Ok(Output {
        width,
        height,
        bytes,
        color,
        format,
    })
}

pub fn color_kernel() -> &'static str {
    if color::vectorized() {
        "avx2"
    } else {
        "scalar"
    }
}
