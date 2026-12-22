// SPDX-License-Identifier: LGPL-3.0-or-later
use super::{EncodeError, Format};

#[cfg(test)]
mod tests;

// Scan a group in forward order just before moving it backwards. A group
// of 64 rows of 3841 16-bit samples occupies about 480 KiB.
const GROUP_ROWS: usize = 64;
const GROUP_THRESHOLD: usize = 8 * 1024 * 1024;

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

    fn plane(&self, index: usize) -> (usize, usize) {
        if index == 0 {
            (self.y_pitch, self.y_rows)
        } else {
            (self.uv_pitch, self.uv_rows)
        }
    }
}

// Every visible row still exists verbatim in the expanded buffer, including
// any invalid samples. Forward compaction cannot overwrite unread rows.
#[cold]
fn restore(data: &mut Vec<u8>, src: &Layout, dst: &Layout, planes: usize) {
    let (mut packed, mut expanded) = (0, 0);
    for plane in 0..planes {
        let (pitch, rows) = src.plane(plane);
        let (stride, lines) = dst.plane(plane);
        for row in 0..rows {
            let start = expanded + row * stride;
            data.copy_within(start..start + pitch, packed + row * pitch);
        }
        packed += pitch * rows;
        expanded += stride * lines;
    }
    data.truncate(src.len);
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
    let valid = |samples: &[u8]| match format.bit_depth() {
        10 => heif_pixels::valid_ten(samples),
        12 => heif_pixels::valid_twelve(samples),
        _ => true,
    };
    // Larger high-depth inputs otherwise require a separate full-frame
    // memory pass. Check upfront on layout errors to preserve error priority.
    let aligned = bytes == 1 || data.as_ptr().align_offset(2) == 0;
    let grouped = bytes == 2
        && src.len >= GROUP_THRESHOLD
        && src.len != dst.len
        && data.capacity() >= dst.len
        && aligned;
    if data.len() != src.len || (!grouped && !valid(data)) {
        return Err(Invalid("planar samples"));
    }
    if data.capacity() < dst.len {
        return Err(Invalid("planar input capacity"));
    }
    // Vec<u8> only promises byte alignment. Never pass a misaligned word
    // buffer to x265, even when using a custom allocator.
    if !aligned {
        return Err(Invalid("planar input alignment"));
    }

    if src.len != dst.len {
        let mut samples_valid = true;
        data.resize(dst.len, 0);
        // Every destination starts at or after its source. Moving the last
        // plane and last row first leaves all unread source bytes intact.
        let (mut from, mut to) = (src.len, dst.len);
        for plane in (0..format.plane_count()).rev() {
            let (pitch, rows) = src.plane(plane);
            let (stride, lines) = dst.plane(plane);
            from -= pitch * rows;
            to -= stride * lines;
            if pitch == stride {
                if grouped {
                    samples_valid &= valid(&data[from..from + pitch * rows]);
                }
                if from != to {
                    data.copy_within(from..from + pitch * rows, to);
                }
            } else {
                for row in (0..rows).rev() {
                    let start = from + row * pitch;
                    let target = to + row * stride;
                    // Validate the trailing partial group first, then each
                    // full group before overwriting any of its source bytes.
                    if grouped && (row + 1 == rows || (row + 1) % GROUP_ROWS == 0) {
                        let first = row / GROUP_ROWS * GROUP_ROWS;
                        samples_valid &= valid(&data[from + first * pitch..start + pitch]);
                    }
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
        if !samples_valid {
            restore(data, &src, &dst, format.plane_count());
            return Err(Invalid("planar samples"));
        }
    }
    if cfg!(target_endian = "big") && bytes == 2 {
        for sample in data.chunks_exact_mut(2) {
            sample.swap(0, 1);
        }
    }
    Ok(())
}
