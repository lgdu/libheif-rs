// SPDX-License-Identifier: LGPL-3.0-or-later
//! Shared SharpYUV adapter. Keep the original RGB storage borrowed whenever
//! the three channels have a common stride and are native-endian samples.
use super::*;
use sharpyuv::{Rgb, Sample, Yuv420};

#[cfg(heif_native_sharpyuv)]
mod native;

/// Views start at the first R, G and B sample. Strides and step are in bytes.
/// The caller owns alpha, which never enters the conversion.
#[doc(hidden)]
#[derive(Clone, Copy)]
pub struct SharpRgb<'a> {
    pub channels: [&'a [u8]; 3],
    pub strides: [usize; 3],
    pub step: usize,
    pub depth: u8,
    pub little_endian: bool,
}

impl SharpRgb<'_> {
    pub fn convert(
        self,
        width: u32,
        height: u32,
        format: Format,
        profile: Nclx,
    ) -> Result<PlanarImage, PixelError> {
        self.convert_reserved(width, height, format, profile, 0)
    }

    pub(super) fn convert_reserved(
        self,
        width: u32,
        height: u32,
        format: Format,
        profile: Nclx,
        capacity: usize,
    ) -> Result<PlanarImage, PixelError> {
        if format.chroma_id() != 1 || !matches!(self.depth, 8 | 10 | 12 | 16) {
            return Err(PixelError::Layout);
        }
        let size = PlanarInfo::required_bytes(width, height, format).ok_or(PixelError::Limit)?;
        let (w, h) = (width as usize, height as usize);
        let unit = if self.depth == 8 { 1 } else { 2 };
        let row = (w - 1)
            .checked_mul(self.step)
            .and_then(|n| n.checked_add(unit))
            .ok_or(PixelError::Layout)?;
        if self.step < unit
            || self.channels.iter().zip(self.strides).any(|(p, stride)| {
                stride < row || p.len() < row || (p.len() - row) / stride < h - 1
            })
        {
            return Err(PixelError::Layout);
        }
        let common = self.strides.iter().all(|&s| s == self.strides[0]);
        let stride = self.strides[0];
        let depth = self.depth;
        let weights = match profile.matrix {
            1 => (0.2126, 0.0722),
            4 => (0.30, 0.11),
            2 | 5 | 6 => (0.299, 0.114),
            7 => (0.212, 0.087),
            9 => (0.2627, 0.0593),
            _ => return Err(PixelError::UnsupportedMatrix),
        };
        let target = Target {
            format,
            profile,
            weights,
            size,
            capacity,
        };
        if common && unit == 1 {
            return target.render(Rgb {
                channels: self.channels,
                width: w,
                height: h,
                depth,
                step: self.step,
                stride,
            });
        }
        if common
            && unit == 2
            && self.little_endian == cfg!(target_endian = "little")
            && self.step % 2 == 0
            && stride % 2 == 0
            && self
                .channels
                .iter()
                .all(|p| p.as_ptr().cast::<u16>().is_aligned())
        {
            let channels = self.channels.map(|bytes| {
                // SAFETY: the checked alignment leaves no prefix. All u16 bit
                // patterns are valid and an odd trailing pad byte is unused.
                unsafe { bytes.align_to::<u16>().1 }
            });
            return target.render(Rgb {
                channels,
                width: w,
                height: h,
                depth,
                step: self.step / 2,
                stride: stride / 2,
            });
        }
        // Rare cases: swapped byte order, unaligned words or unequal strides.
        // Copy only visible samples. Do not include padding or alpha.
        if unit == 1 {
            self.repack(w, h, target, |p| p[0])
        } else {
            self.repack(w, h, target, |p| {
                if self.little_endian {
                    u16::from_le_bytes([p[0], p[1]])
                } else {
                    u16::from_be_bytes([p[0], p[1]])
                }
            })
        }
    }

    fn repack<T: Sample>(
        self,
        w: usize,
        h: usize,
        target: Target,
        read: impl Fn(&[u8]) -> T,
    ) -> Result<PlanarImage, PixelError> {
        let mut pixels = Vec::new();
        pixels
            .try_reserve_exact(w * h * 3)
            .map_err(|_| PixelError::Limit)?;
        for (plane, stride) in self.channels.into_iter().zip(self.strides) {
            for y in 0..h {
                let row = &plane[y * stride..];
                pixels.extend((0..w).map(|x| read(&row[x * self.step..])));
            }
        }
        let (r, gb) = pixels.split_at(w * h);
        let (g, b) = gb.split_at(w * h);
        target.render(Rgb::planar(r, g, b, w, h, self.depth))
    }
}

