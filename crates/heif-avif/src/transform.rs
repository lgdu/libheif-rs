// SPDX-License-Identifier: LGPL-3.0-or-later
//! Apply each coded AV1 item's aperture and orientation before combining
//! its planes with an optional, independently transformed coverage image.
use crate::{
    ChromaFilter, DecodeError, Format, PlanarImage, PlaneView, WideFormat, grid::Transform,
    native::Timing, with_coded,
};
use DecodeError::{Container, Invalid, Unsupported};
use heif_core::{ImageIndex, Orientation, PrimaryItem};
use heif_pixels::{Output, Planes, reserve_pixels};

type Result<T> = std::result::Result<T, DecodeError>;

// Offsets are signed and relative to the centre of the coded area. An odd
// difference between the two widths may require a half-pixel offset to
// describe an integer left edge. Avoid rounding either fraction early.
fn margins(frame: u32, size: [u32; 2], offset: [u32; 2]) -> Result<(u32, u32)> {
    if size[0] == 0 || size[1] == 0 || offset[1] == 0 {
        return Err(Invalid("clap fraction"));
    }
    if size[0] % size[1] != 0 {
        return Err(Unsupported("fractional aperture"));
    }
    let total = frame
        .checked_sub(size[0] / size[1])
        .ok_or(Invalid("aperture extent"))?;
    let numerator = i128::from(total) * i128::from(offset[1]) + 2 * i128::from(offset[0] as i32);
    let denominator = 2 * i128::from(offset[1]);
    if numerator < 0 || numerator > denominator * i128::from(total) {
        return Err(Invalid("aperture position"));
    }
    if numerator % denominator != 0 {
        return Err(Unsupported("fractional aperture"));
    }
    let first = (numerator / denominator) as u32;
    Ok((first, total - first))
}

fn aperture(item: &PrimaryItem<'_>) -> Result<[u32; 4]> {
    let Some(bytes) = item.clean_aperture else {
        return Ok([0; 4]);
    };
    if bytes.len() != 32 {
        return Err(Invalid("clap length"));
    }
    let word = |i: usize| u32::from_be_bytes(bytes[i..i + 4].try_into().unwrap());
    let frac = |i| [word(i), word(i + 4)];
    let (l, r) = margins(item.width, frac(0), frac(16))?;
    let (t, b) = margins(item.height, frac(8), frac(24))?;
    Ok([l, r, t, b])
}

// Match libheif 1.23.7's pixelimage.cc. Reversing an odd-sized
// subsampled axis can move a chroma sample off its grid. Quarter-turns
// on 4:2:2 would need vertical-only subsampling.
fn needs_full_chroma(image: &PlanarImage, ops: &[Orientation]) -> bool {
    let (mut x, mut y) = (image.width % 2 == 1, image.height % 2 == 1);
    for &op in ops {
        use Orientation::{Mirror, Rotate};
        let full = match (image.format.chroma_id(), op) {
            (1, Rotate(1)) => x,
            (1, Rotate(3)) => y,
            (1, Rotate(2) | Mirror(_)) => x || y,
            (2, Rotate(1 | 3)) => true,
            (2, Rotate(2)) => y,
            (2, Mirror(1)) => x,
            _ => false,
        };
        if full {
            return true;
        }
        if matches!(op, Rotate(1 | 3)) {
            std::mem::swap(&mut x, &mut y);
        }
    }
    false
}

