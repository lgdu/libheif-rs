// SPDX-License-Identifier: LGPL-3.0-or-later
//! Independent source and target formats for unassociated pixel data.
use crate::{
    ChromaDownsampling, ChromaFilter, ChromaUpsampling, Format, Nclx, PixelError, PlanarImage,
    PlanarInfo, SequenceColorOptions, reserve_pixels,
};

/// Contiguous rows with no padding. Planes and little-endian packed samples
/// use a byte at 8 bits and the low bits of a 16-bit word at higher depths.
/// Alpha, if requested, is the last plane or last packed component.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ColorLayout {
    Monochrome,
    Ycbcr420,
    Ycbcr422,
    Ycbcr444,
    /// R, G, B planes in that order.
    PlanarRgb,
    /// Interleaved RGB or RGBA, including single-byte components.
    RgbLe,
    /// Interleaved RGB or RGBA with big-endian 16-bit storage.
    RgbBe,
}

/// Pixel encoding only. Primaries, transfer curves and ICC transforms are
/// outside this operation. The matrix and range apply only to YCbCr.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ColorState {
    pub layout: ColorLayout,
    /// 8, 10 or 12 for all components including alpha.
    pub bit_depth: u8,
    pub alpha: bool,
    /// H.273 matrix coefficients. 2 defaults to 6. 0 denotes G, B, R.
    pub matrix: u16,
    pub full_range: bool,
}

#[derive(Debug)]
pub enum ColorConversionError {
    Pixels(PixelError),
    /// The pipeline cannot discard colour to generate a grayscale image.
    MonochromeTarget,
    /// No applicable expansion filter under strict selection.
    Upsampling,
    /// No applicable reduction filter under strict selection.
    Downsampling,
}

impl From<PixelError> for ColorConversionError {
    fn from(error: PixelError) -> Self {
        Self::Pixels(error)
    }
}

impl std::fmt::Display for ColorConversionError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Pixels(e) => e.fmt(f),
            Self::MonochromeTarget => f.write_str("colour to monochrome conversion unavailable"),
            Self::Upsampling => f.write_str("requested chroma upsampling unavailable"),
            Self::Downsampling => f.write_str("requested chroma downsampling unavailable"),
        }
    }
}

impl std::error::Error for ColorConversionError {}

impl ColorState {
    fn format(self) -> Result<Format, PixelError> {
        use ColorLayout::*;
        use Format::*;
        let depths = match self.layout {
            Monochrome => [I400, I400p10, I400p12],
            Ycbcr420 => [I420, I420p10, I420p12],
            Ycbcr422 => [I422, I422p10, I422p12],
            RgbBe if self.bit_depth == 8 => return Err(PixelError::Layout),
            _ => [I444, I444p10, I444p12],
        };
        match self.bit_depth {
            8 => Ok(depths[0]),
            10 => Ok(depths[1]),
            12 => Ok(depths[2]),
            _ => Err(PixelError::Layout),
        }
    }

    fn signal(self) -> Result<Nclx, PixelError> {
        let (matrix, full_range) = if self.rgb() {
            (0, true)
        } else if self.layout == ColorLayout::Monochrome {
            (6, true)
        } else {
            let matrix = match self.matrix {
                2 => 6,
                0 | 1 | 4..=7 | 9 => self.matrix,
                _ => return Err(PixelError::UnsupportedMatrix),
            };
            (matrix, self.full_range)
        };
        Ok(Nclx {
            matrix,
            full_range,
            primaries: 2,
            transfer: 2,
        })
    }

    fn rgb(self) -> bool {
        matches!(
            self.layout,
            ColorLayout::PlanarRgb | ColorLayout::RgbLe | ColorLayout::RgbBe
        )
    }

    /// Exact length for the indicated layout, including an optional alpha
    /// channel. Odd chroma dimensions round up.
    pub fn byte_len(self, width: u32, height: u32) -> Result<usize, PixelError> {
        let format = self.format()?;
        let base = PlanarInfo::required_bytes(width, height, format).ok_or(PixelError::Limit)?;
        Ok(base + usize::from(self.alpha) * (width * height) as usize * format.bytes_per_sample())
    }

