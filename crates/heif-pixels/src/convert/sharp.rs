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
/// Shared with the C encoder, which additionally accepts 16-bit input.
#[doc(hidden)]
pub fn sharp_gbr(
    gbr: &[u8],
    width: u32,
    height: u32,
    depth: u8,
    format: Format,
    profile: Nclx,
) -> Result<PlanarImage, PixelError> {
    if format.chroma_id() != 1 || !matches!(depth, 8 | 10 | 12 | 16) {
        return Err(PixelError::Layout);
    }
    let size = PlanarInfo::required_bytes(width, height, format).ok_or(PixelError::Limit)?;
    let (w, h) = (width as usize, height as usize);
    let unit = if depth == 8 { 1 } else { 2 };
    let plane = w * h * unit;
    if gbr.len() != 3 * plane
        || (depth == 10 || depth == 12)
            && gbr
                .chunks_exact(2)
                .any(|p| u16::from_le_bytes([p[0], p[1]]) >= 1u16 << depth)
    {
        return Err(PixelError::Layout);
    }
    let mut native = Vec::new();
    let rgb = if cfg!(target_endian = "big") && unit == 2 {
        native
            .try_reserve_exact(gbr.len())
            .map_err(|_| PixelError::Limit)?;
        for p in gbr.chunks_exact(2) {
            native.extend_from_slice(&[p[1], p[0]]);
        }
        &native[..]
    } else {
        gbr
    };
    let output_depth = format.bit_depth();
    let (kr, kb) = match profile.matrix {
        1 => (0.2126, 0.0722),
        4 => (0.30, 0.11),
        2 | 5 | 6 => (0.299, 0.114),
        7 => (0.212, 0.087),
        9 => (0.2627, 0.0593),
        _ => return Err(PixelError::UnsupportedMatrix),
    };
    let mut bytes = reserve_pixels(size)?;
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
        return Err(PixelError::Layout);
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
            src.add(2 * plane),
            src,
            src.add(plane),
            unit as i32,
            (unit * w) as i32,
            i32::from(depth),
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
        return Err(PixelError::Layout);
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
