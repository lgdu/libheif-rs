// SPDX-License-Identifier: LGPL-3.0-or-later
// Match the nearest-neighbour RGB24 arithmetic of libheif v1.23.7,
// color-conversion/yuv2rgb.cc and nclx.cc (Copyright (c) 2020, 2023
// Dirk Farin, LGPL-3.0-or-later). Share offsets across each chroma pair.
use crate::{Format, PixelError, Planes};
use heif_core::Nclx;

#[cfg(target_arch = "x86_64")]
mod avx2;
#[cfg(all(target_arch = "aarch64", target_endian = "little"))]
mod neon;
pub(crate) mod rgba;
pub(crate) mod wide;

pub(super) fn vectorized() -> bool {
    #[cfg(target_arch = "x86_64")]
    return is_x86_feature_detected!("avx2");
    #[cfg(not(target_arch = "x86_64"))]
    false
}

pub(super) fn coefficients(matrix: u16) -> Result<[f32; 4], PixelError> {
    let (kr, kb): (f32, f32) = match matrix {
        1 => (0.2126, 0.0722),
        2 => return Ok([1.402, -0.344136, -0.714136, 1.772]),
        4 => (0.30, 0.11),
        5 | 6 => (0.299, 0.114),
        7 => (0.212, 0.087),
        9 => (0.2627, 0.0593),
        _ => return Err(PixelError::UnsupportedMatrix),
    };
    Ok(from_luma(kr, kb))
}

// Compatibility with get_Kr_Kb() in libheif 1.23.7 nclx.cc. Keep these
// cases opt-in for AVIF adapters. Other formats still reject these matrices.
pub(crate) fn avif_coefficients(profile: Nclx) -> Result<[f32; 4], PixelError> {
    match (profile.matrix, profile.primaries) {
        // BT.2020 constant luminance uses matrix 9's NCL coefficients.
        (10, 9) => coefficients(9),
        // Matrix 12 derives Kr and Kb from the signaled chromaticities.
        // Precompute the H.273 Display P3/D65 case at f32 precision.
        (12, 12) => Ok(from_luma(0.228_974_63, 0.079_286_896)),
        _ => coefficients(profile.matrix),
    }
}

pub(super) fn from_luma(kr: f32, kb: f32) -> [f32; 4] {
    [
        2.0 * (1.0 - kr),
        2.0 * kb * (1.0 - kb) / (kb + kr - 1.0),
        2.0 * kr * (1.0 - kr) / (kb + kr - 1.0),
        2.0 * (1.0 - kb),
    ]
}

#[inline]
fn sample<const SHIFT: i32>(row: &[u8], x: usize) -> i32 {
    if SHIFT != 0 {
        u16::from_ne_bytes([row[2 * x], row[2 * x + 1]]) as i32
    } else {
        row[x] as i32
    }
}

// For a full-range 4:2:0 RGB24 request libheif first reduces all three
// planes to 8 bits (hdr_sdr.cc), then applies its direct fixed-point kernel.
// Read the high eight bits while loading the row to avoid temporary planes.
fn full_row<const SHIFT: i32>(
    dst: &mut [u8],
    y: &[u8],
    u: &[u8],
    v: &[u8],
    [r, gu, gv, b]: [i32; 4],
) {
    for (x, out) in dst.chunks_mut(6).enumerate() {
        let cb = (sample::<SHIFT>(u, x) >> SHIFT) - 128;
        let cr = (sample::<SHIFT>(v, x) >> SHIFT) - 128;
        let dr = (r * cr + 128) >> 8;
        let dg = (gu * cb + gv * cr + 128) >> 8;
        let db = (b * cb + 128) >> 8;
        for (i, pixel) in out.chunks_exact_mut(3).enumerate() {
            let l = sample::<SHIFT>(y, 2 * x + i) >> SHIFT;
            pixel[0] = (l + dr).clamp(0, 255) as u8;
            pixel[1] = (l + dg).clamp(0, 255) as u8;
            pixel[2] = (l + db).clamp(0, 255) as u8;
        }
    }
}

#[inline]
fn quantize<const SHIFT: i32>(c: f32) -> u8 {
    if SHIFT != 0 {
        (((c + 0.5) as u16) >> SHIFT).min(255) as u8
    } else {
        (c + 0.5) as u8
    }
}