    /// Convert without resizing. RGB and monochrome are full-range. Added
    /// alpha is opaque. Dropped alpha never composites the colour channels.
    /// Reducing depth discards low bits, increasing it repeats high bits.
    /// The input must have exactly `byte_len` bytes with zero unused bits.
    ///
    /// Uses version 1 of the sequence filter preferences. Strict selection
    /// rejects unavailable filters only if resampling is actually needed.
    /// SharpYUV is unavailable here. Subsampled GBR requires nearest sampling.
    pub fn convert(
        self,
        width: u32,
        height: u32,
        input: &[u8],
        target: Self,
        options: SequenceColorOptions,
    ) -> Result<Vec<u8>, ColorConversionError> {
        use ColorConversionError::*;
        let source = self.format()?;
        let dest = target.format()?;
        let from = self.signal()?;
        let to = target.signal()?;
        let out_len = target.byte_len(width, height)?;
        if options.version != 1 || input.len() != self.byte_len(width, height)? {
            return Err(PixelError::Layout.into());
        }
        let n = (width * height) as usize;
        let b = source.bytes_per_sample();
        let read = |i: usize| match (b, self.layout) {
            (1, _) => input[i] as u16,
            (_, ColorLayout::RgbBe) => u16::from_be_bytes([input[2 * i], input[2 * i + 1]]),
            _ => u16::from_le_bytes([input[2 * i], input[2 * i + 1]]),
        };
        if b == 2 && (0..input.len() / b).any(|i| read(i) >= 1 << self.bit_depth) {
            return Err(PixelError::Layout.into());
        }
        let mono = source.plane_count() == 1;
        if dest.plane_count() == 1 && !mono {
            return Err(MonochromeTarget);
        }
        // Layout, depth and alpha changes alone need no resampling.
        let direct = source.chroma_id() == dest.chroma_id() && from == to;
        if direct && self.layout == target.layout && self.bit_depth == target.bit_depth {
            // A planar alpha plane is a suffix, so attaching or removing it
            // can use a single output allocation even for subsampled GBR.
            if self.alpha == target.alpha
                || !matches!(self.layout, ColorLayout::RgbLe | ColorLayout::RgbBe)
            {
                let mut output = reserve_pixels(out_len)?;
                output.extend_from_slice(&input[..out_len.min(input.len())]);
                let opaque = ((1u16 << self.bit_depth) - 1).to_le_bytes();
                while output.len() < out_len {
                    output.extend_from_slice(&opaque[..b]);
                }
                return Ok(output);
            }
        }
        let up = !direct && matches!(source.chroma_id(), 1 | 2);
        let down = !direct && matches!(dest.chroma_id(), 1 | 2);
        let strict = options.only_use_preferred_chroma_algorithm;
        let bilinear = options.upsampling == ChromaUpsampling::Bilinear;
        let nearest = options.downsampling == ChromaDownsampling::Nearest;
        if up && strict && from.matrix == 0 && bilinear {
            return Err(Upsampling);
        }
        if down
            && strict
            && (options.downsampling == ChromaDownsampling::SharpYuv || to.matrix == 0 && !nearest)
        {
            return Err(Downsampling);
        }

        // Normalize RGB to planar GBR. Alpha stays in the borrowed input
        // until the final write, never passing through the colour matrix.
        let color_len = input.len() - usize::from(self.alpha) * n * b;
        let mut bytes = reserve_pixels(color_len)?;
        if self.rgb() {
            for k in [1, 2, 0] {
                for i in 0..n {
                    let value = read(self.rgb_index(i, k, n));
                    bytes.extend_from_slice(&value.to_le_bytes()[..b]);
                }
            }
        } else {
            bytes.extend_from_slice(&input[..color_len]);
        }
        let mut image = PlanarImage {
            width,
            height,
            source_color: from,
            format: source,
            bytes,
        };
        let full = match self.bit_depth {
            8 => Format::I444,
            10 => Format::I444p10,
            _ => Format::I444p12,
        };
        if up {
            let filter = if bilinear && from.matrix != 0 {
                ChromaFilter::Bilinear
            } else {
                ChromaFilter::Nearest
            };
            image = image.resample_channels(full, filter, true)?;
        }
        if from != to || mono && dest.plane_count() > 1 {
            image = image.convert_via_rgb(full, to)?;
        }
        if down {
            let reduced = Self {
                bit_depth: self.bit_depth,
                ..target
            }
            .format()?;
            image = if nearest || to.matrix == 0 {
                crate::sequence::nearest(&image, reduced)?
            } else {
                image.resample_chroma(reduced, ChromaFilter::Average)?
            };
        }

        let mut output = reserve_pixels(out_len)?;
        output.resize(out_len, 0);
        let step = dest.bytes_per_sample();
        let mut put = |i: usize, value: u16| {
            let value = source.rescale_alpha(value, dest);
            let encoded = if target.layout == ColorLayout::RgbBe {
                value.to_be_bytes()
            } else {
                value.to_le_bytes()
            };
            output[i * step..(i + 1) * step].copy_from_slice(&encoded[..step]);
        };
        for (i, sample) in image.bytes.chunks_exact(b).enumerate() {
            let value = if b == 1 {
                sample[0] as u16
            } else {
                u16::from_le_bytes([sample[0], sample[1]])
            };
            let offset = if target.rgb() {
                target.rgb_index(i % n, [1, 2, 0][i / n], n)
            } else {
                i
            };
            put(offset, value);
        }
        if target.alpha {
            for i in 0..n {
                let value = if !self.alpha {
                    (1 << self.bit_depth) - 1
                } else if self.rgb() {
                    read(self.rgb_index(i, 3, n))
                } else {
                    read(color_len / b + i)
                };
                let offset = if target.rgb() {
                    target.rgb_index(i, 3, n)
                } else {
                    image.bytes.len() / b + i
                };
                put(offset, value);
            }
        }
        Ok(output)
    }

    fn rgb_index(self, i: usize, channel: usize, n: usize) -> usize {
        if self.layout == ColorLayout::PlanarRgb {
            n * channel + i
        } else {
            (3 + usize::from(self.alpha)) * i + channel
        }
    }
}
