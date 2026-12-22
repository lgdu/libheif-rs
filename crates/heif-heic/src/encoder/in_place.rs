// SPDX-License-Identifier: LGPL-3.0-or-later
use super::{EncodeError, Format};

// Byte offsets within one packed frame. The caller checks the dimensions
// against MAX_PIXELS, so even three 16-bit planes fit in a 32-bit usize.
struct Layout {
    y_pitch: usize,
    y_rows: usize,
    uv_pitch: usize,
    uv_rows: usize,
    len: usize,
}

impl Layout {
    fn new(width: u32, height: u32, format: Format) -> Self {
        let (w, h) = (width as usize, height as usize);
        let bytes = format.bytes_per_sample();
        let y_pitch = w * bytes;
        let uv_pitch = w.div_ceil(format.chroma_divisor()) * bytes;
        let uv_rows = h.div_ceil(format.chroma_divisor_y());
        Self {
            y_pitch,
            y_rows: h,
            uv_pitch,
            uv_rows,
            len: y_pitch * h + (format.plane_count() - 1) * uv_pitch * uv_rows,
        }
    }
}

pub(super) fn capacity(w: u32, h: u32, format: Format) -> usize {
    Layout::new(w, h, format).len
}

pub(super) fn expand(
    data: &mut Vec<u8>,
    width: u32,
    height: u32,
    format: Format,
    padded: (u32, u32),
) -> Result<(), EncodeError> {
    use EncodeError::Invalid;
    let src = Layout::new(width, height, format);
    let dst = Layout::new(padded.0, padded.1, format);
    let bytes = format.bytes_per_sample();
    if data.len() != src.len
        || (format.bit_depth() == 10 && !heif_pixels::valid_ten(data))
        || (format.bit_depth() == 12 && !heif_pixels::valid_twelve(data))
    {
        return Err(Invalid("planar samples"));
    }
    if data.capacity() < dst.len {
        return Err(Invalid("planar input capacity"));
    }
    // Vec<u8> only promises byte alignment. Never pass a misaligned word
    // buffer to x265, even when using a custom allocator.
    if bytes == 2 && data.as_ptr().align_offset(2) != 0 {
        return Err(Invalid("planar input alignment"));
    }

    if src.len != dst.len {
        data.resize(dst.len, 0);
        // Every destination starts at or after its source. Moving the last
        // plane and last row first leaves all unread source bytes intact.
        let (mut from, mut to) = (src.len, dst.len);
        for plane in (0..format.plane_count()).rev() {
            let (pitch, rows, stride, lines) = if plane == 0 {
                (src.y_pitch, src.y_rows, dst.y_pitch, dst.y_rows)
            } else {
                (src.uv_pitch, src.uv_rows, dst.uv_pitch, dst.uv_rows)
            };
            from -= pitch * rows;
            to -= stride * lines;
            if pitch == stride {
                if from != to {
                    data.copy_within(from..from + pitch * rows, to);
                }
            } else {
                for row in (0..rows).rev() {
                    let start = from + row * pitch;
                    let target = to + row * stride;
                    data.copy_within(start..start + pitch, target);
                    let edge = target + pitch;
                    for x in (edge..target + stride).step_by(bytes) {
                        data.copy_within(edge - bytes..edge, x);
                    }
                }
            }
            let last = to + (rows - 1) * stride;
            for row in rows..lines {
                data.copy_within(last..last + stride, to + row * stride);
            }
        }
    }
    if cfg!(target_endian = "big") && bytes == 2 {
        for sample in data.chunks_exact_mut(2) {
            sample.swap(0, 1);
        }
    }
    Ok(())
}
