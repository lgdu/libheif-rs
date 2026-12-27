// SPDX-License-Identifier: LGPL-3.0-or-later
//! libheif 1.23.7 alpha.cc flattens planar RGB at the source depth,
//! then restores the input sampling before packing the opaque output.
use super::{Failure, Handle, Output, RGB, RGB8, Settings};
use crate::decode::output::Native;
use heif_pixels::{Background, ENCODE_COLOR, Format, PlanarImage, PlaneView};

pub(crate) fn requested(
    o: &Settings,
    colorspace: i32,
    chroma: i32,
) -> Result<Option<Background>, Failure> {
    // Packed RGBA preserves the source coverage, even with a background.
    if let Some(bg) = o
        .background
        .filter(|_| !matches!((colorspace, chroma), (RGB, 11 | 13 | 15)))
    {
        if !matches!(
            (colorspace, chroma),
            (RGB, RGB8 | 12 | 14) | (0, 1..=3) | (2, 0)
        ) || o.only_preferred
            || o.profile.is_some_and(|p| p != heif_pixels::ENCODE_COLOR)
        {
            return Err(Failure::Conversion);
        }
        return Ok(Some(bg));
    }
    Ok(None)
}

pub(super) fn background(
    data: &[u8],
    h: &Handle,
    o: &Settings,
    threads: u32,
    chroma: i32,
    bg: Background,
) -> Result<Output, Failure> {
    let progress = o.progress_observer();
    let render = |view: PlaneView<'_>, mask: Option<PlaneView<'_>>, premultiplied| {
        render(view, mask, premultiplied, chroma, bg, o)
    };
    if h.info.decoder() == "dav1d" {
        heif_avif::with_item_planes_observed(
            data,
            h.info.id,
            threads,
            o.plane_options(),
            &progress,
            render,
        )?
    } else {
        heif_heic::with_item_planes_observed(
            data,
            h.info.id,
            threads,
            o.plane_options(),
            &progress,
            render,
        )?
    }
}

pub(crate) fn render(
    view: PlaneView<'_>,
    mask: Option<PlaneView<'_>>,
    premultiplied: bool,
    chroma: i32,
    bg: Background,
    o: &Settings,
) -> Result<Output, Failure> {
    let mask = mask.ok_or(Failure::Invalid)?;
    if matches!(chroma, 0..=3) {
        // Composite in RGB, then let the normal planar conversion select
        // the caller's chroma sampling and apply any depth reduction.
        let flat = Native::new(flatten(&view, &mask, bg)?);
        return crate::decode::output::render(
            flat.view(),
            None,
            false,
            if chroma == 0 { 2 } else { 0 },
            chroma,
            o,
            false,
        );
    }
    let mut output = Output {
        nclx: None,
        colorspace: RGB,
        chroma,
        planes: vec![],
        premultiplied,
    };
    // The reference can pack RGB24 straight from planar RGB,
    // dropping coverage without taking the flattening operator.
    if chroma == RGB8 && !matches!(view.format(), Format::I420 | Format::I400) {
        output.packed(&view, None, o)?;
    } else {
        let flat = Native::new(flatten(&view, &mask, bg)?);
        output.packed(&flat.view(), None, o)?;
    }
    Ok(output)
}

pub(super) fn pixel(bg: Background, x: usize, y: usize) -> [u16; 3] {
    match bg {
        Background::Solid(color) => color,
        Background::Checkerboard {
            primary,
            secondary,
            square_size,
        } => {
            let size = usize::from(square_size);
            if size == 0 || ((x / size) ^ (y / size)) & 1 != 0 {
                primary
            } else {
                secondary
            }
        }
    }
}

fn flatten(
    view: &PlaneView<'_>,
    mask: &PlaneView<'_>,
    bg: Background,
) -> Result<PlanarImage, Failure> {
    if view.width() != mask.width() || view.height() != mask.height() {
        return Err(Failure::Invalid);
    }
    let fmt = view.format();
    let bits = fmt.bit_depth();
    let unit = fmt.bytes_per_sample();
    let mono = fmt.plane_count() == 1;
    let mut image = view.to_planar()?;
    let bg = if mono {
        bg.monochrome()
    } else {
        let rgb = match bits {
            8 => Format::I444,
            10 => Format::I444p10,
            12 => Format::I444p12,
            _ => return Err(Failure::Conversion),
        };
        image = image.convert_via_rgb(
            rgb,
            heif_core::Nclx {
                matrix: 0,
                ..ENCODE_COLOR
            },
        )?;
        bg
    };
    let width = view.width() as usize;
    let count = width * view.height() as usize;
    let max = (1u32 << bits) - 1;
    for y in 0..view.height() as usize {
        let row = mask.row(0, y).ok_or(Failure::Invalid)?;
        for (x, c) in row
            .chunks_exact(mask.format().bytes_per_sample())
            .enumerate()
        {
            let alpha = if c.len() == 1 {
                u16::from(c[0])
            } else {
                u16::from_ne_bytes([c[0], c[1]])
            };
            let a = u32::from(mask.format().rescale_alpha(alpha, fmt));
            if a > max {
                return Err(Failure::Invalid);
            }
            let [r, g, b] = pixel(bg, x, y);
            for (index, back) in [g, b, r]
                .into_iter()
                .take(image.format.plane_count())
                .enumerate()
            {
                let i = (index * count + y * width + x) * unit;
                let pixel = &mut image.bytes[i..i + unit];
                let value = if unit == 1 {
                    u16::from(pixel[0])
                } else {
                    u16::from_le_bytes([pixel[0], pixel[1]])
                };
                let mixed =
                    (u32::from(value) * a + u32::from(back >> (16 - bits)) * (max - a)) >> bits;
                pixel.copy_from_slice(&(mixed as u16).to_le_bytes()[..unit]);
            }
        }
    }
    if mono || image.source_color == view.source_color() {
        Ok(image)
    } else {
        Ok(image.convert_via_rgb(fmt, view.source_color())?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(format: Format, bytes: Vec<u8>) -> Native {
        Native::new(PlanarImage {
            width: 3,
            height: 1,
            format,
            source_color: heif_core::Nclx {
                matrix: 0,
                ..ENCODE_COLOR
            },
            bytes,
        })
    }

    #[test]
    fn checkerboard_uses_the_secondary_square_first_and_truncates_alpha() {
        let image = row(Format::I444, vec![255; 9]);
        let mask = row(
            Format::I400p12,
            [0u16, 15, 4095]
                .map(u16::to_le_bytes)
                .as_flattened()
                .to_vec(),
        );
        let bg = Background::Checkerboard {
            primary: [0xffff, 0, 0],
            secondary: [0, 0xffff, 0],
            square_size: 1,
        };
        let flat = flatten(&image.view(), &mask.view(), bg).unwrap();
        // RGB is stored in G,B,R plane order. The reference divides by
        // 256 rather than 255, even at the two coverage endpoints.
        assert_eq!(flat.bytes, [254, 0, 254, 0, 0, 254, 0, 254, 254]);
    }

    #[test]
    fn monochrome_scales_coverage_before_composition() {
        let image = row(
            Format::I400p10,
            [1023u16; 3].map(u16::to_le_bytes).as_flattened().to_vec(),
        );
        let mask = row(Format::I400, vec![0, 128, 255]);
        let flat = flatten(&image.view(), &mask.view(), Background::Solid([0; 3])).unwrap();
        assert_eq!(
            flat.bytes,
            [0u16, 513, 1022].map(u16::to_le_bytes).as_flattened()
        );
    }
}
