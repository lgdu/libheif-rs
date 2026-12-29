// SPDX-License-Identifier: LGPL-3.0-or-later
//! Shared planar orientation and libheif chroma conversion order.
use super::{Format, Result, Transform, Unsupported};
use crate::{ChromaFilter, PlanarImage, PlaneView, WideFormat};
use heif_core::Orientation;
use heif_pixels::{Planes, reserve_pixels};

// Match libheif 1.23.7's pixelimage.cc. Reversing an odd-sized
// subsampled axis can move a chroma sample off its grid. Quarter-turns
// on 4:2:2 would need vertical-only subsampling.
pub(super) fn needs_full_chroma(
    width: u32,
    height: u32,
    format: Format,
    ops: &[Orientation],
) -> bool {
    let (mut x, mut y) = (width, height);
    for &op in ops {
        if op.needs_full_chroma(x, y, format.chroma_id()) {
            return true;
        }
        if matches!(op, Orientation::Rotate(1 | 3)) {
            std::mem::swap(&mut x, &mut y);
        }
    }
    false
}

// All input here comes from the validated decoder plane view or a checked
// heif-pixels operation. Row i starts at offset + i * pitch within bytes.
pub(super) fn geometry(img: &PlanarImage, plane: usize) -> (usize, usize, usize) {
    let (w, h) = (img.width as usize, img.height as usize);
    if plane == 0 {
        return (0, w, h);
    }
    let cw = w.div_ceil(img.format.chroma_divisor());
    let ch = h.div_ceil(img.format.chroma_divisor_y());
    (
        (w * h + (plane - 1) * cw * ch) * img.format.bytes_per_sample(),
        cw,
        ch,
    )
}

/// Transpose directly from padded decoder rows into final planar storage.
/// Complete 16×16 luma blocks guarantee 8×8 chroma blocks on both axes.
pub(crate) fn transpose_420(
    src: &impl Planes,
    view: &PlaneView<'_>,
    ops: &[Orientation],
) -> Result<Option<PlanarImage>> {
    let (w, h) = (view.width(), view.height());
    if ops.is_empty() || view.format() != Format::I420 || (w | h) & 15 != 0 {
        return Ok(None);
    }
    let t = Transform::new(ops);
    if !t.transpose {
        return Ok(None);
    }
    let transposed = super::Rotated420::oriented(src, w as usize, h as usize, t.flip_x, t.flip_y)?;
    Ok(Some(PlanarImage {
        width: h,
        height: w,
        format: view.format(),
        source_color: view.source_color(),
        bytes: transposed.data,
    }))
}

pub(crate) fn orient(mut image: PlanarImage, ops: &[Orientation]) -> Result<PlanarImage> {
    if crate::transform::identity(ops) {
        return Ok(image);
    }
    if needs_full_chroma(image.width, image.height, image.format, ops) {
        let format = match image.format.bit_depth() {
            8 => Format::I444,
            10 => Format::I444p10,
            _ => Format::I444p12,
        };
        image = image.resample_chroma(format, ChromaFilter::Bilinear)?;
    }
    let transform = Transform::new(ops);
    let mut bytes = reserve_pixels(image.bytes.len())?;
    bytes.resize(image.bytes.len(), 0);
    let unit = image.format.bytes_per_sample();
    for plane in 0..image.format.plane_count() {
        let (start, w, h) = geometry(&image, plane);
        let end = start + w * h * unit;
        let src = &image.bytes[start..end];
        let dst = &mut bytes[start..end];
        let stride = transform.axes(w, h).0 * unit;
        if unit == 1 {
            transform.blit_pixels::<1>(dst, stride, 0, 0, (w, h), src);
        } else {
            transform.blit_pixels::<2>(dst, stride, 0, 0, (w, h), src);
        }
    }
    let (w, h) = transform.axes(image.width as usize, image.height as usize);
    image.width = w as u32;
    image.height = h as u32;
    image.bytes = bytes;
    Ok(image)
}
// When a geometric transform needs 4:4:4, libheif requests an unspecified
// output NCLX profile (which defaults to full range). Its color conversion
// graph round-trips limited-range samples through RGB before attaching the
// container's colr property. This takes place before the final RGB request.
pub(crate) fn full_range(mut image: PlanarImage) -> Result<PlanarImage> {
    let profile = &mut image.source_color;
    if profile.primaries == 2 {
        profile.primaries = 1;
    }
    if profile.transfer == 2 {
        profile.transfer = 13;
    }
    if profile.matrix == 2 {
        profile.matrix = 6;
    }
    let (kr, kb): (f32, f32) = match profile.matrix {
        1 => (0.2126, 0.0722),
        4 => (0.30, 0.11),
        5 | 6 => (0.299, 0.114),
        7 => (0.212, 0.087),
        9 => (0.2627, 0.0593),
        _ => return Err(Unsupported("color matrix")),
    };
    let kg = 1.0 - kr - kb;
    let native = Native::new(image);
    let view = native.view();
    let unit = view.format().bytes_per_sample();
    let bytes = if unit == 1 {
        heif_pixels::render_format(
            &native,
            view.width(),
            view.height(),
            view.source_color(),
            false,
            view.format(),
        )?
        .bytes
    } else {
        view.to_avif_wide_rgb(WideFormat::RgbLe)?.bytes
    };
    let mut image = native.0;
    image.source_color.full_range = true;
    let max = (1u16 << image.format.bit_depth()) - 1;
    let mid = f32::from(max.div_ceil(2));
    let n = bytes.len() / 3;
    for (i, pixel) in bytes.chunks_exact(3 * unit).enumerate() {
        let [r, g, b] = [0, 1, 2].map(|c| {
            if unit == 1 {
                f32::from(pixel[c])
            } else {
                f32::from(u16::from_le_bytes([pixel[2 * c], pixel[2 * c + 1]]))
            }
        });
        let y = r * kr + g * kg + b * kb;
        let u = r * (-kr / (1.0 - kb) / 2.0) + g * (-kg / (1.0 - kb) / 2.0) + b * 0.5;
        let v = r * 0.5 + g * (-kg / (1.0 - kr) / 2.0) + b * (-kb / (1.0 - kr) / 2.0);
        for (plane, value) in [y, u + mid, v + mid].into_iter().enumerate() {
            let word = ((value + 0.5) as u16).min(max).to_le_bytes();
            let start = plane * n + i * unit;
            image.bytes[start..start + unit].copy_from_slice(&word[..unit]);
        }
    }
    Ok(image)
}

pub(crate) struct Native(PlanarImage);

impl Native {
    pub(crate) fn new(mut image: PlanarImage) -> Self {
        if cfg!(target_endian = "big") && image.format.bytes_per_sample() == 2 {
            for pair in image.bytes.chunks_exact_mut(2) {
                pair.swap(0, 1);
            }
        }
        Self(image)
    }

    pub(crate) fn view(&self) -> PlaneView<'_> {
        let img = &self.0;
        PlaneView::new(self, img.width, img.height, img.source_color, img.format)
    }
}

impl Planes for Native {
    fn row(&self, plane: usize, row: usize) -> &[u8] {
        let (offset, w, _) = geometry(&self.0, plane);
        let pitch = w * self.0.format.bytes_per_sample();
        let start = offset + row * pitch;
        &self.0.bytes[start..start + pitch]
    }
}