// Limited-range 10/12-bit converts to RGB at source precision before
// truncation. 4:2:2 and 4:4:4 do so even at full range.
fn float_row<const SHIFT: i32, const SUB: bool>(
    dst: &mut [u8],
    y: &[u8],
    u: &[u8],
    v: &[u8],
    [r, gu, gv, b]: [f32; 4],
    full: bool,
) {
    let scale = (1 << SHIFT) as f32;
    for (x, pixel) in dst.chunks_exact_mut(3).enumerate() {
        let cx = if SUB { x / 2 } else { x };
        let mut l = sample::<SHIFT>(y, x) as f32;
        let mut cb = sample::<SHIFT>(u, cx) as f32 - 128.0 * scale;
        let mut cr = sample::<SHIFT>(v, cx) as f32 - 128.0 * scale;
        if !full {
            l = (l - 16.0 * scale) * 1.1689;
            cb *= 1.1429;
            cr *= 1.1429;
        }
        pixel[0] = quantize::<SHIFT>(l + r * cr);
        pixel[1] = quantize::<SHIFT>(l + gu * cb + gv * cr);
        pixel[2] = quantize::<SHIFT>(l + b * cb);
    }
}

// Identity matrix uses G, B, R plane order with a different limited-range
// scale for green. As with YCbCr, truncate only after source-depth rounding.
fn gbr_row<const SHIFT: i32>(dst: &mut [u8], g: &[u8], b: &[u8], r: &[u8], full: bool) {
    for (x, pixel) in dst.chunks_exact_mut(3).enumerate() {
        let channel = |plane, scale| {
            let c = sample::<SHIFT>(plane, x);
            if full {
                (c >> SHIFT) as u8
            } else {
                quantize::<SHIFT>((c - (16 << SHIFT)) as f32 * scale)
            }
        };
        pixel[0] = channel(r, 1.1429);
        pixel[1] = channel(g, 1.1689);
        pixel[2] = channel(b, 1.1429);
    }
}

// libheif's monochrome.cc copies the same luma to all three channels,
// including for limited range. hdr_sdr.cc discards low bits first.
fn mono_row<const SHIFT: i32>(dst: &mut [u8], y: &[u8]) {
    for (x, pixel) in dst.chunks_exact_mut(3).enumerate() {
        pixel.fill((sample::<SHIFT>(y, x) >> SHIFT) as u8);
    }
}

// Scalar conversion needs an initialized slice. On AVX2 this is at most
// the final 31 pixels of each YCbCr row, regardless of image size.
fn scalar_buffer(output: &mut Vec<u8>, pixels: usize) -> &mut [u8] {
    let start = output.len();
    output.resize(start + 3 * pixels, 0);
    &mut output[start..]
}

#[cfg(target_arch = "x86_64")]
impl crate::PlaneView<'_> {
    /// For medium-sized independent pictures, use the first half of the
    /// output as I420 storage until the decoder can release its planes.
    /// Each half is large enough to populate in bulk (128 KiB). Keep the
    /// direct path for larger pictures to avoid an extra large copy.
    #[cfg(all(feature = "prefault", target_os = "linux"))]
    #[doc(hidden)]
    pub fn defer_rgb8(&self) -> Result<Option<impl FnOnce() -> crate::Output + use<>>, PixelError> {
        let width = self.width();
        let height = self.height();
        let color = self.source_color();
        let format = self.format();
        let (w, h) = (width as usize, height as usize);
        let stride = 3 * w;
        let len = h * stride;
        if !(256 * 1024..1024 * 1024).contains(&len)
            || w % 2 != 0
            || h % 2 != 0
            || h < 4
            || format != Format::I420
            || !color.full_range
            || !vectorized()
        {
            return Ok(None);
        }
        let fixed = coefficients(color.matrix)?.map(|c| (c * 256.0).round() as i32);
        let mut bytes = Vec::new();
        bytes
            .try_reserve_exact(len + stride)
            .map_err(|_| PixelError::Limit)?;
        super::populate_pages(&mut bytes.spare_capacity_mut()[..len / 2]);
        // Two luma rows with their shared chroma occupy one RGB stride.
        for j in 0..h / 2 {
            for (p, r) in [(0, 2 * j), (0, 2 * j + 1), (1, j), (2, j)] {
                bytes.extend_from_slice(self.row(p, r).ok_or(PixelError::Layout)?);
            }
        }
        Ok(Some(move || {
            super::populate_pages(&mut bytes.spare_capacity_mut()[..len / 2]);
            bytes.resize(len + stride, 0);
            // Packed pair i starts at i * stride and expands at twice
            // that offset. Going backwards preserves all unread pairs.
            // Only the first pair overlaps itself. Park it past the end.
            bytes.copy_within(..stride, len);
            for i in (0..h / 2).rev() {
                let (src, dst) = if i == 0 {
                    let (dst, src) = bytes.split_at_mut(len);
                    (src, dst)
                } else {
                    let (src, dst) = bytes.split_at_mut(i * stride * 2);
                    (&mut src[i * stride..], dst)
                };
                let (y, uv) = src[..stride].split_at(2 * w);
                let (u, v) = uv.split_at(w / 2);
                // SAFETY: AVX2 checked before staging, each slice above
                // contains a complete row, including the scalar tail.
                unsafe {
                    avx2::tile_row(&mut dst[..stride], &y[..w], u, v, fixed);
                    avx2::tile_row(&mut dst[stride..2 * stride], &y[w..], u, v, fixed);
                }
            }
            bytes.truncate(len);
            crate::Output {
                width,
                height,
                bytes,
                color,
                format,
            }
        }))
    }

    /// Write the visible part of one full-range I420 tile into an RGB8 band.
    /// A false result leaves the band untouched for the generic renderer.
    #[doc(hidden)]
    pub fn try_write_rgb8_tile(&self, dst: &mut [u8], stride: usize) -> Result<bool, PixelError> {
        let profile = self.source_color();
        if self.format() != Format::I420 || !profile.full_range || !vectorized() {
            return Ok(false);
        }
        let line = self.width() as usize * 3;
        let height = self.height() as usize;
        let required = (height - 1)
            .checked_mul(stride)
            .and_then(|n| n.checked_add(line))
            .ok_or(PixelError::Limit)?;
        if stride < line || dst.len() < required {
            return Err(PixelError::Layout);
        }
        let fixed = coefficients(profile.matrix)?.map(|c| (c * 256.0).round() as i32);
        let plane = |i, r| self.row(i, r).ok_or(PixelError::Layout);
        for row in (0..height - 1).step_by(2) {
            // SAFETY: AVX2 and layout checked above. Each row fits in
            // the output band. Both luma rows share the same chroma.
            unsafe {
                avx2::tile_pair(
                    stride,
                    &mut dst[row * stride..required],
                    plane(0, row)?,
                    plane(0, row + 1)?,
                    plane(1, row / 2)?,
                    plane(2, row / 2)?,
                    fixed,
                );
            }
        }
        if height % 2 != 0 {
            let row = height - 1;
            // SAFETY: AVX2 is present, the final unpaired row has
            // exactly the visible width and no trailing stride padding.
            unsafe {
                avx2::tile_row(
                    &mut dst[row * stride..required],
                    plane(0, row)?,
                    plane(1, row / 2)?,
                    plane(2, row / 2)?,
                    fixed,
                )
            };
        }
        Ok(true)
    }
}

