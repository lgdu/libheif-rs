// SPDX-License-Identifier: LGPL-3.0-or-later
// Reference: libheif v1.23.7, color-conversion/{yuv2rgb,hdr_sdr,rgb2rgb}.cc.
// Keep the source precision up to the final channel write. In particular,
// converting via the public RGB8 result would lose low bits in every pixel.
#[cfg(target_arch = "x86_64")]
mod avx2;
#[cfg(all(target_arch = "aarch64", target_endian = "little"))]
mod neon;

use super::{coefficients, float_row, gbr_row, mono_row, rgba::normalize};
use crate::{AlphaPrecision, Format, MAX_PIXELS, Nclx, PixelError, PlaneView};

/// Tightly packed interleaved channels in 16-bit words, in display order.
/// RGBA preserves supplied coverage and uses the maximum value for opaque pictures.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WideFormat {
    RgbLe,
    RgbBe,
    RgbaLe,
    RgbaBe,
}

impl WideFormat {
    pub fn bytes_per_pixel(self) -> usize {
        match self {
            Self::RgbLe | Self::RgbBe => 6,
            Self::RgbaLe | Self::RgbaBe => 8,
        }
    }

    /// Number of bytes in a packed image, excluding any row padding.
    pub fn required_bytes(self, width: u32, height: u32) -> Option<usize> {
        let pixels = width.checked_mul(height)?;
        (1..=MAX_PIXELS)
            .contains(&pixels)
            .then(|| pixels as usize * self.bytes_per_pixel())
    }
}

/// RGB or RGBA with the low `bit_depth` bits of each word in use.
/// The depth is at least 10. With [`AlphaPrecision::Preserve`] it also
/// accommodates the original alpha depth. All channels use the same range.
#[derive(Debug)]
pub struct WideImage {
    pub width: u32,
    pub height: u32,
    pub bit_depth: u8,
    pub format: WideFormat,
    pub source_color: Nclx,
    pub bytes: Vec<u8>,
}

#[derive(Clone, Copy)]
enum RenderMode {
    Opaque,
    StoredAlpha,
    Avif,
}