// All input here comes from the validated decoder plane view or a checked
// heif-pixels operation. Row i starts at offset + i * pitch within bytes.
fn geometry(img: &PlanarImage, plane: usize) -> (usize, usize, usize) {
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

fn orient(mut image: PlanarImage, ops: &[Orientation]) -> Result<PlanarImage> {
    if ops.is_empty() {
        return Ok(image);
    }
    if needs_full_chroma(&image, ops) {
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

fn decode(
    index: &ImageIndex<'_>,
    mut item: PrimaryItem<'_>,
    threads: u32,
    timing: Option<&mut Timing>,
) -> Result<PlanarImage> {
    let [l, r, t, b] = aperture(&item)?;
    let ops = index.coded_orientation(item.id).map_err(Container)?;
    item.has_transform = false;
    item.has_orientation = false;
    item.clean_aperture = None;
    let container = item.color.take();
    let mut image = with_coded(item, threads, timing, |pic| pic.view().to_planar())??;
    let source_layout = image.format.chroma_id();
    if [l, r, t, b] != [0; 4] {
        image = image.crop(l, r, t, b)?;
    }
    image = orient(image, &ops)?;
    if source_layout != 3 && image.format.chroma_id() == 3 && !image.source_color.full_range {
        image = full_range(image)?;
    }
    image.source_color = heif_pixels::source_color(container, image.source_color);
    Ok(image)
}

// When a geometric transform needs 4:4:4, libheif requests an unspecified
// output NCLX profile (which defaults to full range). Its color conversion
// graph round-trips limited-range samples through RGB before attaching the
// container's colr property. This takes place before the final RGB request.
fn full_range(mut image: PlanarImage) -> Result<PlanarImage> {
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

struct Native(PlanarImage);

impl Native {
    fn new(mut image: PlanarImage) -> Self {
        if cfg!(target_endian = "big") && image.format.bytes_per_sample() == 2 {
            for pair in image.bytes.chunks_exact_mut(2) {
                pair.swap(0, 1);
            }
        }
        Self(image)
    }

    fn view(&self) -> PlaneView<'_> {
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

pub(super) fn render(
    data: &[u8],
    item: PrimaryItem<'_>,
    threads: u32,
    timing: Option<&mut Timing>,
    wide: Option<WideFormat>,
) -> Result<Output> {
    let index = ImageIndex::parse(data).map_err(Container)?;
    let image = Native::new(decode(&index, item, threads, timing)?);
    let view = image.view();
    if let Some(format) = wide {
        let wide = view.to_avif_wide_rgb(format)?;
        Ok(Output {
            width: wide.width,
            height: wide.height,
            bytes: wide.bytes,
            color: wide.source_color,
            format: view.format(),
        })
    } else {
        Ok(heif_pixels::render_format(
            &image,
            view.width(),
            view.height(),
            view.source_color(),
            false,
            view.format(),
        )?)
    }
}

pub(super) fn with_alpha<T>(
    index: &ImageIndex<'_>,
    color: PrimaryItem<'_>,
    mask: Option<PrimaryItem<'_>>,
    premultiplied: bool,
    threads: u32,
    mut timing: Option<&mut Timing>,
    consume: impl FnOnce(PlaneView<'_>, Option<PlaneView<'_>>, bool) -> Result<T>,
) -> Result<T> {
    let color = Native::new(decode(index, color, threads, timing.as_deref_mut())?);
    let base = color.view();
    let Some(mask) = mask else {
        return consume(base, None, false);
    };
    let mut mask = decode(index, mask, threads, timing)?;
    if mask.format.bit_depth() != base.format().bit_depth() {
        return Err(Unsupported("alpha depth"));
    }
    // libheif scales the transformed alpha to the transformed colour
    // dimensions, including when only the colour item is rotated.
    if (mask.width, mask.height) != (base.width(), base.height()) {
        mask = mask.scale(base.width(), base.height())?;
    }
    consume(base, Some(Native::new(mask).view()), premultiplied)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn limited_range_crop_converts_before_container_override() {
        for format in [Format::I444, Format::I444p10, Format::I444p12] {
            let shift = format.bit_depth() - 8;
            let pack = |samples: [u16; 6]| {
                samples
                    .into_iter()
                    .flat_map(|n| n.to_le_bytes().into_iter().take(format.bytes_per_sample()))
                    .collect::<Vec<u8>>()
            };
            let image = PlanarImage {
                width: 2,
                height: 1,
                source_color: heif_core::Nclx {
                    primaries: 2,
                    transfer: 2,
                    matrix: 2,
                    full_range: false,
                },
                format,
                bytes: pack([16, 235, 128, 128, 128, 128].map(|v| v << shift)),
            };
            let output = full_range(image).unwrap();
            let neutral = 128 << shift;
            let white = (256 << shift) - 1;
            assert_eq!(
                output.bytes,
                pack([0, white, neutral, neutral, neutral, neutral])
            );
            assert_eq!(output.source_color.matrix, 6);
            assert!(output.source_color.full_range);
        }
    }
}