#[cfg(all(target_arch = "aarch64", target_endian = "little"))]
impl crate::PlaneView<'_> {
    /// Expand full-range I420 into a strided RGB24 band, sharing chroma between rows.
    #[doc(hidden)]
    pub fn try_write_rgb8_tile(&self, dst: &mut [u8], stride: usize) -> Result<bool, PixelError> {
        let profile = self.source_color();
        if self.format() != Format::I420
            || !profile.full_range
            || !std::arch::is_aarch64_feature_detected!("neon")
        {
            return Ok(false);
        }
        let line = 3 * self.width() as usize;
        let height = self.height() as usize;
        let required = (height - 1)
            .checked_mul(stride)
            .and_then(|n| n.checked_add(line))
            .ok_or(PixelError::Limit)?;
        if stride < line || dst.len() < required {
            return Err(PixelError::Layout);
        }
        let fixed = coefficients(profile.matrix)?.map(|c| (c * 256.).round() as i32);
        let plane = |i, r| self.row(i, r).ok_or(PixelError::Layout);
        for row in (0..height - 1).step_by(2) {
            // SAFETY: NEON checked above. The two rows have at least
            // line bytes each and disjoint destinations, including tails.
            unsafe {
                neon::tile_pair(
                    stride,
                    &mut dst[row * stride..],
                    plane(0, row)?,
                    plane(0, row + 1)?,
                    plane(1, row / 2)?,
                    plane(2, row / 2)?,
                    fixed,
                );
            }
        }
        if height % 2 != 0 {
            let row = height - 1;
            full_row::<0>(
                &mut dst[row * stride..required],
                plane(0, row)?,
                plane(1, row / 2)?,
                plane(2, row / 2)?,
                fixed,
            );
        }
        Ok(true)
    }
}

pub(super) fn rgb(
    planes: &impl Planes,
    w: usize,
    h: usize,
    profile: Nclx,
    format: Format,
) -> Result<Vec<u8>, PixelError> {
    let mut output = Vec::new();
    rgb_with_profile(planes, w, h, profile, format, false, &mut output)?;
    Ok(output)
}

