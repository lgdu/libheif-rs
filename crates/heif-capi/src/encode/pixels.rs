// SPDX-License-Identifier: LGPL-3.0-or-later
use super::{Encoder, EncodingOptions, Error, Failure, Image, Nclx};
use crate::{ALLOCATION, decode::output::format};
use heif_pixels::{
    ChromaDownsampling, ChromaUpsampling, ENCODE_COLOR, PlanarImage, PlanarInfo,
    SequenceColorOptions, SequenceProfile, reserve_pixels,
};

#[cfg(heif_sharpyuv)]
mod sharp;

/// Copy only visible samples, never padding. Planar words are native endian,
/// interleaved ones use the byte order specified by the chroma enum.
pub(crate) fn collect(
    image: &Image,
    channels: &[i32],
    chroma: i32,
    source_color: Nclx,
) -> Result<PlanarImage, Error> {
    let (width, height) = (image.width, image.height);
    let first = image.plane(channels[0]).ok_or(Failure::Conversion)?;
    let bits = first.2.try_into().map_err(|_| Failure::Conversion)?;
    let format = format(chroma, bits)?;
    let size = PlanarInfo::required_bytes(width, height, format).ok_or(Failure::Limit)?;
    let mut bytes = reserve_pixels(size).map_err(|_| ALLOCATION)?;
    let bps = format.bytes_per_sample();
    for (index, &channel) in channels.iter().enumerate() {
        let (data, stride, depth, w, h) = image.plane(channel).ok_or(Failure::Conversion)?;
        let (dx, dy) = if index == 0 {
            (1, 1)
        } else {
            (format.chroma_divisor(), format.chroma_divisor_y())
        };
        if depth != first.2
            || w as usize != (width as usize).div_ceil(dx)
            || h as usize != (height as usize).div_ceil(dy)
        {
            return Err(Failure::Conversion.into());
        }
        let (components, component, be) = if channel == 10 {
            if !(10..=15).contains(&image.chroma) || (image.chroma >= 12) != (bps == 2) {
                return Err(Failure::Conversion.into());
            }
            let components = 3 + (image.chroma & 1) as usize;
            let component = if chroma == 0 { 3 } else { [1, 2, 0][index] };
            (components, component, image.chroma <= 13)
        } else {
            (1, 0, cfg!(target_endian = "big"))
        };
        let row_bytes = w as usize * components * bps;
        if stride < row_bytes
            || stride == 0
            || component >= components
            || data.len() / stride < h as usize - 1
        {
            return Err(Failure::Conversion.into());
        }
        for y in 0..h as usize {
            let row = data[y * stride..]
                .get(..row_bytes)
                .ok_or(Failure::Conversion)?;
            if components == 1 && (bps == 1 || !be) {
                bytes.extend_from_slice(row);
                continue;
            }
            for pixel in row.chunks_exact(components * bps) {
                let at = component * bps;
                if bps == 1 {
                    bytes.push(pixel[at]);
                } else if be {
                    bytes.extend([pixel[at + 1], pixel[at]]);
                } else {
                    bytes.extend_from_slice(&pixel[at..at + 2]);
                }
            }
        }
    }
    let plane = PlanarImage {
        width,
        height,
        bytes,
        format,
        source_color,
    };
    // All dimensions and row lengths were checked while packing. The
    // remaining failure for a complete plane is an out-of-range sample.
    plane.validate().map_err(|_| {
        crate::error(
            5,
            2006,
            c"Plane contains sample values that exceed its bit depth",
        )
    })?;
    Ok(plane)
}