struct Target {
    format: Format,
    profile: Nclx,
    weights: (f32, f32),
    size: usize,
    capacity: usize,
}

impl Target {
    fn render<I: Sample>(&self, rgb: Rgb<'_, I>) -> Result<PlanarImage, PixelError> {
        let mut bytes = reserve_pixels(self.size.max(self.capacity))?;
        bytes.resize(self.size, 0);
        if self.format.bit_depth() == 8 {
            self.write(rgb, &mut bytes)?;
        } else {
            // SAFETY: exclusive access to initialized bytes. Every u16 value
            // is valid. The allocation stays a Vec<u8> with its original layout.
            let (prefix, words, suffix) = unsafe { bytes.align_to_mut::<u16>() };
            if prefix.is_empty() && suffix.is_empty() {
                self.write(rgb, words)?;
                if cfg!(target_endian = "big") {
                    for word in words {
                        *word = word.to_le();
                    }
                }
            } else {
                // A byte allocator need not guarantee word alignment.
                let mut tmp = Vec::new();
                tmp.try_reserve_exact(self.size / 2)
                    .map_err(|_| PixelError::Limit)?;
                tmp.resize(self.size / 2, 0u16);
                self.write(rgb, &mut tmp)?;
                for (p, word) in bytes.chunks_exact_mut(2).zip(tmp) {
                    p.copy_from_slice(&word.to_le_bytes());
                }
            }
        }
        Ok(PlanarImage {
            width: rgb.width as u32,
            height: rgb.height as u32,
            format: self.format,
            source_color: self.profile,
            bytes,
        })
    }

    fn write<I: Sample, O: Sample>(
        &self,
        rgb: Rgb<'_, I>,
        samples: &mut [O],
    ) -> Result<(), PixelError> {
        let (y, uv) = samples.split_at_mut(rgb.width * rgb.height);
        let (u, v) = uv.split_at_mut(uv.len() / 2);
        let out = Yuv420::planar(y, u, v, rgb.width, self.format.bit_depth());
        run(rgb, out, self.weights, self.profile.full_range)
    }
}

#[cfg(heif_native_sharpyuv)]
use native::run;

#[cfg(not(heif_native_sharpyuv))]
fn run<I: Sample, O: Sample>(
    rgb: Rgb<'_, I>,
    out: Yuv420<'_, O>,
    (kr, kb): (f32, f32),
    full: bool,
) -> Result<(), PixelError> {
    use sharpyuv::{Error, Matrix, Options, Range};
    let range = if full { Range::Full } else { Range::Limited };
    let matrix =
        Matrix::from_kr_kb(kr, kb, out.depth, range).map_err(|_| PixelError::UnsupportedMatrix)?;
    // SharpYuvConvert uses sRGB refinement irrespective of NCLX transfer.
    // Keep the CPU's native rounding and automatic SIMD selection.
    sharpyuv::convert(
        rgb,
        out,
        Options {
            matrix,
            ..Options::default()
        },
    )
    .map(|_| ())
    .map_err(|e| match e {
        Error::Allocation | Error::Dimensions => PixelError::Limit,
        _ => PixelError::Layout,
    })
}

pub(crate) fn convert(
    image: &PlanarImage,
    format: Format,
    profile: Nclx,
) -> Result<PlanarImage, PixelError> {
    if image.format.chroma_id() != 3
        || image.source_color.matrix != 0
        || !image.source_color.full_range
    {
        return Err(PixelError::Layout);
    }
    sharp_gbr(
        &image.bytes,
        image.width,
        image.height,
        image.format.bit_depth(),
        format,
        profile,
    )
}

/// Convert tightly packed little-endian G, B, R planes to I420.
#[doc(hidden)]
pub fn sharp_gbr(
    gbr: &[u8],
    width: u32,
    height: u32,
    depth: u8,
    format: Format,
    profile: Nclx,
) -> Result<PlanarImage, PixelError> {
    let unit = if depth == 8 { 1 } else { 2 };
    let stride = (width as usize)
        .checked_mul(unit)
        .ok_or(PixelError::Limit)?;
    let plane = stride
        .checked_mul(height as usize)
        .ok_or(PixelError::Limit)?;
    if plane.checked_mul(3) != Some(gbr.len()) {
        return Err(PixelError::Layout);
    }
    let (g, br) = gbr.split_at(plane);
    let (b, r) = br.split_at(plane);
    SharpRgb {
        channels: [r, g, b],
        strides: [stride; 3],
        step: unit,
        depth,
        little_endian: true,
    }
    .convert(width, height, format, profile)
}