impl PlaneView<'_> {
    /// Render the visible picture directly into owned wide RGB(A) storage.
    /// No HDR tone mapping, display transform or separate alpha decode.
    pub fn to_wide_rgb(&self, format: WideFormat) -> Result<WideImage, PixelError> {
        self.wide_image(format, RenderMode::Opaque)
    }

    /// AVIF adapter compatibility with the NCLX conversion in libheif 1.23.7.
    /// Like upstream, this approximates BT.2020 constant luminance as NCL.
    #[doc(hidden)]
    pub fn to_avif_wide_rgb(&self, format: WideFormat) -> Result<WideImage, PixelError> {
        self.wide_image(format, RenderMode::Avif)
    }

    /// Use the conversion order for stored alpha even when the coverage
    /// will be attached after assembling the independently tiled RGBA grid.
    #[doc(hidden)]
    pub fn to_wide_rgba_color(&self, format: WideFormat) -> Result<WideImage, PixelError> {
        if !matches!(format, WideFormat::RgbaLe | WideFormat::RgbaBe) {
            return Err(PixelError::Layout);
        }
        self.wide_image(format, RenderMode::StoredAlpha)
    }

    /// Render wide RGBA with [`AlphaPrecision::Preserve`].
    /// For stored alpha libheif can select a different color conversion
    /// order than for an opaque image with synthetic full coverage.
    pub fn to_wide_rgba(
        &self,
        format: WideFormat,
        alpha: &PlaneView<'_>,
    ) -> Result<WideImage, PixelError> {
        self.to_wide_rgba_with_precision(format, alpha, AlphaPrecision::default())
    }

    /// Like [`Self::to_wide_rgba`] with an explicit alpha precision policy.
    pub fn to_wide_rgba_with_precision(
        &self,
        format: WideFormat,
        alpha: &PlaneView<'_>,
        precision: AlphaPrecision,
    ) -> Result<WideImage, PixelError> {
        let depth = precision.wide_depth(self.format(), alpha.format());
        self.to_wide_rgba_at_depth(format, alpha, precision, depth)
    }

    /// Request 10 or 12 significant bits in each 16-bit RGBA word.
    /// Preserve scales the original coverage directly to this range.
    /// Libheif first applies the library's normal color-depth conversion,
    /// then rescales that wide result to the requested range. RGB is
    /// rescaled from the renderer's depth with rounding to nearest.
    pub fn to_wide_rgba_at_depth(
        &self,
        format: WideFormat,
        alpha: &PlaneView<'_>,
        precision: AlphaPrecision,
        depth: u8,
    ) -> Result<WideImage, PixelError> {
        if !matches!(depth, 10 | 12)
            || (self.width(), self.height()) != (alpha.width(), alpha.height())
        {
            return Err(PixelError::Layout);
        }
        let mut image = self.to_wide_rgba_color(format)?;
        let step = alpha.format().bytes_per_sample();
        for (y, row) in image
            .bytes
            .chunks_exact_mut(8 * image.width as usize)
            .enumerate()
        {
            let samples = alpha.row(0, y).ok_or(PixelError::Layout)?;
            let coverage = samples.chunks_exact(step).map(|word| {
                if step == 1 {
                    u16::from(word[0])
                } else {
                    u16::from_ne_bytes([word[0], word[1]])
                }
            });
            image.bit_depth = precision.pack_wide_alpha_at_depth(
                self.format(),
                alpha.format(),
                format,
                row,
                coverage,
                depth,
            )?;
        }
        Ok(image)
    }

    fn wide_image(&self, format: WideFormat, mode: RenderMode) -> Result<WideImage, PixelError> {
        let (width, height) = (self.width(), self.height());
        let len = format
            .required_bytes(width, height)
            .ok_or(PixelError::Limit)?;
        let mut bytes = crate::reserve_pixels(len)?;
        bytes.resize(len, 0);
        let bit_depth = self.write_wide(format, &mut bytes, mode)?;
        Ok(WideImage {
            width,
            height,
            bit_depth,
            format,
            source_color: self.source_color(),
            bytes,
        })
    }

    /// Write visible RGB(A) to a reusable slice, returning the effective
    /// channel depth. A short buffer and any unused tail are left untouched.
    pub fn write_wide_rgb(&self, format: WideFormat, output: &mut [u8]) -> Result<u8, PixelError> {
        self.write_wide(format, output, RenderMode::Opaque)
    }

    fn write_wide(
        &self,
        format: WideFormat,
        output: &mut [u8],
        mode: RenderMode,
    ) -> Result<u8, PixelError> {
        self.write_strided(
            format,
            output,
            self.width() as usize * format.bytes_per_pixel(),
            mode,
        )
    }

    /// Write one visible tile without allocating a packed intermediate.
    /// The slice starts at this tile's first pixel. Other columns and all
    /// padding, including any bytes after the last pixel, stay unchanged.
    #[doc(hidden)]
    pub fn write_wide_tile(
        &self,
        format: WideFormat,
        output: &mut [u8],
        stride: usize,
        stored_alpha: bool,
    ) -> Result<u8, PixelError> {
        let mode = if stored_alpha {
            if !matches!(format, WideFormat::RgbaLe | WideFormat::RgbaBe) {
                return Err(PixelError::Layout);
            }
            RenderMode::StoredAlpha
        } else {
            RenderMode::Opaque
        };
        self.write_strided(format, output, stride, mode)
    }

    fn write_strided(
        &self,
        format: WideFormat,
        output: &mut [u8],
        stride: usize,
        mode: RenderMode,
    ) -> Result<u8, PixelError> {
        let line = self.width() as usize * format.bytes_per_pixel();
        if stride < line {
            return Err(PixelError::Layout);
        }
        let required = stride
            .checked_mul(self.height() as usize - 1)
            .and_then(|len| len.checked_add(line))
            .ok_or(PixelError::Limit)?;
        let dst = output
            .get_mut(..required)
            .ok_or(PixelError::OutputTooSmall { required })?;
        #[cfg(all(target_arch = "aarch64", target_endian = "little"))]
        let simd = std::arch::is_aarch64_feature_detected!("neon");
        #[cfg(not(all(target_arch = "aarch64", target_endian = "little")))]
        let simd = super::vectorized();
        match format {
            WideFormat::RgbLe => render_strided::<6, true>(self, dst, stride, simd, mode),
            WideFormat::RgbBe => render_strided::<6, false>(self, dst, stride, simd, mode),
            WideFormat::RgbaLe => render_strided::<8, true>(self, dst, stride, simd, mode),
            WideFormat::RgbaBe => render_strided::<8, false>(self, dst, stride, simd, mode),
        }?;
        Ok(self.format().bit_depth().max(10))
    }
}