// The packed 8-bit path averages RGB samples as integers before applying
// the chroma matrix. The planar RGB path deliberately rounds differently.
fn packed_420(image: &Image) -> Result<PlanarImage, Error> {
    let (data, stride, bits, width, height) = image.plane(10).ok_or(Failure::Conversion)?;
    let rgba = image.chroma == 11;
    let (w, h) = (width as usize, height as usize);
    let row = w * if rgba { 4 } else { 3 };
    if bits != 8
        || (width, height) != (image.width, image.height)
        || stride < row
        || PlanarInfo::required_bytes(width, height, heif_pixels::Format::I420).is_none()
    {
        return Err(Failure::Conversion.into());
    }
    let converted = if !rgba && w % 2 == 0 && h % 2 == 0 {
        heif_pixels::rgb_to_i420_strided(data, width, height, stride)
    } else {
        let mut tight = reserve_pixels(row * h).map_err(|_| ALLOCATION)?;
        for line in data.chunks(stride).take(h) {
            tight.extend_from_slice(line.get(..row).ok_or(Failure::Conversion)?);
        }
        if rgba {
            heif_pixels::rgba_to_i420(&tight, width, height)
        } else {
            heif_pixels::rgb_to_i420(&tight, width, height)
        }
    };
    let mut bytes = converted.map_err(|_| Failure::Conversion)?.into_bytes();
    // The adapters accept tight planes. Remove only luma padding, keeping
    // the rounded-up chroma dimensions intact for odd-sized images.
    let pitch = w.next_multiple_of(2);
    let padded = pitch * h.next_multiple_of(2);
    if padded != w * h {
        if pitch != w {
            for y in 1..h {
                bytes.copy_within(y * pitch..y * pitch + w, y * w);
            }
        }
        bytes.copy_within(padded.., w * h);
        bytes.truncate(w * h + padded / 2);
    }
    Ok(PlanarImage {
        width,
        height,
        format: heif_pixels::Format::I420,
        source_color: ENCODE_COLOR,
        bytes,
    })
}

