// SPDX-License-Identifier: LGPL-3.0-or-later
//! Apply the ordered properties of each independent coded item before
//! combining it with its independently transformed coverage plane.
use crate::{
    DecodeError, PlanarImage, PlaneView, WideFormat,
    grid::{Target, chroma::Native, planar},
    native::Timing,
    with_coded,
};
use DecodeError::Container;
use heif_core::{ImageIndex, PrimaryItem};
use heif_pixels::Output;

type Result<T> = std::result::Result<T, DecodeError>;

/// Only skip an explicit zero turn after validating the complete association
/// list. A following mirror still changes the samples, even on a square image.
pub(super) fn identity(ops: &[heif_core::Orientation]) -> bool {
    matches!(ops, [] | [heif_core::Orientation::Rotate(0)])
}

pub(super) fn required(item: &PrimaryItem<'_>) -> bool {
    #[cfg(heif_av1)]
    {
        item.has_transform
    }
    #[cfg(not(heif_av1))]
    {
        // HEVC can directly expose a crop at an aligned origin. A crop at
        // an odd chroma phase needs planar resampling after decoding.
        item.has_orientation
            || (item.clean_aperture.is_some()
                && matches!(
                    crate::aperture::Area::from_item(item, crate::Format::I420),
                    Err(DecodeError::Unsupported(_))
                ))
    }
}

pub(super) fn decode(
    index: &ImageIndex<'_>,
    item: PrimaryItem<'_>,
    threads: u32,
    timing: Option<&mut Timing>,
) -> Result<PlanarImage> {
    if !required(&item) {
        return Ok(with_coded(item, threads, timing, |pic| {
            pic.view().to_planar()
        })??);
    }
    let (ops, crop) = index.coded_transforms(item.id).map_err(Container)?;
    decode_ordered(item, &ops, crop, threads, timing)
}

/// Apply a previously resolved sequence, including an intermediate crop.
pub(super) fn decode_ordered(
    item: PrimaryItem<'_>,
    ops: &[heif_core::Orientation],
    crop: usize,
    threads: u32,
    timing: Option<&mut Timing>,
) -> Result<PlanarImage> {
    let mut coded = item.coded_view();
    // Match the grid path: process the decoder's signal before applying
    // a container colour override to the transformed image.
    coded.color = None;
    let image = with_coded(coded, threads, timing, |pic| pic.view().to_planar())??;
    planar::transform(image, ops, item.clean_aperture, crop, item.color)
}

pub(super) fn standalone(
    data: &[u8],
    item: PrimaryItem<'_>,
    threads: u32,
    timing: Option<&mut Timing>,
) -> Result<PlanarImage> {
    let index = ImageIndex::parse(data).map_err(Container)?;
    decode(&index, item, threads, timing)
}

pub(super) fn render(
    data: &[u8],
    item: PrimaryItem<'_>,
    threads: u32,
    timing: Option<&mut Timing>,
    wide: Option<WideFormat>,
) -> Result<Output> {
    let image = standalone(data, item, threads, timing)?;
    planar::render(image, wide.map_or(Target::Rgb, Target::Wide))
}

pub(super) fn pair(
    index: &ImageIndex<'_>,
    color: PrimaryItem<'_>,
    mask: Option<PrimaryItem<'_>>,
    threads: u32,
    mut timing: Option<&mut Timing>,
) -> Result<(PlanarImage, Option<PlanarImage>)> {
    let color = decode(index, color, threads, timing.as_deref_mut())?;
    let Some(mask) = mask else {
        return Ok((color, None));
    };
    let mut mask = decode(index, mask, threads, timing)?;
    // libheif scales the transformed alpha to the transformed colour
    // dimensions, including when only the colour item is rotated.
    if (mask.width, mask.height) != (color.width, color.height) {
        mask = mask.scale(color.width, color.height)?;
    }
    Ok((color, Some(mask)))
}

