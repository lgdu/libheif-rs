// SPDX-License-Identifier: LGPL-3.0-or-later
//! libsharpyuv's RGB to YCbCr 4:2:0 operator. Input and output strides
//! in this ABI are in bytes. Wide samples use native byte order.
use super::*;

#[repr(C)]
struct ColorSpace {
    kr: f32,
    kb: f32,
    depth: i32,
    range: i32,
}

type Matrix = [[i32; 4]; 3];

unsafe extern "C" {
    fn SharpYuvComputeConversionMatrix(space: *const ColorSpace, matrix: *mut Matrix);
    fn SharpYuvConvert(
        r: *const u8,
        g: *const u8,
        b: *const u8,
        step: i32,
        stride: i32,
        input_depth: i32,
        y: *mut u8,
        y_stride: i32,
        u: *mut u8,
        u_stride: i32,
        v: *mut u8,
        v_stride: i32,
        output_depth: i32,
        width: i32,
        height: i32,
        matrix: *const Matrix,
    ) -> i32;
}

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
    let (kr, kb) = match profile.matrix {
        1 => (0.2126, 0.0722),
        4 => (0.30, 0.11),
        2 | 5 | 6 => (0.299, 0.114),
        7 => (0.212, 0.087),
        9 => (0.2627, 0.0593),
        _ => return Err(Failure::Conversion.into()),
    };
    let (width, height) = (image.width, image.height);
    let (w, h) = (width as usize, height as usize);
    let format = format(1, output_depth)?;
    let size = PlanarInfo::required_bytes(width, height, format).ok_or(Failure::Limit)?;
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
                let dst = ((y * w + x) * 3 + c) * unit;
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
                rgb[dst..dst + 2].copy_from_slice(&value.to_ne_bytes());
            }
        }
    }
    let mut bytes = reserve_pixels(size).map_err(|_| ALLOCATION)?;
    bytes.resize(size, 0);
    let out = format.bytes_per_sample();
    let stride = w * out;
    let chroma = w.div_ceil(2) * out;
    let u = stride * h;
    let v = u + chroma * h.div_ceil(2);
    if v + chroma * h.div_ceil(2) != size
        || (out == 2 && !bytes.as_ptr().cast::<u16>().is_aligned())
        || (unit == 2 && !rgb.as_ptr().cast::<u16>().is_aligned())
    {
        return Err(Failure::Invalid.into());
    }
    let space = ColorSpace {
        kr,
        kb,
        depth: i32::from(output_depth),
        range: i32::from(!profile.full_range),
    };
    let mut matrix = [[0; 4]; 3];
    let src = rgb.as_ptr();
    let dst = bytes.as_mut_ptr();
    // SAFETY: the allocation cap bounds every signed C dimension and stride.
    // The three RGB views share a checked read-only buffer. Destination
    // ranges are disjoint, aligned, and cover exactly the required I420 size.
    let ok = unsafe {
        SharpYuvComputeConversionMatrix(&space, &mut matrix);
        SharpYuvConvert(
            src,
            src.add(unit),
            src.add(unit * 2),
            (unit * 3) as i32,
            (unit * 3 * w) as i32,
            depth,
            dst,
            stride as i32,
            dst.add(u),
            chroma as i32,
            dst.add(v),
            chroma as i32,
            space.depth,
            width as i32,
            height as i32,
            &matrix,
        )
    };
    if ok == 0 {
        return Err(Failure::Conversion.into());
    }
    if out == 2 && cfg!(target_endian = "big") {
        for v in bytes.chunks_exact_mut(2) {
            v.swap(0, 1);
        }
    }
    Ok(PlanarImage {
        width,
        height,
        format,
        source_color: profile,
        bytes,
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