pub(crate) fn prepare(
    image: &Image,
    encoder: &Encoder,
    options: &EncodingOptions,
    profile: Option<Nclx>,
) -> Result<(PlanarImage, Option<PlanarImage>), Error> {
    image.check_encoding_layout()?;
    let interleaved = image.colorspace == 1 && matches!(image.chroma, 10..=15);
    let target = match encoder.chroma {
        "420" => 1,
        "422" => 2,
        "444" => 3,
        _ => return Err(Failure::Conversion.into()),
    };
    let mut dst = profile.unwrap_or(ENCODE_COLOR);
    let rgb = Nclx {
        matrix: 0,
        full_range: true,
        ..dst
    };
    let source = image.profiles.nclx.unwrap_or(dst);
    let mut color = match (image.colorspace, image.chroma) {
        #[cfg(heif_sharpyuv)]
        (1, 3 | 10..=15) if target == 1 && options.color_conversion_options.down == 3 => {
            let input = image
                .plane(if interleaved { 10 } else { 3 })
                .ok_or(Failure::Conversion)?
                .2;
            let depth = if input == 16 {
                12
            } else {
                u8::try_from(input).map_err(|_| Failure::Conversion)?
            };
            sharp::convert(image, dst, depth)?
        }
        (1, 10 | 11)
            if target == 1
                // JPEG forces BT.601 primaries and transfer. Its full-range
                // matrix uses the same packed integer averages as 1/13/6.
                && (dst == ENCODE_COLOR || (encoder.format == 3 && dst.matrix == 6 && dst.full_range))
                && (options.color_conversion_options.only_preferred == 0
                    || options.color_conversion_options.down == 2) =>
        {
            packed_420(image)?
        }
        (1, 3) => collect(image, &[4, 5, 3], 3, rgb)?,
        (1, 10..=15) => collect(image, &[10; 3], 3, rgb)?,
        (0, 1..=3) => collect(image, &[0, 1, 2], image.chroma, source)?,
        (2, 0) | (0, 0) => collect(image, &[0], 0, source)?,
        _ => return Err(Failure::Conversion.into()),
    };
    if color.format.chroma_id() != 0 {
        let conversion = options.color_conversion_options;
        let preferred = conversion.only_preferred != 0;
        let input = i32::from(color.format.chroma_id());
        if preferred
            && ((target < input && !matches!(conversion.down, 1 | 2))
                || (target > input && !matches!(conversion.up, 1 | 2)))
        {
            return Err(Failure::Conversion.into());
        }
        if dst.matrix == 2 {
            dst.matrix = 6;
        }
        let src = color.source_color;
        if interleaved && image.chroma >= 12 && input > target && preferred && conversion.down == 2
        {
            // The direct packed HDR conversion is unavailable with forced
            // averaging. Quantize each Cb/Cr sample before the 2x2/2x1 mean.
            let layout = format(target, color.format.bit_depth())?;
            color = color
                .convert_via_rgb(color.format, dst)
                .and_then(|full| full.resample_chroma(layout, heif_pixels::ChromaFilter::Average))
                .map_err(|_| Failure::Conversion)?;
        } else if input != target && (conversion.down == 1 || conversion.up == 1) {
            let prefs = SequenceProfile {
                color_conversion_options: SequenceColorOptions {
                    downsampling: if conversion.down == 1 {
                        ChromaDownsampling::Nearest
                    } else {
                        ChromaDownsampling::Average
                    },
                    upsampling: if conversion.up == 1 {
                        ChromaUpsampling::Nearest
                    } else {
                        ChromaUpsampling::Bilinear
                    },
                    only_use_preferred_chroma_algorithm: preferred,
                    ..Default::default()
                },
                output_nclx_profile: Some(dst),
                ..Default::default()
            };
            let layout = format(target, color.format.bit_depth())?;
            if let Some(converted) = prefs
                .convert(&color, layout)
                .map_err(|_| Failure::Conversion)?
            {
                color = converted;
            }
        } else if dst.matrix != src.matrix || dst.full_range != src.full_range {
            let layout = format(target, color.format.bit_depth())?;
            color = color
                .convert_via_rgb(layout, dst)
                .map_err(|_| Failure::Conversion)?;
        } else if let Some(converted) = color
            .convert_encoder_chroma(target as u8, preferred)
            .map_err(|_| Failure::Conversion)?
        {
            color = converted;
        }
    }
    color.source_color = dst;
    let alpha_channel = if options.save_alpha == 0 {
        None
    } else if interleaved && image.chroma & 1 != 0 {
        Some(10)
    } else {
        image.plane(6).map(|_| 6)
    };
    let alpha = alpha_channel
        .map(|channel| {
            #[cfg(heif_sharpyuv)]
            if options.color_conversion_options.down == 3 && target == 1 && image.colorspace == 1 {
                return sharp::alpha(image, channel, color.format.bit_depth());
            }
            collect(image, &[channel], 0, ENCODE_COLOR)
        })
        .transpose()?;
    Ok((color, alpha))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::decode::{Output, Plane};

    fn rgba(chroma: i32, depth: i32, pixels: &[u16]) -> Image {
        let bytes = pixels
            .iter()
            .flat_map(|v| {
                if chroma == 13 {
                    v.to_be_bytes()
                } else {
                    v.to_le_bytes()
                }
            })
            .collect();
        Image::new(Output {
            colorspace: 1,
            chroma,
            nclx: None,
            premultiplied: false,
            planes: vec![Plane {
                channel: 10,
                width: 2,
                height: 1,
                bits: 64,
                range: depth,
                pixels: bytes,
            }],
        })
        .unwrap()
    }

    #[test]
    fn wide_input_orders_and_range_checks() {
        for chroma in [13, 15] {
            for depth in [10, 12] {
                let data = [33, 257, 512, 0, 56, 982, 47, 1023];
                let image = rgba(chroma, depth, &data);
                let gbr = collect(&image, &[10; 3], 3, ENCODE_COLOR).ok().unwrap();
                assert_eq!(
                    gbr.bytes,
                    [257u16, 982, 512, 47, 33, 56]
                        .map(u16::to_le_bytes)
                        .concat()
                );
                let a = collect(&image, &[10], 0, ENCODE_COLOR).ok().unwrap();
                assert_eq!(a.bytes, [0, 0, 255, 3]);
                assert!(collect(&image, &[0], 0, ENCODE_COLOR).is_err());
                let mut over = data;
                over[0] = 1 << depth;
                assert!(collect(&rgba(chroma, depth, &over), &[10; 3], 3, ENCODE_COLOR).is_err());
            }
        }
    }
}

#[cfg(test)]
mod operators;