impl crate::PlaneView<'_> {
    /// Convert visible YUV samples to packed RGB8 with libheif's AVIF
    /// matrix policy. Retain the vector's allocation across calls. A
    /// successful write replaces its contents, including when the frame
    /// dimensions change. On error the vector is empty.
    ///
    /// This operates on the planes in this view only. It does not apply
    /// a separate alpha track, an ICC transform or an HDR gain map.
    pub fn write_avif_rgb8(&self, output: &mut Vec<u8>) -> Result<(), PixelError> {
        output.clear();
        let result = rgb_with_profile(
            self.planes,
            self.width() as usize,
            self.height() as usize,
            self.source_color(),
            self.format(),
            true,
            output,
        );
        if result.is_err() {
            output.clear();
        }
        result
    }

    /// Like to_avif_wide_rgb, use libheif 1.23.7's AVIF matrix policy. Full
    /// range 4:2:0 uses the RGB24 kernel, with no intermediate wide RGB image.
    #[doc(hidden)]
    pub fn to_avif_rgb8(&self) -> Result<crate::Image, PixelError> {
        let mut rgb = Vec::new();
        self.write_avif_rgb8(&mut rgb)?;
        Ok(crate::Image {
            width: self.width(),
            height: self.height(),
            source_color: self.source_color(),
            rgb,
        })
    }
}

// The row provider varies between a native picture, a grid strip and
// assembled storage. Dispatch once per source row so they share the
// same large set of RGB kernels in statically linked applications.
fn rgb_with_profile(
    planes: &dyn Planes,
    w: usize,
    h: usize,
    profile: Nclx,
    format: Format,
    avif: bool,
    output: &mut Vec<u8>,
) -> Result<(), PixelError> {
    let coeffs = if format.plane_count() == 1 || (format.chroma_id() == 3 && profile.matrix == 0) {
        [0.; 4]
    } else if avif {
        avif_coefficients(profile)?
    } else {
        coefficients(profile.matrix)?
    };
    match format.bit_depth() {
        8 => rgb_at_depth::<0>(planes, w, h, profile, format, coeffs, output),
        10 => rgb_at_depth::<2>(planes, w, h, profile, format, coeffs, output),
        12 => rgb_at_depth::<4>(planes, w, h, profile, format, coeffs, output),
        _ => Err(PixelError::Layout),
    }
}

// Two luma rows share one chroma row. Finish the small right edges in
// initialized storage before making either complete output row visible.
#[cfg(any(
    target_arch = "x86_64",
    all(target_arch = "aarch64", target_endian = "little")
))]
unsafe fn limited_pair<const SHIFT: i32>(
    output: &mut Vec<u8>,
    rows: [&[u8]; 2],
    u: &[u8],
    v: &[u8],
    coeffs: [f32; 4],
) {
    #[cfg(target_arch = "x86_64")]
    use avx2::limited_blocks;
    #[cfg(target_arch = "aarch64")]
    use neon::limited_blocks;
    let bytes = if SHIFT == 0 { 1 } else { 2 };
    let width = rows[0].len() / bytes;
    let n = width / 16 * 16;
    let start = output.len();
    let dst = &mut output.spare_capacity_mut()[..6 * width];
    // SAFETY: the caller checked the CPU feature. The kernel verifies
    // all slice lengths and initializes the first 3*n bytes of each row.
    unsafe { limited_blocks::<SHIFT>(dst, rows, u, v, coeffs) };
    if width > n {
        let mut tail = [0; 15 * 3];
        let tail = &mut tail[..3 * (width - n)];
        for (row, dest) in rows.iter().zip(dst.chunks_exact_mut(3 * width)) {
            float_row::<SHIFT, true>(
                tail,
                &row[n * bytes..],
                &u[n / 2 * bytes..],
                &v[n / 2 * bytes..],
                coeffs,
                false,
            );
            for (d, &c) in dest[3 * n..].iter_mut().zip(tail.iter()) {
                d.write(c);
            }
        }
    }
    // SAFETY: the spare slice above covers exactly two complete rows.
    // The vector kernel and scalar tails initialized all their bytes.
    unsafe { output.set_len(start + 6 * width) };
}