impl AlphaPrecision {
    /// Shared by native rows and assembled grids. The input RGB words
    /// already use the renderer's depth. Rescale them as needed while
    /// writing alpha in the same pass.
    #[doc(hidden)]
    pub fn pack_wide_alpha(
        self,
        color: Format,
        mask: Format,
        format: WideFormat,
        output: &mut [u8],
        samples: impl ExactSizeIterator<Item = u16>,
    ) -> Result<u8, PixelError> {
        self.pack_wide_alpha_at_depth(
            color,
            mask,
            format,
            output,
            samples,
            self.wide_depth(color, mask),
        )
    }

    fn wide_depth(self, color: Format, mask: Format) -> u8 {
        let rgb_depth = color.bit_depth().max(10);
        match self {
            Self::Preserve => rgb_depth.max(mask.bit_depth()),
            Self::Libheif => rgb_depth,
        }
    }

    fn pack_wide_alpha_at_depth(
        self,
        color: Format,
        mask: Format,
        format: WideFormat,
        output: &mut [u8],
        samples: impl ExactSizeIterator<Item = u16>,
        depth: u8,
    ) -> Result<u8, PixelError> {
        let le = match format {
            WideFormat::RgbaLe => true,
            WideFormat::RgbaBe => false,
            _ => return Err(PixelError::Layout),
        };
        if samples.len().checked_mul(8) != Some(output.len()) {
            return Err(PixelError::Layout);
        }
        let rgb_depth = color.bit_depth().max(10);
        let word = |v: u16| if le { v.to_le_bytes() } else { v.to_be_bytes() };
        // The two precision policies coincide when both inputs already
        // have the wide output depth. Leave all three colour words alone.
        if mask.bit_depth() == color.bit_depth() && mask.bit_depth() == depth {
            for (pixel, sample) in output.chunks_exact_mut(8).zip(samples) {
                pixel[6..].copy_from_slice(&word(sample));
            }
            return Ok(depth);
        }
        for (pixel, sample) in output.chunks_exact_mut(8).zip(samples) {
            if depth != rgb_depth {
                for channel in pixel[..6].chunks_exact_mut(2) {
                    let bytes = [channel[0], channel[1]];
                    let value = if le {
                        u16::from_le_bytes(bytes)
                    } else {
                        u16::from_be_bytes(bytes)
                    };
                    channel.copy_from_slice(&word(normalize(value, rgb_depth, depth)));
                }
            }
            let a = match self {
                Self::Preserve => normalize(sample, mask.bit_depth(), depth),
                Self::Libheif => normalize(mask.wide_alpha(sample, color), rgb_depth, depth),
            };
            pixel[6..].copy_from_slice(&word(a));
        }
        Ok(depth)
    }
}

impl Format {
    /// Stored coverage first follows color precision. Conversion of an
    /// 8-bit picture to wide RGBA then expands all four channels to 10 bits.
    #[doc(hidden)]
    #[inline]
    pub fn wide_alpha(self, sample: u16, color: Format) -> u16 {
        let matched = self.rescale_alpha(sample, color);
        if color.bit_depth() == 8 {
            expand(matched as u8)
        } else {
            matched
        }
    }
}

#[inline]
fn expand(x: u8) -> u16 {
    let n = u16::from(x);
    (n << 2) | (n >> 6)
}

#[inline]
fn pack<const B: usize, const LE: bool>(pixel: &mut [u8], [r, g, b]: [u16; 3], alpha: u16) {
    let word = |x: u16| if LE { x.to_le_bytes() } else { x.to_be_bytes() };
    pixel[..2].copy_from_slice(&word(r));
    pixel[2..4].copy_from_slice(&word(g));
    pixel[4..6].copy_from_slice(&word(b));
    if B == 8 {
        pixel[6..8].copy_from_slice(&word(alpha));
    }
}

#[cfg(test)]
fn render<const B: usize, const LE: bool>(
    view: &PlaneView<'_>,
    dst: &mut [u8],
    simd: bool,
    mode: RenderMode,
) -> Result<(), PixelError> {
    render_strided::<B, LE>(view, dst, view.width() as usize * B, simd, mode)
}

