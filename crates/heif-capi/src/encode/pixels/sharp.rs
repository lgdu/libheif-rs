// SPDX-License-Identifier: LGPL-3.0-or-later
//! libsharpyuv's RGB to YCbCr 4:2:0 operator. Input and output strides
//! in this ABI are in bytes. Normalize wide samples to little endian for heif-pixels.
use super::*;

pub(super) fn convert(
    image: &Image,
    profile: Nclx,
    output_depth: u8,
) -> Result<PlanarImage, Error> {
    image.check_conversion_layout()?;
    if image.colorspace != 1 {
        return Err(Failure::Conversion.into());
    }
    let packed = image.chroma >= 10;
    let depth = image
        .plane(if packed { 10 } else { 3 })
        .ok_or(Failure::Conversion)?
        .2;
    let unit = match depth {
        8 => 1,
        10 | 12 | 16 => 2,
        _ => return Err(Failure::Conversion.into()),
    };
    let (width, height) = (image.width, image.height);
    let (w, h) = (width as usize, height as usize);
    let format = format(1, output_depth)?;
    PlanarInfo::required_bytes(width, height, format).ok_or(Failure::Limit)?;
    let input_size = w
        .checked_mul(h)
        .and_then(|n| n.checked_mul(3 * unit))
        .filter(|n| *n != 0 && *n <= 256 << 20)
        .ok_or(Failure::Limit)?;
    let mut rgb = reserve_pixels(input_size).map_err(|_| ALLOCATION)?;
    rgb.resize(input_size, 0);
    let components = if packed {
        3 + (image.chroma & 1) as usize
    } else {
        1
    };
    // Normalize the component order, endianness and strides. Validate actual
    // samples on the way into this private buffer, before any gamma lookup.
    for c in 0..3 {
        let channel = if packed { 10 } else { c as i32 + 3 };
        let (data, stride, bits, _, _) = image.plane(channel).ok_or(Failure::Conversion)?;
        if bits != depth || !image.unsigned_channel(channel) || stride < w * unit * components {
            return Err(Failure::Conversion.into());
        }
        for y in 0..h {
            let src = y
                .checked_mul(stride)
                .and_then(|s| data.get(s..))
                .and_then(|s| s.get(..w * unit * components))
                .ok_or(Failure::Invalid)?;
            let start = if packed { c * unit } else { 0 };
            for (x, pixel) in src.chunks_exact(unit * components).enumerate() {
                let dst = (((c + 2) % 3) * w * h + y * w + x) * unit;
                if unit == 1 {
                    rgb[dst] = pixel[start];
                    continue;
                }
                let word = [pixel[start], pixel[start + 1]];
                let value = match image.chroma {
                    12 | 13 => u16::from_be_bytes(word),
                    14 | 15 => u16::from_le_bytes(word),
                    _ => u16::from_ne_bytes(word),
                };
                if u32::from(value) >= 1u32 << depth {
                    return Err(Failure::Invalid.into());
                }
                rgb[dst..dst + 2].copy_from_slice(&value.to_le_bytes());
            }
        }
    }
    heif_pixels::sharp_gbr(&rgb, width, height, depth as u8, format, profile).map_err(|e| match e {
        heif_pixels::PixelError::Limit => ALLOCATION,
        _ => Failure::Conversion.into(),
    })
}

pub(super) fn match_alpha(mask: PlanarImage, depth: u8) -> Result<PlanarImage, Error> {
    if mask.format.bit_depth() == depth {
        return Ok(mask);
    }
    let dest = format(0, depth)?;
    let mut bytes = reserve_pixels(
        PlanarInfo::required_bytes(mask.width, mask.height, dest).ok_or(Failure::Limit)?,
    )
    .map_err(|_| ALLOCATION)?;
    for sample in mask.bytes.chunks_exact(mask.format.bytes_per_sample()) {
        let value = u16::from_le_bytes([sample[0], sample.get(1).copied().unwrap_or(0)]);
        let code = mask.format.rescale_alpha(value, dest);
        bytes.extend_from_slice(&code.to_le_bytes()[..dest.bytes_per_sample()]);
    }
    Ok(PlanarImage {
        bytes,
        format: dest,
        ..mask
    })
}