pub(super) fn with_alpha<T>(
    index: &ImageIndex<'_>,
    color: PrimaryItem<'_>,
    mask: Option<PrimaryItem<'_>>,
    premultiplied: bool,
    threads: u32,
    timing: Option<&mut Timing>,
    consume: impl FnOnce(PlaneView<'_>, Option<PlaneView<'_>>, bool) -> Result<T>,
) -> Result<T> {
    let (color, mask) = pair(index, color, mask, threads, timing)?;
    let color = Native::new(color);
    let mask = mask.map(Native::new);
    consume(color.view(), mask.as_ref().map(Native::view), premultiplied)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Format;
    use crate::grid::chroma::full_range;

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

#[cfg(all(test, feature = "encode"))]
mod encoding_tests {
    use crate::{
        AlphaOptions, EncodeMode::Lossless, Format, GridTransform, PlanarImage, decode,
        decode_planar, decode_planar_into, decode_planar_with_alpha, decode_rgba, encode_lossless,
        encode_planar_with_alpha_and_transforms, encode_planar_with_transforms,
        encode_rgba_with_transforms, encode_with_orientation, with_decoded_alpha_planes,
    };

    #[test]
    fn exif_preserves_packets_and_rotates_each_odd_sized_input() {
        let (w, h) = (67u32, 65u32);
        let rgb: Vec<u8> = (0..w * h * 3).map(|i| (i * 31 + i / 17) as u8).collect();
        let raw = encode_lossless(&rgb, w, h).unwrap();
        let original = heif_core::PrimaryItem::parse(&raw).unwrap();
        for bad in [0, 9, 255] {
            assert!(encode_with_orientation(&rgb, w, h, Lossless, bad).is_err());
        }
        for exif in 1..=8 {
            let file = encode_with_orientation(&rgb, w, h, Lossless, exif).unwrap();
            assert_eq!(
                heif_core::PrimaryItem::parse(&file).unwrap().data,
                original.data
            );
            if exif == 1 {
                assert_eq!(file, raw);
            }
            let image = decode(&file).unwrap();
            let size = if exif < 5 { (w, h) } else { (h, w) };
            assert_eq!((image.width, image.height), size);
            for y in 0..h {
                for x in 0..w {
                    let (u, v) = match exif {
                        1 => (x, y),
                        2 => (w - 1 - x, y),
                        3 => (w - 1 - x, h - 1 - y),
                        4 => (x, h - 1 - y),
                        5 => (y, x),
                        6 => (h - 1 - y, x),
                        7 => (h - 1 - y, w - 1 - x),
                        8 => (y, w - 1 - x),
                        _ => unreachable!(),
                    };
                    let a = ((y * w + x) * 3) as usize;
                    let b = ((v * size.0 + u) * 3) as usize;
                    assert_eq!(image.rgb[b..b + 3], rgb[a..a + 3], "Exif {exif}");
                }
            }
        }
    }

    #[test]
    fn planar_borrowed_reused_and_rgba_follow_the_same_crop_after_rotation() {
        use GridTransform::{Crop, Rotate};
        let ops = [
            Rotate(3),
            Crop {
                left: 3,
                top: 1,
                width: 53,
                height: 61,
            },
        ];
        let color = PlanarImage {
            width: 67,
            height: 65,
            format: Format::I400,
            source_color: heif_pixels::ENCODE_COLOR,
            bytes: (0..67 * 65).map(|i| (i % 251) as u8).collect(),
        };
        let rgba: Vec<_> = color.bytes.iter().flat_map(|&v| [v, v, v, v]).collect();
        let alpha: Vec<_> = color
            .bytes
            .iter()
            .flat_map(|&v| (u16::from(v) * 15).to_le_bytes())
            .collect();
        let opts = AlphaOptions {
            premultiplied: true,
            threads: Some(1),
            ..AlphaOptions::new(Lossless)
        };
        let file = encode_planar_with_transforms(&color, Lossless, &ops).unwrap();
        let gray = decode_planar(&file).unwrap();
        assert_eq!((gray.width, gray.height), (53, 61));
        let mut buf = vec![0; 53 * 61];
        decode_planar_into(&file, &mut buf).unwrap();
        assert_eq!(gray.bytes, buf);
        let pair = encode_planar_with_alpha_and_transforms(&color, &alpha, 12, opts, &ops).unwrap();
        let planes = decode_planar_with_alpha(&pair).unwrap();
        assert!(planes.premultiplied);
        assert_eq!(planes.alpha_bit_depth, 12);
        assert_eq!(planes.color.bytes, gray.bytes);
        // The HDR path treats each independent image as a one-tile grid.
        // Neither a colour crop nor a mask crop may move before rotation.
        let index = heif_core::ImageIndex::parse(&pair).unwrap();
        let mut base = crate::iso_base(&index).unwrap();
        let (mask, _) = crate::alpha_grid::resolve(&index, &base, true).unwrap();
        base.has_alpha = false;
        assert_eq!(
            crate::grid::planar::assemble(&base, 1, None).unwrap().bytes,
            gray.bytes
        );
        assert_eq!(
            crate::grid::planar::assemble(&mask, 1, None).unwrap().bytes,
            planes.alpha
        );
        with_decoded_alpha_planes(&pair, |c, a, p| {
            assert!(p);
            assert_eq!(c.to_planar().unwrap().bytes, gray.bytes);
            assert_eq!(a.to_planar().unwrap().bytes, planes.alpha);
        })
        .unwrap();
        let packed = encode_rgba_with_transforms(&rgba, 67, 65, opts, &ops).unwrap();
        let image = decode_rgba(&packed).unwrap();
        assert!(image.premultiplied);
        for i in 0..53 * 61 {
            let v = color.bytes[(64 - (3 + i % 53)) * 67 + (1 + i / 53)];
            assert_eq!(buf[i], v);
            assert_eq!(
                planes.alpha[2 * i..2 * i + 2],
                (u16::from(v) * 15).to_le_bytes()
            );
            assert_eq!(image.rgba[4 * i..4 * i + 4], [v; 4]);
        }
    }
}

// libheif 1.23.7 tests/rotate_planes.cc. Exercise the same byte and
// two-byte permutations as the planar path, including all 16 storage bits.
#[test]
fn rotate_every_sample_at_tile_and_block_edges() {
    use crate::grid::Transform;
    use heif_core::Orientation::Rotate;
    fn check<const N: usize>(w: usize, h: usize, turns: u8) {
        let sample = |x: usize, y: usize| {
            let (x, y) = (x as u32, y as u32);
            (x.wrapping_mul(2_654_435_761) ^ y.wrapping_mul(40503) ^ (x * y)).to_le_bytes()
        };
        let input: Vec<u8> = (0..w * h)
            .flat_map(|i| sample(i % w, i / w).into_iter().take(N))
            .collect();
        let rotation = Transform::new(&[Rotate(turns)]);
        let (width, height) = if turns == 2 { (w, h) } else { (h, w) };
        assert_eq!(rotation.axes(w, h), (width, height));
        let mut out = vec![0; input.len()];
        rotation.blit_pixels::<N>(&mut out, width * N, 0, 0, (w, h), &input);
        for (i, pixel) in out.chunks_exact(N).enumerate() {
            let (x, y) = (i % width, i / width);
            let (sx, sy) = match turns {
                1 => (w - 1 - y, x),
                2 => (w - 1 - x, h - 1 - y),
                3 => (y, h - 1 - x),
                _ => unreachable!(),
            };
            assert_eq!(pixel, &sample(sx, sy)[..N]);
        }
    }
    for (w, h) in [
        (1, 1),
        (7, 9),
        (9, 7),
        (8, 8),
        (64, 64),
        (65, 130),
        (130, 65),
        (200, 123),
    ] {
        for turns in 1..=3 {
            check::<1>(w, h, turns);
            check::<2>(w, h, turns);
        }
    }
}
