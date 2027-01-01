// SPDX-License-Identifier: LGPL-3.0-or-later
//! Independent source and target formats for unassociated pixel data.
mod exact;
mod route;
#[cfg(heif_sharpyuv)]
pub(crate) mod sharp;
use crate::{
    ChromaDownsampling, ChromaFilter, ChromaUpsampling, Format, Nclx, PixelError, PlanarImage,
    PlanarInfo, SequenceColorOptions, reserve_pixels,
};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Conversion {
    Preserve,
    Libheif,
    LibheifFma,
}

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
    /// SharpYUV uses the single-threaded Rust backend for 4:2:0 by default.
    /// Subsampled GBR requires nearest sampling.
    /// When the only change is adding opaque alpha, the original colour
    /// planes are preserved. See [Self::convert_libheif] for the upstream
    /// RGB round trip on that operation.
    pub fn convert(
        self,
        width: u32,
        height: u32,
        input: &[u8],
        target: Self,
        options: SequenceColorOptions,
    ) -> Result<Vec<u8>, ColorConversionError> {
        self.convert_impl(width, height, input, target, options, Conversion::Preserve)
    }

    /// Reproduce libheif 1.23.7's chosen operators even when only adding
    /// opaque alpha to YCbCr or changing 10↔12 bits via SharpYUV. The RGB
    /// intermediate may clip or resample colour. This includes the original
    /// SharpYUV operator's 10→12 alpha replication. For states where libheif
    /// has no route, keep the extension provided by [Self::convert].
    pub fn convert_libheif(
        self,
        width: u32,
        height: u32,
        input: &[u8],
        target: Self,
        options: SequenceColorOptions,
    ) -> Result<Vec<u8>, ColorConversionError> {
        self.convert_impl(width, height, input, target, options, Conversion::Libheif)
    }

    /// Like [Self::convert_libheif], with explicit fused multiply-adds in
    /// the forward RGB → YCbCr matrix. Compute green first, then accumulate
    /// red and blue, each with one rounding. This matches a contracting
    /// build of libheif on AArch64. Other compilers can fuse differently.
    /// This choice does not change inverse, fixed-point or SharpYUV steps.
    pub fn convert_libheif_fma(
        self,
        width: u32,
        height: u32,
        input: &[u8],
        target: Self,
        options: SequenceColorOptions,
    ) -> Result<Vec<u8>, ColorConversionError> {
        self.convert_impl(
            width,
            height,
            input,
            target,
            options,
            Conversion::LibheifFma,
        )
    }

    fn convert_impl(
        self,
        width: u32,
        height: u32,
        input: &[u8],
        target: Self,
        options: SequenceColorOptions,
        mode: Conversion,
    ) -> Result<Vec<u8>, ColorConversionError> {
        use ColorConversionError::*;
        let match_libheif = mode != Conversion::Preserve;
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
        let add_yuv_alpha = !self.alpha && target.alpha && !mono && !self.rgb();
        if direct
            && self.layout == target.layout
            && self.bit_depth == target.bit_depth
            && !(match_libheif && add_yuv_alpha)
        {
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
        let sharp = options.downsampling == ChromaDownsampling::SharpYuv;
        let sharp_available =
            cfg!(heif_sharpyuv) && target.layout == ColorLayout::Ycbcr420 && to.matrix != 0;
        if down && strict && ((sharp && !sharp_available) || to.matrix == 0 && !nearest) {
            return Err(Downsampling);
        }

        // The route determines where quantization occurs. Layout steps
        // need no temporary image: RGB stays in G/B/R planes until export.
        let mut prefs = options;
        if sharp && !sharp_available && !strict {
            prefs.downsampling = ChromaDownsampling::Average;
            prefs.only_use_preferred_chroma_algorithm = true;
        }
        // libheif's plane depth operators require one 8-bit endpoint.
        // Only SharpYUV can change directly between two wide depths. Find
        // that route before considering the extra Rust depth operator.
        let wide_sharp = match_libheif
            && sharp_available
            && (!strict || sharp)
            && self.bit_depth != target.bit_depth
            && self.bit_depth > 8
            && target.bit_depth > 8;
        let path = if wide_sharp {
            route::plan(self, target, prefs, false)
        } else {
            None
        };
        let path = if let Some(path) = path {
            path
        } else if !direct || add_yuv_alpha {
            match route::plan(self, target, prefs, true) {
                Some(path) => path,
                None if direct => Vec::new(),
                None => return Err(Downsampling),
            }
        } else {
            Vec::new()
        };
        #[cfg(heif_sharpyuv)]
        let sharp_alpha = match_libheif
            && self.bit_depth == 10
            && target.bit_depth == 12
            && matches!(path.last(), Some((route::Step::Sharp, _)));
        let alpha_code = |v: u16| {
            // rgb2yuv_sharp.cc::Shift uses 8 - shift, even for 10-bit input.
            #[cfg(heif_sharpyuv)]
            if sharp_alpha {
                return (v << 2) | (v >> 6);
            }
            source.rescale_alpha(v, dest)
        };
        // A pure layout change does not affect sample values. Hand the
        // original storage directly to SharpYUV, including packed RGBA.
        // Never bypass a depth change or any other quantizing operation.
        #[cfg(heif_sharpyuv)]
        if self.rgb()
            && matches!(path.split_last(), Some(((route::Step::Sharp, _), prefix))
            if prefix.iter().all(|(step, _)| *step == route::Step::Layout))
        {
            let step = if self.layout == ColorLayout::PlanarRgb {
                b
            } else {
                (3 + usize::from(self.alpha)) * b
            };
            let mut bytes = sharp::SharpRgb {
                channels: [0, 1, 2].map(|c| &input[self.rgb_index(0, c, n) * b..]),
                strides: [width as usize * step; 3],
                step,
                depth: self.bit_depth,
                little_endian: self.layout != ColorLayout::RgbBe,
            }
            .convert_reserved(width, height, dest, to, out_len)?
            .bytes;
            if target.alpha {
                for i in 0..n {
                    let value = if self.alpha {
                        read(self.rgb_index(i, 3, n))
                    } else {
                        (1 << self.bit_depth) - 1
                    };
                    bytes.extend_from_slice(
                        &alpha_code(value).to_le_bytes()[..dest.bytes_per_sample()],
                    );
                }
            }
            return Ok(bytes);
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
        let mut state = self;
        for (op, next) in path {
            image = apply(image, state, op, next, mode)?;
            state = next;
        }
        if !target.rgb() && !target.alpha && image.format == dest {
            return Ok(image.bytes);
        }
        let converted = image.format;
        let original_step = b;
        let b = converted.bytes_per_sample();
        let mut output = reserve_pixels(out_len)?;
        output.resize(out_len, 0);
        let step = dest.bytes_per_sample();
        let mut put = |i: usize, value: u16| {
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
            put(offset, converted.rescale_alpha(value, dest));
        }
        if target.alpha {
            for i in 0..n {
                let value = if !self.alpha {
                    (1 << self.bit_depth) - 1
                } else if self.rgb() {
                    read(self.rgb_index(i, 3, n))
                } else {
                    read(color_len / original_step + i)
                };
                let offset = if target.rgb() {
                    target.rgb_index(i, 3, n)
                } else {
                    image.bytes.len() / b + i
                };
                put(offset, alpha_code(value));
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

fn apply(
    mut image: PlanarImage,
    src: ColorState,
    op: route::Step,
    dst: ColorState,
    mode: Conversion,
) -> Result<PlanarImage, PixelError> {
    use route::Step::*;
    let format = dst.format()?;
    let signal = dst.signal()?;
    let full = ColorState {
        layout: ColorLayout::Ycbcr444,
        ..src
    }
    .format()?;
    match op {
        Layout => Ok(image),
        Depth => {
            let mut bytes = reserve_pixels(
                PlanarInfo::required_bytes(image.width, image.height, format)
                    .ok_or(PixelError::Limit)?,
            )?;
            for part in image.bytes.chunks_exact(image.format.bytes_per_sample()) {
                let n = u16::from_le_bytes([part[0], part.get(1).copied().unwrap_or(0)]);
                bytes.extend_from_slice(
                    &image.format.rescale_alpha(n, format).to_le_bytes()
                        [..format.bytes_per_sample()],
                );
            }
            Ok(PlanarImage {
                format,
                bytes,
                ..image
            })
        }
        Bilinear => image.resample_chroma(format, ChromaFilter::Bilinear),
        Average => image.resample_chroma(format, ChromaFilter::Average),
        Gray420 => {
            let size = PlanarInfo::required_bytes(image.width, image.height, format)
                .ok_or(PixelError::Limit)?;
            let mut bytes = reserve_pixels(size)?;
            bytes.extend_from_slice(&image.bytes);
            let mid = (1u16 << (dst.bit_depth - 1)).to_le_bytes();
            while bytes.len() < size {
                bytes.extend_from_slice(&mid[..format.bytes_per_sample()]);
            }
            Ok(PlanarImage {
                format,
                source_color: signal,
                bytes,
                ..image
            })
        }
        ToRgb => {
            if src.matrix == 0
                && matches!(src.layout, ColorLayout::Ycbcr420 | ColorLayout::Ycbcr422)
            {
                image = image.resample_channels(full, ChromaFilter::Nearest, true)?;
            }
            let fixed = dst.layout == ColorLayout::RgbLe
                && dst.bit_depth == 8
                && src.layout == ColorLayout::Ycbcr420;
            image.rgb_route::<false>(format, signal, false, fixed)
        }
        FromRgb => {
            if signal.matrix == 0 && format != full {
                let gbr = image.convert_via_rgb(full, signal)?;
                return crate::sequence::nearest(&gbr, format);
            }
            let packed = src.layout == ColorLayout::RgbLe && src.bit_depth == 8;
            if mode == Conversion::LibheifFma {
                image.rgb_route::<true>(format, signal, packed, false)
            } else {
                image.rgb_route::<false>(format, signal, packed, false)
            }
        }
        #[cfg(heif_sharpyuv)]
        Sharp => sharp::convert(&image, format, signal),
    }
}