fn render_strided<const B: usize, const LE: bool>(
    view: &PlaneView<'_>,
    dst: &mut [u8],
    stride: usize,
    _simd: bool,
    mode: RenderMode,
) -> Result<(), PixelError> {
    let fmt = view.format();
    let profile = view.source_color();
    let mono = fmt.plane_count() == 1;
    let gbr = fmt.chroma_id() == 3 && profile.matrix == 0;
    let sub = fmt.chroma_divisor();
    let full = profile.full_range;
    let depth = fmt.bit_depth().max(10);
    let max = (1u16 << depth) - 1;
    let scale = (1 << (depth - 8)) as f32;
    // The upstream conversion graph expands 8-bit RGB after conversion
    // for 4:2:2, 4:4:4 and opaque RGBA. Otherwise mono or 4:2:0 first
    // expands YUV (including the implicit neutral chroma) to 10 bits.
    let expand_rgb = fmt.bit_depth() == 8
        && ((B == 8 && !matches!(mode, RenderMode::StoredAlpha))
            || matches!(fmt, Format::I422 | Format::I444));
    let coeffs = if mono {
        coefficients(2)?
    } else if gbr {
        [0.; 4]
    } else {
        match (mode, profile.matrix, profile.primaries) {
            // The intermediate YUV image inherits the pipeline's resolved
            // BT.601 matrix. Direct conversions read the original profile
            // and use the slightly rounded fallback coefficients instead.
            (_, 2, _) if fmt == Format::I420 && !expand_rgb => coefficients(6)?,
            (RenderMode::Avif, _, _) => super::avif_coefficients(profile)?,
            _ => coefficients(profile.matrix)?,
        }
    };
    let [r, gu, gv, b] = coeffs;
    let quantize = |value: f32| ((value + 0.5) as u16).min(max);
    // GCC on AArch64 contracts the four chroma products in libheif's
    // direct 4:2:0 RGB10 converter. Match this for scalar tails too.
    let arm_rgb10 = cfg!(all(target_arch = "aarch64", target_endian = "little"))
        && LE
        && B == 6
        && fmt == Format::I420p10
        && !full
        && profile.matrix == 9;
    // The generic upstream converter also contracts Y + C * coefficient
    // for full-range BT.601 RGB10 on AArch64. This path is used for both
    // AVIF images in an ISO pair. The 4:2:0 NEON kernel cannot read 4:4:4.
    let arm_full_444 = cfg!(all(target_arch = "aarch64", target_endian = "little"))
        && LE
        && B == 6
        && fmt == Format::I444p10
        && full
        && profile.matrix == 6;
    for (iy, padded) in dst.chunks_mut(stride).enumerate() {
        let row = &mut padded[..view.width() as usize * B];
        let y = view.row(0, iy).ok_or(PixelError::Layout)?;
        let cy = iy / fmt.chroma_divisor_y();
        let (u, v): (&[u8], &[u8]) = if mono {
            (&[], &[])
        } else {
            (
                view.row(1, cy).ok_or(PixelError::Layout)?,
                view.row(2, cy).ok_or(PixelError::Layout)?,
            )
        };
        if expand_rgb {
            let mut block = [0u8; 3 * 64];
            for (i, out) in row.chunks_mut(64 * B).enumerate() {
                let x = i * 64;
                let rgb = &mut block[..out.len() / B * 3];
                if mono {
                    mono_row::<0>(rgb, &y[x..]);
                } else if gbr {
                    gbr_row::<0>(rgb, &y[x..], &u[x..], &v[x..], full);
                } else if sub == 2 {
                    float_row::<0, true>(rgb, &y[x..], &u[x / 2..], &v[x / 2..], coeffs, full);
                } else {
                    float_row::<0, false>(rgb, &y[x..], &u[x..], &v[x..], coeffs, full);
                }
                for (pixel, src) in out.chunks_exact_mut(B).zip(rgb.chunks_exact(3)) {
                    pack::<B, LE>(pixel, [expand(src[0]), expand(src[1]), expand(src[2])], max);
                }
            }
            continue;
        }
        #[cfg(target_arch = "x86_64")]
        let start = if _simd && fmt.bit_depth() > 8 && (!gbr || full) {
            // SAFETY: runtime detection checked AVX2. The row lengths
            // were validated by PlaneView, and SIMD handles whole blocks.
            unsafe { avx2::blocks::<B, LE>(row, [y, u, v], fmt, coeffs, full, gbr) }
        } else {
            0
        };
        #[cfg(all(target_arch = "aarch64", target_endian = "little"))]
        let start = if _simd && arm_rgb10 {
            // SAFETY: write_wide checked NEON for RGB LE. The kernel
            // validates the complete blocks and returns the scalar tail.
            unsafe { neon::limited_420(row, y, u, v, coeffs) }
        } else if _simd && full && matches!(fmt, Format::I444p10 | Format::I444p12) {
            // SAFETY: little-endian NEON. All planes have equal width.
            // Only upstream's RGB10 LE BT.601 path contracts the products.
            unsafe { neon::full_444::<B, LE>(row, [y, u, v], coeffs, max, gbr, arm_full_444) }
        } else {
            0
        };
        #[cfg(not(any(
            target_arch = "x86_64",
            all(target_arch = "aarch64", target_endian = "little")
        )))]
        let start = 0;
        let read = |plane: &[u8], x: usize| {
            if fmt.bit_depth() == 8 {
                expand(plane[x])
            } else {
                u16::from_ne_bytes([plane[2 * x], plane[2 * x + 1]])
            }
        };
        for (x, pixel) in row.chunks_exact_mut(B).enumerate().skip(start) {
            let luma = read(y, x);
            let rgb = if mono && fmt.bit_depth() > 8 {
                [luma; 3]
            } else if gbr {
                let channel = |n: u16, gain: f32| {
                    if full {
                        n
                    } else {
                        quantize((n as f32 - 16. * scale) * gain)
                    }
                };
                [
                    channel(read(v, x), 1.1429),
                    channel(luma, 1.1689),
                    channel(read(u, x), 1.1429),
                ]
            } else {
                let chroma = |plane: &[u8]| {
                    let value = if mono {
                        expand(128)
                    } else {
                        read(plane, x / sub)
                    };
                    let centered = value as f32 - 128. * scale;
                    if full || mono {
                        centered
                    } else {
                        centered * 1.1429
                    }
                };
                let (cb, cr) = (chroma(u), chroma(v));
                let l = if full || mono {
                    luma as f32
                } else {
                    (luma as f32 - 16. * scale) * 1.1689
                };
                if arm_rgb10 || arm_full_444 {
                    [
                        quantize(r.mul_add(cr, l)),
                        quantize(gv.mul_add(cr, gu.mul_add(cb, l))),
                        quantize(b.mul_add(cb, l)),
                    ]
                } else {
                    [
                        quantize(l + r * cr),
                        quantize(l + gu * cb + gv * cr),
                        quantize(l + b * cb),
                    ]
                }
            };
            pack::<B, LE>(pixel, rgb, max);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ENCODE_COLOR, Planes};

    struct Row([Vec<u8>; 3]);
    impl Planes for Row {
        fn row(&self, plane: usize, _y: usize) -> &[u8] {
            &self.0[plane]
        }
    }

    #[test]
    fn strided_wide_tiles_only_write_visible_words() {
        for w in [1usize, 15, 16, 17, 129] {
            for f in [Format::I420, Format::I444p10, Format::I422p12] {
                let planes = Row(std::array::from_fn(|i| {
                    let n = if i == 0 {
                        w
                    } else {
                        w.div_ceil(f.chroma_divisor())
                    };
                    (0..n)
                        .flat_map(|x| {
                            let v = ((x * 81 + 22 * i) & 255) as u16;
                            v.to_ne_bytes().into_iter().take(f.bytes_per_sample())
                        })
                        .collect()
                }));
                let view = PlaneView::new(&planes, w as u32, 3, ENCODE_COLOR, f);
                use WideFormat::*;
                for layout in [RgbLe, RgbBe, RgbaLe, RgbaBe] {
                    for stored in [false, true] {
                        let row = w * layout.bytes_per_pixel();
                        let stride = row + 27;
                        let need = stride * 2 + row;
                        let mut bytes = vec![0xd7; need + 9];
                        assert!(
                            view.write_wide_tile(layout, &mut bytes[..need - 1], stride, stored)
                                .is_err()
                        );
                        assert!(
                            view.write_wide_tile(layout, &mut bytes, row - 1, stored)
                                .is_err()
                        );
                        assert!(
                            view.write_wide_tile(layout, &mut bytes, usize::MAX, stored)
                                .is_err()
                        );
                        assert!(bytes.iter().all(|&v| v == 0xd7));
                        let result = view.write_wide_tile(layout, &mut bytes, stride, stored);
                        if stored && layout.bytes_per_pixel() == 6 {
                            assert!(matches!(result, Err(PixelError::Layout)));
                            assert!(bytes.iter().all(|&v| v == 0xd7));
                            continue;
                        }
                        let packed = if stored {
                            view.to_wide_rgba_color(layout)
                        } else {
                            view.to_wide_rgb(layout)
                        }
                        .unwrap();
                        assert_eq!(result.unwrap(), packed.bit_depth);
                        for (y, line) in bytes.chunks(stride).enumerate() {
                            assert_eq!(&line[..row], &packed.bytes[y * row..(y + 1) * row]);
                            assert!(line[row..].iter().all(|&v| v == 0xd7));
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn unspecified_matrix_resolves_after_yuv_expansion_only() {
        let color = Nclx {
            primaries: 2,
            transfer: 2,
            matrix: 2,
            full_range: false,
        };
        // Both sides of a green rounding boundary in libheif's example.heic.
        for (yuv, rgb, direct_green) in [
            ([37, 140, 125], [81u16, 87, 199], 88),
            ([157, 46, 160], [870, 685, 0], 684),
        ] {
            let row = Row(yuv.map(|v| vec![v]));
            let view = PlaneView::new(&row, 1, 1, color, Format::I420);
            let image = view.to_wide_rgb(WideFormat::RgbLe).unwrap();
            assert_eq!(image.source_color, color);
            assert_eq!(image.bytes, rgb.map(u16::to_le_bytes).concat());
            let rgba = view.to_wide_rgba_color(WideFormat::RgbaBe).unwrap();
            assert_eq!(rgba.bytes[..6], rgb.map(u16::to_be_bytes).concat());

            // Native 10-bit input skips the intermediate conversion. Include
            // a scalar tail after a complete SIMD block.
            let [y, u, v] = yuv;
            let row =
                Row([(y, 17), (u, 9), (v, 9)].map(|(v, n)| expand(v).to_ne_bytes().repeat(n)));
            let view = PlaneView::new(&row, 17, 1, color, Format::I420p10);
            let direct = view.to_wide_rgb(WideFormat::RgbLe).unwrap();
            for pixel in direct.bytes.chunks_exact(6) {
                assert_eq!(u16::from_le_bytes([pixel[2], pixel[3]]), direct_green);
            }
        }
    }

    #[test]
    fn avif_matrix_compatibility_preserves_signaled_profile() {
        let row = Row([512u16, 400, 600].map(|n| n.to_ne_bytes().to_vec()));
        for (primaries, matrix, expected) in
            [(9, 10, [642u16, 480, 301]), (12, 12, [648, 491, 306])]
        {
            let color = Nclx {
                primaries,
                transfer: 16,
                matrix,
                full_range: true,
            };
            let view = PlaneView::new(&row, 1, 1, color, Format::I444p10);
            let image = view.to_avif_wide_rgb(WideFormat::RgbLe).unwrap();
            let rgb = view.to_avif_rgb8().unwrap();
            assert_eq!(rgb.source_color, color);
            assert_eq!(rgb.rgb, expected.map(|v| (v >> 2) as u8));
            assert!(matches!(
                super::super::rgb(&row, 1, 1, color, Format::I444p10),
                Err(PixelError::UnsupportedMatrix)
            ));
            assert_eq!(image.source_color, color);
            assert_eq!(image.bytes, expected.map(u16::to_le_bytes).concat());
            assert!(matches!(
                view.to_wide_rgb(WideFormat::RgbLe),
                Err(PixelError::UnsupportedMatrix)
            ));
        }
    }

    #[test]
    fn wide_full_range_444_matches_native_green_rounding() {
        // The fused green value is 356.5, the unfused value is 356.49997.
        let color = Nclx {
            primaries: 12,
            transfer: 13,
            matrix: 6,
            full_range: true,
        };
        let row = Row([256u16, 359, 445].map(|n| n.to_ne_bytes().repeat(17)));
        let view = PlaneView::new(&row, 17, 1, color, Format::I444p10);
        let decoded = view.to_wide_rgb(WideFormat::RgbLe).unwrap();
        let green = if cfg!(all(target_arch = "aarch64", target_endian = "little")) {
            357
        } else {
            356
        };
        for pixel in decoded.bytes.chunks_exact(6) {
            assert_eq!(u16::from_le_bytes([pixel[2], pixel[3]]), green);
        }
    }

    #[test]
    #[cfg(all(target_arch = "aarch64", target_endian = "little"))]
    fn neon_limited_bt2020_rgb10_matches_scalar_with_unaligned_tail() {
        let color = Nclx {
            primaries: 9,
            transfer: 16,
            matrix: 9,
            full_range: false,
        };
        // Fusing the first green product rounds this value to 240,
        // whereas separate multiplication and addition produce 239.
        let boundary =
            Row([(248u16, 9), (462, 5), (489, 5)].map(|(n, w)| n.to_le_bytes().repeat(w)));
        let view = PlaneView::new(&boundary, 9, 1, color, Format::I420p10);
        let decoded = view.to_wide_rgb(WideFormat::RgbLe).unwrap();
        assert_eq!(decoded.bytes, [176, 0, 240, 0, 108, 0].repeat(9));
        for width in (1usize..=33).chain([960, 1921, 65535]) {
            let pixels = Row(std::array::from_fn(|plane| {
                let w = if plane == 0 { width } else { width.div_ceil(2) };
                (0..w)
                    .flat_map(|x| {
                        let v = (x * (129 + plane * 38) + plane * 281 + x / 401) & 1023;
                        (v as u16).to_ne_bytes()
                    })
                    .collect()
            }));
            let view = PlaneView::new(&pixels, width as u32, 1, color, Format::I420p10);
            let mut expected = vec![0; width * 6];
            render::<6, true>(&view, &mut expected, false, RenderMode::Opaque).unwrap();
            let mut dst = vec![0xac; width * 6 + 2];
            view.write_wide_rgb(WideFormat::RgbLe, &mut dst[1..])
                .unwrap();
            assert_eq!(dst[1..=width * 6], expected, "width {width}");
            assert_eq!((dst[0], dst[width * 6 + 1]), (0xac, 0xac));
        }
    }

    #[test]
    fn full_444_vector_and_scalar_match_for_gbr_and_both_float_roundings() {
        for fmt in [Format::I444p10, Format::I444p12] {
            let mask = (1 << fmt.bit_depth()) - 1;
            for matrix in [0, 1, 2, 6, 9] {
                let color = Nclx {
                    matrix,
                    full_range: true,
                    ..ENCODE_COLOR
                };
                for width in [7, 8, 9, 15, 16, 17, 63, 128, 4097] {
                    let planes = Row(std::array::from_fn(|p| {
                        (0..width)
                            .flat_map(|i| {
                                let v = if i % 13 == 0 {
                                    [256, 359, 445][p]
                                } else {
                                    ((i * (251 + p * 6) + p * 1757) as u16) & mask
                                };
                                v.to_ne_bytes()
                            })
                            .collect()
                    }));
                    let view = PlaneView::new(&planes, width as u32, 1, color, fmt);
                    let compare = |format: WideFormat| {
                        let mut out = vec![0xaa; 2 + width * format.bytes_per_pixel()];
                        let expected = &mut out[1..1 + width * format.bytes_per_pixel()];
                        match format {
                            WideFormat::RgbLe => {
                                render::<6, true>(&view, expected, false, RenderMode::Avif)
                            }
                            WideFormat::RgbBe => {
                                render::<6, false>(&view, expected, false, RenderMode::Avif)
                            }
                            WideFormat::RgbaLe => {
                                render::<8, true>(&view, expected, false, RenderMode::Avif)
                            }
                            WideFormat::RgbaBe => {
                                render::<8, false>(&view, expected, false, RenderMode::Avif)
                            }
                        }
                        .unwrap();
                        let image = view.to_avif_wide_rgb(format).unwrap();
                        assert_eq!(image.bytes, expected, "{fmt:?} {width} {matrix} {format:?}");
                    };
                    for format in [
                        WideFormat::RgbLe,
                        WideFormat::RgbBe,
                        WideFormat::RgbaLe,
                        WideFormat::RgbaBe,
                    ] {
                        compare(format);
                    }
                }
            }
        }
    }

    #[test]
    fn wide_matches_scalar_at_block_boundaries() {
        for fmt in [
            Format::I400p10,
            Format::I400p12,
            Format::I420p10,
            Format::I420p12,
            Format::I422p10,
            Format::I422p12,
            Format::I444p10,
            Format::I444p12,
        ] {
            let max = (1u16 << fmt.bit_depth()) - 1;
            for width in [1usize, 15, 16, 17, 31, 32, 33, 65, 257] {
                let pixels = Row(std::array::from_fn(|plane| {
                    let w = if plane == 0 {
                        width
                    } else if fmt.plane_count() == 1 {
                        0
                    } else {
                        width.div_ceil(fmt.chroma_divisor())
                    };
                    (0..w)
                        .flat_map(|x| (((x * 97 + plane * 1137) as u16) & max).to_ne_bytes())
                        .collect()
                }));
                for full_range in [true, false] {
                    let color = Nclx {
                        full_range,
                        ..ENCODE_COLOR
                    };
                    let view = PlaneView::new(&pixels, width as u32, 1, color, fmt);
                    for format in [
                        WideFormat::RgbLe,
                        WideFormat::RgbBe,
                        WideFormat::RgbaLe,
                        WideFormat::RgbaBe,
                    ] {
                        let image = view.to_wide_rgb(format).unwrap();
                        let size = width * format.bytes_per_pixel();
                        let mut expected = vec![0; size];
                        match format {
                            WideFormat::RgbLe => {
                                render::<6, true>(&view, &mut expected, false, RenderMode::Opaque)
                            }
                            WideFormat::RgbBe => {
                                render::<6, false>(&view, &mut expected, false, RenderMode::Opaque)
                            }
                            WideFormat::RgbaLe => {
                                render::<8, true>(&view, &mut expected, false, RenderMode::Opaque)
                            }
                            WideFormat::RgbaBe => {
                                render::<8, false>(&view, &mut expected, false, RenderMode::Opaque)
                            }
                        }
                        .unwrap();
                        assert_eq!(image.bytes, expected, "{fmt:?} {width} {format:?}");
                        let mut dst = vec![0xac; size + 2];
                        assert!(
                            matches!(view.write_wide_rgb(format,&mut dst[..size-1]),Err(PixelError::OutputTooSmall{required}) if required==size)
                        );
                        assert!(dst.iter().all(|&v| v == 0xac));
                        assert_eq!(
                            view.write_wide_rgb(format, &mut dst[1..]).unwrap(),
                            fmt.bit_depth()
                        );
                        assert_eq!(dst[1..=size], expected);
                        assert_eq!((dst[0], dst[size + 1]), (0xac, 0xac));
                    }
                }
            }
        }
    }

    #[test]
    fn identity_orders_channels_and_fills_alpha_at_source_depth() {
        let planes = Row([0x123u16, 0x456, 0x789].map(|x| x.to_ne_bytes().to_vec()));
        let view = PlaneView::new(
            &planes,
            1,
            1,
            Nclx {
                matrix: 0,
                ..ENCODE_COLOR
            },
            Format::I444p12,
        );
        assert_eq!(
            view.to_wide_rgb(WideFormat::RgbaBe).unwrap().bytes,
            [7, 0x89, 1, 0x23, 4, 0x56, 0x0f, 0xff]
        );
        assert_eq!(
            view.to_wide_rgb(WideFormat::RgbLe).unwrap().bytes,
            [0x89, 7, 0x23, 1, 0x56, 4]
        );
        assert!(WideFormat::RgbaLe.required_bytes(u32::MAX, 2).is_none());
        assert!(WideFormat::RgbBe.required_bytes(1, 0).is_none());
    }

    #[test]
    fn explicit_rgba_depth_matches_the_requested_range_and_byte_order() {
        let color = Row([vec![0, 128, 255], vec![128; 3], vec![128; 3]]);
        let mask = Row([
            [1u16, 513, 1023]
                .into_iter()
                .flat_map(u16::to_ne_bytes)
                .collect(),
            vec![],
            vec![],
        ]);
        let v = PlaneView::new(&color, 3, 1, ENCODE_COLOR, Format::I444);
        let m = PlaneView::new(&mask, 3, 1, ENCODE_COLOR, Format::I400p10);
        for fmt in [WideFormat::RgbaLe, WideFormat::RgbaBe] {
            for p in [AlphaPrecision::Preserve, AlphaPrecision::Libheif] {
                let src = v.to_wide_rgba_with_precision(fmt, &m, p).unwrap();
                assert_eq!(
                    v.to_wide_rgba_at_depth(fmt, &m, p, 10).unwrap().bytes,
                    src.bytes
                );
                let image = v.to_wide_rgba_at_depth(fmt, &m, p, 12).unwrap();
                let read = |word: &[u8]| {
                    if fmt == WideFormat::RgbaLe {
                        u16::from_le_bytes([word[0], word[1]])
                    } else {
                        u16::from_be_bytes([word[0], word[1]])
                    }
                };
                for (x, y) in src.bytes.chunks_exact(2).zip(image.bytes.chunks_exact(2)) {
                    assert_eq!(u32::from(read(y)), (u32::from(read(x)) * 4095 + 511) / 1023);
                }
                assert_eq!(
                    read(&image.bytes[6..8]),
                    if p == AlphaPrecision::Preserve { 4 } else { 0 }
                );
                assert_eq!(image.bit_depth, 12);
                assert!(v.to_wide_rgba_at_depth(fmt, &m, p, 11).is_err());
            }
        }
    }

    #[test]
    fn eight_bit_gray_uses_distinct_reference_routes() {
        let planes = Row([vec![66], vec![], vec![]]);
        let view = PlaneView::new(&planes, 1, 1, ENCODE_COLOR, Format::I400);
        let rgb = view.to_wide_rgb(WideFormat::RgbBe).unwrap();
        assert_eq!(rgb.bit_depth, 10);
        assert_eq!(rgb.bytes, [1, 12, 1, 7, 1, 13]);
        assert_eq!(
            view.to_wide_rgb(WideFormat::RgbaBe).unwrap().bytes,
            [1, 9, 1, 9, 1, 9, 3, 255]
        );
    }
}
