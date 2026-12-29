// SPDX-License-Identifier: LGPL-3.0-or-later
//! Pack I420 tiles into the RGB allocation. Expand only
//! after all decoders have closed, so the final RGB pages do not compete
//! with live decoder surfaces. Each band can be expanded independently.
use super::{Band, Format, Invalid, Limit, Nclx, Planes, Result};

pub(super) const ROWS: usize = 64;

// Two luma rows followed by their shared chroma fit in one RGB stride.
struct Pair<'a>(&'a [u8], usize);

impl Planes for Pair<'_> {
    fn row(&self, plane: usize, row: usize) -> &[u8] {
        let w = self.1;
        match plane {
            0 => &self.0[row * w..(row + 1) * w],
            1 => &self.0[2 * w..2 * w + w / 2],
            _ => &self.0[2 * w + w / 2..],
        }
    }
}

pub(super) fn store(
    bands: &[Band<'_>],
    width: usize,
    left: usize,
    w: usize,
    top: usize,
    tile_height: usize,
    src: &crate::PlaneView<'_>,
) -> Result<()> {
    debug_assert_eq!(top % ROWS, 0);
    for band in bands
        .iter()
        .skip(top / ROWS)
        .take(tile_height.div_ceil(ROWS))
    {
        let mut bytes = band.bytes.lock().map_err(|_| Invalid("grid worker"))?;
        let half = bytes.len() / 2;
        if left == 0 {
            populate(&mut bytes[..half]);
        }
        for (i, pair) in bytes[..half].chunks_exact_mut(width * 3).enumerate() {
            let y = band.top - top + 2 * i;
            for (offset, plane, row, n) in [
                (left, 0, y, w),
                (width + left, 0, y + 1, w),
                (2 * width + left / 2, 1, y / 2, w / 2),
                (2 * width + width / 2 + left / 2, 2, y / 2, w / 2),
            ] {
                let visible = src
                    .row(plane, row)
                    .and_then(|r| r.get(..n))
                    .ok_or(Invalid("staged tile row"))?;
                pair[offset..offset + n].copy_from_slice(visible);
            }
        }
    }
    Ok(())
}

// Batch the writable faults on large strips. Only complete pages of
// this half-band may be touched. Populating the entire canvas up front
// would make its final RGB pages compete with live decoder surfaces.
pub(super) fn populate(_half: &mut [u8]) {
    #[cfg(all(
        feature = "prefault",
        target_os = "linux",
        any(target_arch = "x86_64", target_arch = "aarch64")
    ))]
    if _half.len() >= 64 * 1024 {
        if let Some(pages) = super::complete_pages(_half) {
            unsafe extern "C" {
                fn madvise(
                    addr: *mut std::ffi::c_void,
                    length: usize,
                    advice: std::ffi::c_int,
                ) -> std::ffi::c_int;
            }
            const MADV_POPULATE_WRITE: i32 = 23;
            // SAFETY: complete pages lie in this worker's exclusive
            // band. Unsupported kernels simply fault on normal stores.
            unsafe {
                madvise(pages.as_mut_ptr().cast(), pages.len(), MADV_POPULATE_WRITE);
            }
        }
    }
}

fn expand_part(bytes: &mut [u8], width: usize, color: Nclx) -> Result<()> {
    let stride = 3 * width;
    for band in bytes.chunks_mut(ROWS * stride) {
        let half = band.len() / 2;
        populate(&mut band[half..]);
        for i in (0..band.len() / (2 * stride)).rev() {
            let offset = i * stride;
            // Expanding backwards means every destination except the first
            // pair lies beyond its source. The generic renderer handles the
            // overlapping pair and any unsupported SIMD or colour layout.
            #[cfg(any(
                target_arch = "x86_64",
                all(target_arch = "aarch64", target_endian = "little")
            ))]
            if i > 0 {
                let (src, dst) = band.split_at_mut(2 * offset);
                let pair = Pair(&src[offset..offset + stride], width);
                let view = crate::PlaneView::new(&pair, width as u32, 2, color, Format::I420);
                if view.try_write_rgb8_tile(dst, stride)? {
                    continue;
                }
            }
            let pair = Pair(&band[offset..offset + stride], width);
            let rgb =
                heif_pixels::render_format(&pair, width as u32, 2, color, false, Format::I420)?;
            band[2 * offset..2 * offset + 2 * stride].copy_from_slice(&rgb.bytes);
        }
    }
    Ok(())
}

pub(super) fn expand(bytes: &mut [u8], width: usize, color: Nclx, workers: usize) -> Result<()> {
    let band = ROWS * 3 * width;
    let chunk = bytes.len().div_ceil(band).div_ceil(workers) * band;
    if chunk >= bytes.len() {
        return expand_part(bytes, width, color);
    }
    std::thread::scope(|scope| {
        let (first, rest) = bytes.split_at_mut(chunk);
        let mut handles = Vec::new();
        for tail in rest.chunks_mut(chunk) {
            handles.push(
                std::thread::Builder::new()
                    .spawn_scoped(scope, move || expand_part(tail, width, color))
                    .map_err(|_| Limit)?,
            );
        }
        expand_part(first, width, color)?;
        for handle in handles {
            handle.join().map_err(|_| Invalid("grid worker"))??;
        }
        Ok(())
    })
}

#[cfg(all(test, feature = "encode"))]
mod tests {
    use super::super::{Grid, Target, planar, render_grid};
    use super::*;

    #[test]
    fn clipped_tiles_and_last_pair_match_full_planar_conversion() {
        // Two 512-square tiles, a partial SIMD vector at the right and only
        // one pair in the last band. The odd crop uses the unstaged path.
        let (w, h) = if cfg!(heif_av1) {
            (1018, 450)
        } else {
            (1018, 578)
        };
        let input: Vec<_> = (0..w * h)
            .flat_map(|i| [(i / w) as u8, (i % w) as u8, (i / 13) as u8])
            .collect();
        let file = crate::encode_grid(&input, w, h, crate::GridEncodeOptions::default()).unwrap();
        let mut grid = Grid::parse(&file).unwrap();
        for (width, full_range) in [(w, true), (w, false), (w - 1, true)] {
            grid.width = width;
            grid.color = Some(Nclx {
                primaries: 1,
                transfer: 13,
                matrix: 1,
                full_range,
            });
            let image = planar::assemble(&grid, 1, None).unwrap();
            assert_eq!(image.format, Format::I420);
            let reference = planar::render(image, Target::Rgb).unwrap();
            for jobs in [1, 2] {
                let actual = render_grid(&grid, jobs, None, Target::Rgb).unwrap();
                assert_eq!(actual.color, reference.color);
                assert_eq!(actual.bytes, reference.bytes);
            }
        }
    }
}