// SHIFT is the number of low bits discarded when reducing a sample to 8 bits.
// Specialize once per frame so scalar and SIMD code use the same constants.
fn rgb_at_depth<const SHIFT: i32>(
    planes: &dyn Planes,
    w: usize,
    h: usize,
    profile: Nclx,
    format: Format,
    coeffs: [f32; 4],
    output: &mut Vec<u8>,
) -> Result<(), PixelError> {
    let mono = format.plane_count() == 1;
    let gbr = format.chroma_id() == 3 && profile.matrix == 0;
    let fixed = coeffs.map(|c| (c * 256.0).round() as i32);
    debug_assert!(output.is_empty());
    #[cfg(all(
        feature = "prefault",
        target_os = "linux",
        any(
            target_arch = "x86_64",
            all(target_arch = "aarch64", target_endian = "little")
        )
    ))]
    let growing = output.capacity() < w * h * 3;
    output
        .try_reserve_exact(w * h * 3)
        .map_err(|_| PixelError::Limit)?;
    let div = format.chroma_divisor();
    let div_y = format.chroma_divisor_y();
    let bytes = format.bytes_per_sample();
    let full = profile.full_range;
    #[cfg(target_arch = "x86_64")]
    let simd = vectorized();
    #[cfg(all(target_arch = "aarch64", target_endian = "little"))]
    let simd = !mono
        && (SHIFT == 0 || div_y != 2 || !full)
        && std::arch::is_aarch64_feature_detected!("neon");
    #[cfg(not(any(
        target_arch = "x86_64",
        all(target_arch = "aarch64", target_endian = "little")
    )))]
    let simd = false;
    let paired = simd && !full && div_y == 2 && w >= 16;
    for row in (0..h).step_by(if paired { 2 } else { 1 }) {
        let y = planes.row(0, row);
        if y.len() != w * bytes {
            return Err(PixelError::Layout);
        }
        let (u, v): (&[u8], &[u8]) = if mono {
            (&[], &[])
        } else {
            (planes.row(1, row / div_y), planes.row(2, row / div_y))
        };
        if !mono && (u.len() != w.div_ceil(div) * bytes || v.len() != u.len()) {
            return Err(PixelError::Layout);
        }
        if gbr {
            gbr_row::<SHIFT>(scalar_buffer(output, w), y, u, v, full);
            continue;
        }
        #[cfg(any(
            target_arch = "x86_64",
            all(target_arch = "aarch64", target_endian = "little")
        ))]
        if simd {
            // Wait for a valid first row before touching the RGB allocation.
            #[cfg(all(feature = "prefault", target_os = "linux"))]
            if growing && row == 0 && w >= 32 {
                let target = &mut output.spare_capacity_mut()[..w * h * 3];
                #[cfg(target_arch = "x86_64")]
                super::populate_pages(target);
                #[cfg(target_arch = "aarch64")]
                super::prepare_pages(target);
            }
            if paired && row + 1 < h {
                let next = planes.row(0, row + 1);
                if next.len() != y.len() {
                    return Err(PixelError::Layout);
                }
                // SAFETY: AVX2 or NEON detected above. Both luma rows
                // and both shared chroma lengths have been validated.
                unsafe { limited_pair::<SHIFT>(output, [y, next], u, v, coeffs) };
                continue;
            }
        }
        #[cfg(target_arch = "x86_64")]
        if simd {
            // SAFETY: runtime detection above, all kernels check row bounds.
            unsafe {
                if mono {
                    avx2::mono::<SHIFT>(output, y);
                } else if div_y == 2 && full {
                    avx2::row::<SHIFT>(output, y, u, v, fixed);
                } else if div == 2 {
                    avx2::float::<SHIFT, true>(output, y, u, v, coeffs, full);
                } else {
                    avx2::float::<SHIFT, false>(output, y, u, v, coeffs, full);
                }
            }
            continue;
        }
        #[cfg(all(target_arch = "aarch64", target_endian = "little"))]
        if simd {
            // SAFETY: NEON detected above. Each kernel checks the lengths
            // before accessing complete blocks and handles tails in scalar.
            unsafe {
                if div_y == 2 && full {
                    neon::row(output, y, u, v, fixed);
                } else if div == 2 {
                    neon::float::<SHIFT, true>(output, y, u, v, coeffs, full);
                } else {
                    neon::float::<SHIFT, false>(output, y, u, v, coeffs, full);
                }
            }
            continue;
        }
        let dst = scalar_buffer(output, w);
        if mono {
            mono_row::<SHIFT>(dst, y);
        } else if div_y == 2 && full {
            full_row::<SHIFT>(dst, y, u, v, fixed);
        } else if div == 2 {
            float_row::<SHIFT, true>(dst, y, u, v, coeffs, full);
        } else {
            float_row::<SHIFT, false>(dst, y, u, v, coeffs, full);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(any(
        target_arch = "x86_64",
        all(target_arch = "aarch64", target_endian = "little")
    ))]
    struct Tile([Vec<u8>; 3], usize);
    #[cfg(any(
        target_arch = "x86_64",
        all(target_arch = "aarch64", target_endian = "little")
    ))]
    impl Planes for Tile {
        fn row(&self, plane: usize, row: usize) -> &[u8] {
            let w = if plane == 0 {
                self.1
            } else {
                self.1.div_ceil(2)
            };
            &self.0[plane][row * w..(row + 1) * w]
        }
    }

    #[cfg(all(target_arch = "x86_64", target_os = "linux", feature = "prefault"))]
    #[test]
    fn deferred_rgb8_reuses_the_buffer_after_planes_drop() {
        let color = Nclx {
            primaries: 1,
            transfer: 13,
            matrix: 1,
            full_range: true,
        };
        for (w, h, eligible) in [
            (64, 64, false),
            (511, 512, false),
            (512, 511, false),
            (512, 512, true),
            (514, 510, true),
            (256, 342, true),
            (640, 600, false),
        ] {
            let tile = Tile(
                std::array::from_fn(|c| {
                    (0..w * h)
                        .map(|i| (i * 47 + i / w * 13 + c * 31) as u8)
                        .collect()
                }),
                w,
            );
            let view = crate::PlaneView::new(&tile, w as u32, h as u32, color, Format::I420);
            let finish = view.defer_rgb8().unwrap();
            assert_eq!(finish.is_some(), eligible && vectorized());
            if let Some(finish) = finish {
                let expected = rgb(&tile, w, h, color, Format::I420).unwrap();
                drop(tile);
                let output = finish();
                assert_eq!(output.bytes, expected);
                assert_eq!(output.color, color);
                assert_eq!((output.width as usize, output.height as usize), (w, h));
            }
        }
    }

    #[cfg(any(
        target_arch = "x86_64",
        all(target_arch = "aarch64", target_endian = "little")
    ))]
    #[test]
    fn rgb8_tile_matches_packed_output_and_preserves_other_columns() {
        let color = Nclx {
            primaries: 1,
            transfer: 13,
            matrix: 6,
            full_range: true,
        };
        for w in [1usize, 31, 32, 33, 63, 64, 65, 592, 896] {
            let h = 5;
            let planes = Tile(
                std::array::from_fn(|c| (0..w * h).map(|i| (i * 43 + 73 * c) as u8).collect()),
                w,
            );
            let view =
                |signal| crate::PlaneView::new(&planes, w as u32, h as u32, signal, Format::I420);
            let stride = w * 3 + 13;
            let mut canvas = vec![0xa5; h * stride];
            let offset = 7;
            let end = canvas.len() - 6;
            let dst = &mut canvas[offset..end];
            assert!(
                !view(Nclx {
                    full_range: false,
                    ..color
                })
                .try_write_rgb8_tile(dst, stride)
                .unwrap()
            );
            #[cfg(target_arch = "x86_64")]
            let supported = vectorized();
            #[cfg(target_arch = "aarch64")]
            let supported = std::arch::is_aarch64_feature_detected!("neon");
            if !supported {
                assert!(!view(color).try_write_rgb8_tile(dst, stride).unwrap());
                assert!(dst.iter().all(|&b| b == 0xa5));
                continue;
            }
            assert!(view(color).try_write_rgb8_tile(dst, w * 3 - 1).is_err());
            assert!(view(color).try_write_rgb8_tile(dst, usize::MAX).is_err());
            assert!(
                view(color)
                    .try_write_rgb8_tile(&mut dst[1..], stride)
                    .is_err()
            );
            assert!(dst.iter().all(|&b| b == 0xa5));
            assert!(view(color).try_write_rgb8_tile(dst, stride).unwrap());
            let expected = rgb(&planes, w, h, color, Format::I420).unwrap();
            for (actual, row) in canvas
                .chunks_exact(stride)
                .zip(expected.chunks_exact(w * 3))
            {
                assert_eq!(&actual[..offset], &[0xa5; 7]);
                assert_eq!(&actual[offset..stride - 6], row);
                assert_eq!(&actual[stride - 6..], &[0xa5; 6]);
            }
        }
    }

    #[test]
    fn limited_420_rgb8_matches_scalar_across_row_pairs_and_tails() {
        struct Rows([Vec<u8>; 3], usize, usize);
        impl Planes for Rows {
            fn row(&self, plane: usize, row: usize) -> &[u8] {
                let w = if plane == 0 {
                    self.1
                } else {
                    self.1.div_ceil(2)
                };
                let size = w * self.2;
                &self.0[plane][1 + row * size..1 + (row + 1) * size]
            }
        }
        fn compare<const SHIFT: i32>(format: Format) {
            let bytes = format.bytes_per_sample();
            let make = |plane: usize, count: usize| {
                let mut out = vec![0x89];
                for i in 0..count {
                    let n = match plane {
                        0 => (i * 71 + i / 135 + i / 249) % 256,
                        1 => i % 256,
                        _ => i / 256 % 256,
                    };
                    if SHIFT == 0 {
                        out.push(n as u8);
                    } else {
                        let low = (i * 5 + i / 7) % (1 << SHIFT);
                        let word = ((n << SHIFT) | low) as u16;
                        out.extend_from_slice(&word.to_ne_bytes());
                    }
                }
                out
            };
            let h = 3;
            let mut output = Vec::new();
            for w in (1usize..=65).chain([131072]) {
                let count = w.div_ceil(2) * 2;
                let rows = Rows([make(0, h * w), make(1, count), make(2, count)], w, bytes);
                for matrix in [1, 2, 4, 5, 6, 7, 9, 12] {
                    let profile = Nclx {
                        matrix,
                        full_range: false,
                        primaries: 12,
                        transfer: 13,
                    };
                    let coeff = avif_coefficients(profile).unwrap();
                    let view = crate::PlaneView::new(&rows, w as u32, h as u32, profile, format);
                    view.write_avif_rgb8(&mut output).unwrap();
                    assert_eq!(output.len(), 3 * w * h);
                    let mut expected = vec![0; 3 * w];
                    for (y, actual) in output.chunks_exact(w * 3).enumerate() {
                        float_row::<SHIFT, true>(
                            &mut expected,
                            rows.row(0, y),
                            rows.row(1, y / 2),
                            rows.row(2, y / 2),
                            coeff,
                            false,
                        );
                        if let Some(i) = expected.iter().zip(actual).position(|(a, b)| a != b) {
                            panic!(
                                "{format:?} matrix {matrix} width {w} row {y} byte {i}: {} vs {}",
                                expected[i], actual[i]
                            );
                        }
                    }
                }
            }
        }
        compare::<0>(Format::I420);
        compare::<2>(Format::I420p10);
        compare::<4>(Format::I420p12);
    }

    #[test]
    fn avif_rgb8_reuses_capacity_and_clears_partial_frames() {
        struct Rows(usize, Format, Option<usize>);
        impl Planes for Rows {
            fn row(&self, plane: usize, row: usize) -> &[u8] {
                if self.2 == Some(row) && plane == 0 {
                    return &[];
                }
                let div = if plane == 0 {
                    1
                } else {
                    self.1.chroma_divisor()
                };
                let n = self.0.div_ceil(div) * self.1.bytes_per_sample();
                let bytes: &[u8] = if plane == 0 && row % 2 == 0 {
                    &[1; 160]
                } else {
                    &[2; 160]
                };
                &bytes[..n]
            }
        }
        let mut buf = vec![0xa5; 65 * 3 * 3];
        let addr = buf.as_ptr();
        for (format, width) in [
            (Format::I420, 65),
            (Format::I444p12, 3),
            (Format::I422p10, 33),
            (Format::I400, 1),
        ] {
            for (broken, full_range) in [(None, true), (Some(1), false), (Some(2), false)] {
                let rows = Rows(width, format, broken);
                let profile = Nclx {
                    full_range,
                    ..crate::ENCODE_COLOR
                };
                let view = crate::PlaneView::new(&rows, width as u32, 3, profile, format);
                let written = view.write_avif_rgb8(&mut buf);
                if broken.is_some() {
                    assert!(matches!(written, Err(PixelError::Layout)));
                    assert!(buf.is_empty());
                } else {
                    written.unwrap();
                    assert_eq!(
                        buf,
                        rgb(&rows, width, 3, crate::ENCODE_COLOR, format).unwrap()
                    );
                }
                assert_eq!(buf.as_ptr(), addr);
            }
        }
        let rows = Rows(47, Format::I444, None);
        let mut profile = crate::ENCODE_COLOR;
        profile.matrix = 12;
        profile.primaries = 12;
        let view = crate::PlaneView::new(&rows, 47, 3, profile, Format::I444);
        let mut fresh = Vec::new();
        view.write_avif_rgb8(&mut fresh).unwrap();
        assert_eq!(fresh.len(), 47 * 3 * 3);
        assert_eq!(fresh, view.to_avif_rgb8().unwrap().rgb);
        profile.primaries = 1;
        let unsupported = crate::PlaneView::new(&rows, 47, 3, profile, Format::I444);
        assert!(matches!(
            unsupported.write_avif_rgb8(&mut fresh),
            Err(PixelError::UnsupportedMatrix)
        ));
        assert!(fresh.is_empty());
    }

    #[test]
    fn large_rgb_buffer_includes_every_row_and_tail() {
        // A little over 1 MiB, with both partial pages and a scalar tail.
        const W: usize = 1025;
        const H: usize = 343;
        struct Neutral;
        impl Planes for Neutral {
            fn row(&self, plane: usize, row: usize) -> &[u8] {
                match (plane, row % 2) {
                    (0, 0) => &[17; W],
                    (0, _) => &[220; W],
                    _ => &[128; W],
                }
            }
        }
        let nclx = Nclx {
            primaries: 1,
            transfer: 13,
            matrix: 6,
            full_range: true,
        };
        let out = rgb(&Neutral, W, H, nclx, Format::I444).unwrap();
        assert_eq!(out.len(), W * H * 3);
        for (row, pixels) in out.chunks_exact(W * 3).enumerate() {
            assert!(
                pixels
                    .iter()
                    .all(|&c| c == if row % 2 == 0 { 17 } else { 220 })
            );
        }
    }

    #[test]
    fn limited_black_and_white() {
        let mut rgb = [0; 6];
        float_row::<0, true>(
            &mut rgb,
            &[16, 235],
            &[128],
            &[128],
            coefficients(1).unwrap(),
            false,
        );
        assert_eq!(rgb, [0, 0, 0, 255, 255, 255]);
        assert!(coefficients(14).is_err());
    }

    #[test]
    fn identity_matrix_uses_gbr_plane_order() {
        let mut rgb = [0; 6];
        gbr_row::<0>(&mut rgb, &[1, 2], &[3, 4], &[5, 6], true);
        assert_eq!(rgb, [5, 1, 3, 6, 2, 4]);
    }

    #[cfg(target_arch = "x86_64")]
    fn compare<const SHIFT: i32, const SUB: bool>() {
        if !vectorized() {
            return;
        }
        let bytes = if SHIFT != 0 { 2 } else { 1 };
        let div = if SUB { 2 } else { 1 };
        let samples = |n: usize, f: fn(usize) -> usize| -> Vec<u8> {
            if SHIFT != 0 {
                (0..n)
                    .flat_map(|i| {
                        ((((f(i) & 255) << SHIFT) | ((i + i / 19) & ((1 << SHIFT) - 1))) as u16)
                            .to_ne_bytes()
                    })
                    .collect()
            } else {
                (0..n).map(|i| f(i) as u8).collect()
            }
        };
        let y = samples(65536 * div, |i| i * 71 + i / 256);
        let u = samples(65536, |i| i);
        let v = samples(65536, |i| i >> 8);
        for matrix in [1, 2, 4, 5, 6, 7, 9] {
            let coeff = coefficients(matrix).unwrap();
            let fixed = coeff.map(|c| (c * 256.0).round() as i32);
            for w in (1usize..=65).chain([65536 * div]) {
                let n = w.div_ceil(div) * bytes;
                let (y, u, v) = (&y[..w * bytes], &u[..n], &v[..n]);
                let mut expected = vec![0; w * 3];
                let mut actual = Vec::with_capacity(1 + 3 * w * 3);
                actual.push(42);
                // 4:2:2 uses floating point at both ranges, while 4:2:0
                // has an additional full-range fixed-point path.
                for (full, integer) in [(false, false), (true, false), (true, true)] {
                    if integer && !SUB {
                        continue;
                    }
                    if integer {
                        full_row::<SHIFT>(&mut expected, y, u, v, fixed);
                        // SAFETY: runtime detection above and exact row lengths.
                        unsafe {
                            avx2::row::<SHIFT>(&mut actual, y, u, v, fixed);
                        }
                    } else {
                        float_row::<SHIFT, SUB>(&mut expected, y, u, v, coeff, full);
                        // SAFETY: same feature check and row lengths.
                        unsafe {
                            avx2::float::<SHIFT, SUB>(&mut actual, y, u, v, coeff, full);
                        }
                    }
                    assert_eq!(actual[0], 42);
                    assert_eq!(
                        expected,
                        &actual[actual.len() - 3 * w..],
                        "width {w}, matrix {matrix}, full {full}"
                    );
                }
                assert_eq!(actual.len(), 1 + (2 + usize::from(SUB)) * w * 3);
            }
        }
    }

    #[cfg(target_arch = "x86_64")]
    #[test]
    fn avx2_matches_scalar_for_all_formats_and_tails() {
        compare::<0, true>();
        compare::<2, true>();
        compare::<0, false>();
        compare::<2, false>();
        compare::<4, true>();
        compare::<4, false>();
    }

    #[test]
    fn monochrome_uses_only_y_at_both_ranges() {
        struct Luma(Vec<u8>);
        impl Planes for Luma {
            fn row(&self, plane: usize, row: usize) -> &[u8] {
                assert_eq!((plane, row), (0, 0));
                &self.0
            }
        }
        for w in 1..=67 {
            for format in [Format::I400, Format::I400p10, Format::I400p12] {
                let mut y = Vec::new();
                let mut expected = Vec::new();
                for i in 0..w {
                    let v = (i * 73) as u8;
                    if format.bytes_per_sample() == 2 {
                        let shift = format.bit_depth() - 8;
                        y.extend_from_slice(
                            &((u16::from(v) << shift) | ((1 << shift) - 1)).to_ne_bytes(),
                        );
                    } else {
                        y.push(v);
                    }
                    expected.extend_from_slice(&[v; 3]);
                }
                let planes = Luma(y);
                for full_range in [false, true] {
                    let nclx = Nclx {
                        primaries: 1,
                        transfer: 13,
                        matrix: 0,
                        full_range,
                    };
                    assert_eq!(rgb(&planes, w, 1, nclx, format).unwrap(), expected);
                }
            }
        }
    }
}
