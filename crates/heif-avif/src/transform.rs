// SPDX-License-Identifier: LGPL-3.0-or-later
//! Apply each coded AV1 item's aperture and orientation before combining
//! its planes with an optional, independently transformed coverage image.
use crate::{
    DecodeError, PlanarImage, PlaneView, WideFormat,
    grid::chroma::{Native, full_range, orient},
    native::Timing,
    with_coded,
};
use DecodeError::{Container, Invalid, Unsupported};
use heif_core::{ImageIndex, PrimaryItem};
use heif_pixels::Output;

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
    use crate::Format;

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
