// SPDX-License-Identifier: LGPL-3.0-or-later
//! Pass borrowed C image planes to the shared SharpYUV adapter.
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
    w.checked_mul(h)
        .and_then(|n| n.checked_mul(3 * unit))
        .filter(|n| *n != 0 && *n <= 256 << 20)
        .ok_or(Failure::Limit)?;
    let step = if packed {
        (3 + (image.chroma & 1) as usize) * unit
    } else {
        unit
    };
    let mut channels: [&[u8]; 3] = [&[]; 3];
    let mut strides = [0; 3];
    for c in 0..3 {
        let channel = if packed { 10 } else { c as i32 + 3 };
        let (data, stride, bits, iw, ih) = image.plane(channel).ok_or(Failure::Conversion)?;
        if bits != depth
            || !image.unsigned_channel(channel)
            || stride < w * step
            || (iw, ih) != (width, height)
        {
            return Err(Failure::Conversion.into());
        }
        let start = if packed { c * unit } else { 0 };
        channels[c] = data.get(start..).ok_or(Failure::Invalid)?;
        strides[c] = stride;
    }
    heif_pixels::SharpRgb {
        channels,
        strides,
        step,
        depth: depth as u8,
        little_endian: match image.chroma {
            12 | 13 => false,
            14 | 15 => true,
            _ => cfg!(target_endian = "little"),
        },
    }
    .convert(width, height, format, profile)
    .map_err(|e| match e {
        heif_pixels::PixelError::Limit => ALLOCATION,
        heif_pixels::PixelError::Layout => Failure::Invalid.into(),
        _ => Failure::Conversion.into(),
    })
}

/// Alpha is coverage. Reduce 16-bit sources directly to the encoder depth
/// without allocating an intermediate 16-bit monochrome image.
pub(super) fn alpha(image: &Image, channel: i32, depth: u8) -> Result<PlanarImage, Error> {
    let (data, stride, bits, width, height) = image.plane(channel).ok_or(Failure::Conversion)?;
    if (width, height) != (image.width, image.height) || !image.unsigned_channel(channel) {
        return Err(Failure::Conversion.into());
    }
    let dest = format(0, depth)?;
    if bits == i32::from(depth) {
        return collect(image, &[channel], 0, ENCODE_COLOR);
    }
    let src = if bits == 16 {
        None
    } else {
        Some(format(
            0,
            bits.try_into().map_err(|_| Failure::Conversion)?,
        )?)
    };
    let unit = if bits == 8 { 1 } else { 2 };
    let step = if channel == 10 { 4 * unit } else { unit };
    let be = if channel == 10 {
        image.chroma == 13
    } else {
        cfg!(target_endian = "big")
    };
    let mut bytes =
        reserve_pixels(PlanarInfo::required_bytes(width, height, dest).ok_or(Failure::Limit)?)
            .map_err(|_| ALLOCATION)?;
    let row_len = width as usize * step;
    if stride < row_len {
        return Err(Failure::Invalid.into());
    }
    for y in 0..height as usize {
        let row = y
            .checked_mul(stride)
            .and_then(|i| data.get(i..))
            .and_then(|s| s.get(..row_len))
            .ok_or(Failure::Invalid)?;
        for pixel in row.chunks_exact(step) {
            let p = &pixel[step - unit..];
            let value = if unit == 1 {
                u16::from(p[0])
            } else if be {
                u16::from_be_bytes([p[0], p[1]])
            } else {
                u16::from_le_bytes([p[0], p[1]])
            };
            let code = match src {
                Some(src) => src.rescale_alpha(value, dest),
                None => value >> (16 - depth),
            };
            bytes.extend_from_slice(&code.to_le_bytes()[..dest.bytes_per_sample()]);
        }
    }
    Ok(PlanarImage {
        width,
        height,
        format: dest,
        source_color: ENCODE_COLOR,
        bytes,
    })
}
