// SPDX-License-Identifier: LGPL-3.0-or-later
//! Decode independent tiles straight into the final RGB canvas.
//! Workers use short RGB strips or stage pairs of luma rows in the output.
use crate::{
    DecodeError::{self, Invalid, Limit, Unsupported},
    Format, MAX_PIXELS,
    hdr::Compose,
    native, with_tile,
};
use heif_core::{Grid, Nclx, Orientation, PrimaryItem};
use heif_pixels::{Output, Planes};
use std::sync::{
    Mutex,
    atomic::{AtomicUsize, Ordering},
};

mod access;
mod derived;
mod overlay;
pub use derived::DerivedDecoder;
pub use overlay::OverlayDecoder;
pub(crate) mod chroma;
pub(crate) mod planar;
pub(crate) mod progress;
pub use access::{GridDecoder, GridTiling};
mod rotate;
mod scalar;
mod stage;
#[cfg(not(heif_av1))]
pub(crate) mod still;
mod strict;
use rotate::Rotated420;
pub use strict::decode_strict_grid_rgb8;
pub(crate) use strict::validate_signal;

type Result<T> = std::result::Result<T, DecodeError>;

// Apply the transpose first, then flip axes in the final coordinate system.
#[derive(Default, Clone, Copy)]
pub(super) struct Transform {
    transpose: bool,
    flip_x: bool,
    flip_y: bool,
}

impl Transform {
    pub(super) fn new(ops: &[Orientation]) -> Self {
        let mut t = Self::default();
        for op in ops {
            match *op {
                Orientation::Rotate(n) => {
                    for _ in 0..n {
                        t.transpose = !t.transpose;
                        (t.flip_x, t.flip_y) = (t.flip_y, !t.flip_x);
                    }
                }
                Orientation::Mirror(0) => t.flip_y = !t.flip_y,
                Orientation::Mirror(_) => t.flip_x = !t.flip_x,
            }
        }
        t
    }

    pub(super) fn axes(self, x: usize, y: usize) -> (usize, usize) {
        if self.transpose { (y, x) } else { (x, y) }
    }

    // src starts at the left edge of a tile, at row 'top' within that tile.
    // 'band' spans just the tile's output rows. Aligned tile origins allow
    // nearest-neighbour chroma conversion before the geometric transform.
    pub(super) fn blit<const N: usize>(
        self,
        band: &mut [u8],
        stride: usize,
        left: usize,
        top: usize,
        src: &Output,
    ) {
        self.blit_pixels::<N>(
            band,
            stride,
            left,
            top,
            (src.width as usize, src.height as usize),
            &src.bytes,
        );
    }

    pub(super) fn blit_pixels<const N: usize>(
        self,
        band: &mut [u8],
        stride: usize,
        left: usize,
        top: usize,
        (w, h): (usize, usize),
        bytes: &[u8],
    ) {
        let (x, y) = if self.transpose {
            (left + top, 0)
        } else {
            (left, top)
        };
        let (width, height) = self.axes(w, h);
        let x = if self.flip_x {
            stride / N - x - width
        } else {
            x
        };
        let y = if self.flip_y {
            band.len() / stride - y - height
        } else {
            y
        };
        for row in 0..height {
            let dy = if self.flip_y { height - row - 1 } else { row };
            let start = (y + dy) * stride + x * N;
            let dst = &mut band[start..start + N * width];
            if self.transpose {
                // Known strip heights let the compiler combine the
                // individual RGB triples into contiguous writes.
                match h {
                    16 => transpose_column::<N, 16>(bytes, dst, w, row, self.flip_x),
                    32 => transpose_column::<N, 32>(bytes, dst, w, row, self.flip_x),
                    _ => transpose_column::<N, 0>(bytes, dst, w, row, self.flip_x),
                }
            } else {
                let source = &bytes[row * w * N..(row + 1) * w * N];
                if self.flip_x {
                    for (out, pixel) in dst.chunks_exact_mut(N).zip(source.rchunks_exact(N)) {
                        out.copy_from_slice(pixel);
                    }
                } else {
                    dst.copy_from_slice(source);
                }
            }
        }
    }
}

// H = 0 handles short strips, including the clipped bottom edge.
#[inline(always)]
fn transpose_column<const N: usize, const H: usize>(
    src: &[u8],
    dst: &mut [u8],
    width: usize,
    x: usize,
    reverse: bool,
) {
    let height = if H == 0 { dst.len() / N } else { H };
    let dst = &mut dst[..height * N];
    for i in 0..height {
        let y = if reverse { height - i - 1 } else { i };
        let offset = (y * width + x) * N;
        dst[N * i..N * i + N].copy_from_slice(&src[offset..offset + N]);
    }
}

// A window on the live, validated decoder picture. The first row of every
// strip is chroma-aligned and only the final strip can end on a partial pair.
struct Strip<'a, P> {
    picture: &'a P,
    first: usize,
    width: usize,
    format: Format,
}

impl<P: Planes> Planes for Strip<'_, P> {
    fn row(&self, plane: usize, row: usize) -> &[u8] {
        let (sx, sy) = if plane == 0 {
            (1, 1)
        } else {
            (self.format.chroma_divisor(), self.format.chroma_divisor_y())
        };
        let len = self.width.div_ceil(sx) * self.format.bytes_per_sample();
        &self.picture.row(plane, self.first / sy + row)[..len]
    }
}

#[derive(Clone, Copy)]
pub(super) enum Luma {
    Mono,
    Samsung,
    Vivid(heif_core::VividLayout),
}

// Check only the visible rectangle. A coded edge tile can extend past
// the displayed gain image, and decoder strides may include padding.
pub(super) fn check_neutral(
    view: &crate::PlaneView<'_>,
    w: usize,
    h: usize,
    tolerance: u8,
) -> Result<()> {
    check_neutral_region(view, (0, 0, w, h), tolerance)
}

fn check_neutral_region(
    view: &crate::PlaneView<'_>,
    (left, top, w, h): (usize, usize, usize, usize),
    tolerance: u8,
) -> Result<()> {
    if view.format() != Format::I420 {
        return Err(Unsupported("expected 8-bit 4:2:0 gain map"));
    }
    // The first visible sample can share a chroma value with a sample
    // outside the crop. Round the origin down and the far edge up.
    let right = (left + w).div_ceil(2);
    let bottom = (top + h).div_ceil(2);
    for c in 1..=2 {
        for y in top / 2..bottom {
            let row = view
                .row(c, y)
                .and_then(|r| r.get(left / 2..right))
                .ok_or(Invalid("gain chroma extent"))?;
            if row.iter().any(|v| v.abs_diff(128) > tolerance) {
                return Err(Unsupported("non-neutral gain chroma"));
            }
        }
    }
    Ok(())
}

#[derive(Clone, Copy)]
pub(super) enum Target<'a> {
    Rgb,
    Gain(Luma),
    Alpha,
    RgbGain,
    Wide(crate::WideFormat),
    WideAlpha(crate::WideFormat),
    Hdr(&'a dyn Compose),
}

struct Band<'a> {
    top: usize,
    bytes: Mutex<&'a mut [u8]>,
}

const HDR_STRIPE: usize = 16;

// Short HDR grids touch the entire height of the RGB16 canvas early.
// Target 3 Mi pixels of live decoder surfaces (4.5 MiB of I420) across
// the workers. A freed decoder can stay resident in its worker's arena,
// so apply the limit before launching workers, not only on the last tiles.
// Permit at most one extra wave per three waves to bound lost parallelism.
fn stripe_workers(jobs: usize, limit: usize, tile_pixels: usize) -> usize {
    const SURFACE_PIXELS: usize = 3 * 1024 * 1024;
    let waves = jobs.div_ceil(limit);
    let floor = jobs.div_ceil(waves + waves / 3);
    let active = (SURFACE_PIXELS / tile_pixels).clamp(floor, limit);
    // Use the fewest workers that still give the desired wave count.
    jobs.div_ceil(jobs.div_ceil(active))
}

// A fresh thread, decoder surface and allocator arena for each small AV1
// tile can cost more than blending the tile. Budget sub-megapixel work by
// output area. Small 2-D HDR canvases also benefit from completing entire
// tile rows before starting another column in a live band.
#[cfg(heif_av1)]
fn layer_workers(limit: usize, pixels: usize, bands: usize, hdr: bool) -> usize {
    let workers = limit.min(pixels.div_ceil(128 * 1024));
    if hdr && pixels <= 2 * 1024 * 1024 {
        workers.min(bands.max(2))
    } else {
        workers
    }
}

struct Canvas<'a> {
    codec_threads: u32,
    striped: bool,
    target: Target<'a>,
    layout: Transform,
    stride: usize,
    bands: Vec<Band<'a>>,
    color: Option<Nclx>,
    strict: Option<strict::Signals>,
    width: usize,
    height: usize,
}

impl Canvas<'_> {
    fn tile(
        &self,
        item: &PrimaryItem<'_>,
        column: usize,
        row: usize,
        timer: Option<&mut native::Timing>,
    ) -> Result<Nclx> {
        let x = column * item.width as usize;
        let y = row * item.height as usize;
        let w = (item.width as usize).min(self.width - x);
        let h = (item.height as usize).min(self.height - y);
        let (left, band) = if self.layout.transpose {
            (y, column)
        } else {
            (x, row)
        };
        let raw = self.strict.as_ref().map(|_| strict::coded(item));
        let packet = raw.as_ref().unwrap_or(item);
        with_tile(packet, self.codec_threads, timer, |picture| {
            let format = picture.view().format();
            if let Target::Gain(Luma::Vivid(layout)) = self.target {
                if format == Format::I420 {
                    let tolerance = u8::from(layout == heif_core::VividLayout::MatchingCurve);
                    check_neutral(&picture.view(), w, h, tolerance)?;
                }
            }
            let color = self.tile_color(item, picture.view().source_color())?;
            if self.layout.transpose
                && matches!(self.target, Target::Alpha | Target::Gain(_))
                && format.bit_depth() == 8
            {
                if let Ok(mut out) = self.bands[band].bytes.try_lock() {
                    #[cfg(all(not(heif_av1), feature = "bench"))]
                    let begin = crate::stages::start();
                    rotate::transpose_plane(
                        &mut out,
                        self.stride,
                        left,
                        h,
                        self.layout.flip_x,
                        self.layout.flip_y,
                        |r| picture.row(0, r),
                    );
                    #[cfg(all(not(heif_av1), feature = "bench"))]
                    crate::stages::rgb(begin, true);
                    return Ok(color);
                }
            }
            // Write complete destination rows while the transposed tile
            // owns its band. A busy band still uses the strip path below.
            #[cfg(any(
                target_arch = "x86_64",
                all(target_arch = "aarch64", target_endian = "little")
            ))]
            if self.layout.transpose
                && matches!(self.target, Target::Rgb | Target::RgbGain)
                && format == Format::I420
                && color.full_range
                && (64..=4096).contains(&h)
                && w % 2 == 0
                && h % 2 == 0
            {
                if let Ok(mut out) = self.bands[band].bytes.try_lock() {
                    #[cfg(all(not(heif_av1), feature = "bench"))]
                    let begin = crate::stages::start();
                    if rotate::write_rgb_band(
                        picture,
                        (w, h),
                        self.layout,
                        color,
                        &mut out,
                        self.stride,
                        left,
                    )? {
                        #[cfg(all(not(heif_av1), feature = "bench"))]
                        crate::stages::rgb(begin, true);
                        return Ok(color);
                    }
                }
            }
            // Write an unrotated tile straight from the live planes. If a
            // neighbour owns this band, convert outside the lock in strips
            // instead of waiting for it to finish. HDR needs the in-between
            // RGB strip for blending and can have shorter, shared bands.
            if !matches!(self.target, Target::Hdr(_))
                && !self.layout.transpose
                && !self.layout.flip_x
                && !self.layout.flip_y
            {
                if let Ok(mut out) = self.bands[band].bytes.try_lock() {
                    let tile = Strip {
                        picture,
                        first: 0,
                        width: w,
                        format,
                    };
                    let view = crate::PlaneView::new(&tile, w as u32, h as u32, color, format);
                    #[cfg(all(not(heif_av1), feature = "bench"))]
                    let begin = crate::stages::start();
                    let written = match self.target {
                        Target::Wide(f) | Target::WideAlpha(f) => {
                            view.write_wide_tile(
                                f,
                                &mut out[left * f.bytes_per_pixel()..],
                                self.stride,
                                matches!(self.target, Target::WideAlpha(_)),
                            )?;
                            true
                        }
                        Target::Alpha | Target::Gain(_)
                            if cfg!(target_endian = "little") || format.bit_depth() == 8 =>
                        {
                            let step = format.bytes_per_sample();
                            for (i, dst) in out[left * step..]
                                .chunks_mut(self.stride)
                                .take(h)
                                .enumerate()
                            {
                                let src = view.row(0, i).ok_or(Invalid("grid plane"))?;
                                dst[..w * step].copy_from_slice(src);
                            }
                            true
                        }
                        #[cfg(any(
                            target_arch = "x86_64",
                            all(target_arch = "aarch64", target_endian = "little")
                        ))]
                        Target::Rgb | Target::RgbGain => {
                            view.try_write_rgb8_tile(&mut out[left * 3..], self.stride)?
                        }
                        _ => false,
                    };
                    if written {
                        #[cfg(all(not(heif_av1), feature = "bench"))]
                        crate::stages::rgb(begin, true);
                        return Ok(color);
                    }
                }
            }
            let wide = match self.target {
                Target::Wide(f) | Target::WideAlpha(f) => Some(f),
                Target::Hdr(_) if format.bit_depth() == 10 => Some(crate::WideFormat::RgbLe),
                _ => None,
            };
            let hdr_columns = self.layout.transpose && matches!(self.target, Target::Hdr(_));
            let rgb_columns =
                self.layout.transpose && matches!(self.target, Target::Rgb | Target::RgbGain);
            // Every 8x8 chroma block corresponds to a full 16x16 luma
            // block. Bound the packed scratch to 384 KiB on this path.
            let planar =
                (hdr_columns || rgb_columns) && format == Format::I420 && w % 16 == 0 && w <= 8192;
            let rows = if planar && rgb_columns {
                (64 * 1024 / w).clamp(16, 128) & !15
            } else if planar {
                (384 * 1024 / (w * 3)).min(256) & !15
            } else if self.layout.transpose {
                let capacity = if hdr_columns {
                    (192 * 1024, 64)
                } else {
                    (32 * 1024, 32)
                };
                1 << (capacity.0 / (w * 3)).clamp(2, capacity.1).ilog2()
            } else if self.striped {
                // Fill a stripe using equal chroma-aligned strips. At a
                // width of 1024 this renders 8+8 rows instead of 10+6.
                let max_rows = (32 * 1024 / (w * 3)).clamp(2, HDR_STRIPE);
                1 << max_rows.ilog2()
            } else {
                (32 * 1024 / (w * 3)).clamp(2, 32) & !1
            };
            let mut first = 0;
            let mut planes = Rotated420::default();
            while first < h {
                let mut remaining = (h - first).min(rows);
                // Short HDR grids have fewer tile rows than workers.
                // Keep the blend lock local to this output stripe, even
                // when a conversion strip would straddle two stripes.
                let (band_index, local_y) = if self.striped {
                    let y = y + first;
                    let dy = y % HDR_STRIPE;
                    remaining = remaining.min(HDR_STRIPE - dy);
                    (y / HDR_STRIPE, dy)
                } else {
                    (band, first)
                };
                // Keep partial blocks on the original RGB column path.
                let rotated = planar && remaining >= 16;
                let sh = if rotated { remaining & !15 } else { remaining };
                let strip = Strip {
                    picture,
                    first,
                    width: w,
                    format,
                };
                let planar_output = matches!(self.target, Target::Alpha | Target::Gain(_));
                #[cfg(all(not(heif_av1), feature = "bench"))]
                let begin = crate::stages::start();
                // The transposed strip spans exactly one destination band.
                // Reverse both axes while unpacking 8×8 blocks so a direct
                // RGB writer can advance contiguously across each row.
                let mut destination = (self.layout, left, first);
                let rgb = if let Some(layout) = wide {
                    let view = crate::PlaneView::new(&strip, w as u32, sh as u32, color, format);
                    let image = if matches!(self.target, Target::WideAlpha(_)) {
                        view.to_wide_rgba_color(layout)?
                    } else {
                        view.to_wide_rgb(layout)?
                    };
                    Output {
                        width: image.width,
                        height: image.height,
                        bytes: image.bytes,
                        color,
                        format,
                    }
                } else if rotated {
                    planes.load(
                        &strip,
                        w,
                        sh,
                        self.layout.flip_x,
                        rgb_columns && self.layout.flip_y,
                    )?;
                    if rgb_columns {
                        let x = if self.layout.flip_x {
                            self.stride / 3 - left - first - sh
                        } else {
                            left + first
                        };
                        #[cfg(any(
                            target_arch = "x86_64",
                            all(target_arch = "aarch64", target_endian = "little")
                        ))]
                        if let Ok(mut out) = self.bands[band_index].bytes.try_lock() {
                            let view =
                                crate::PlaneView::new(&planes, sh as u32, w as u32, color, format);
                            if view.try_write_rgb8_tile(&mut out[x * 3..], self.stride)? {
                                #[cfg(all(not(heif_av1), feature = "bench"))]
                                crate::stages::rgb(begin, first == 0);
                                first += sh;
                                continue;
                            }
                        }
                        // A neighbouring tile owns the band or direct writes
                        // are unsupported. Convert outside the critical section.
                        destination = (Transform::default(), x, 0);
                    }
                    heif_pixels::render_format(&planes, sh as u32, w as u32, color, false, format)?
                } else {
                    heif_pixels::render_format(
                        &strip,
                        w as u32,
                        sh as u32,
                        color,
                        planar_output,
                        // Scalar gain and coverage read plane zero, even
                        // for a tile shared with the colour grid.
                        if planar_output {
                            match format.bit_depth() {
                                10 => Format::I400p10,
                                12 => Format::I400p12,
                                _ => Format::I400,
                            }
                        } else {
                            format
                        },
                    )?
                };
                #[cfg(all(not(heif_av1), feature = "bench"))]
                crate::stages::rgb(begin, false);
                #[cfg(all(not(heif_av1), feature = "bench"))]
                let copy = crate::stages::start();
                let band = &self.bands[band_index];
                let mut out = band.bytes.lock().map_err(|_| Invalid("grid worker"))?;
                match self.target {
                    Target::Rgb | Target::RgbGain => {
                        let (layout, x, y) = destination;
                        layout.blit::<3>(&mut out, self.stride, x, y, &rgb)
                    }
                    Target::Wide(f) | Target::WideAlpha(f) => {
                        if f.bytes_per_pixel() == 6 {
                            self.layout
                                .blit::<6>(&mut out, self.stride, left, first, &rgb)
                        } else {
                            self.layout
                                .blit::<8>(&mut out, self.stride, left, first, &rgb)
                        }
                    }
                    Target::Alpha if format.bit_depth() > 8 => {
                        self.layout
                            .blit::<2>(&mut out, self.stride, left, first, &rgb)
                    }
                    Target::Alpha | Target::Gain(_) => {
                        self.layout
                            .blit::<1>(&mut out, self.stride, left, first, &rgb)
                    }
                    Target::Hdr(hdr) => {
                        #[cfg(all(heif_av1, feature = "bench"))]
                        let _compose = crate::stages::compose();
                        // Compose in display coordinates, using the entire
                        // oriented gain map even across tile boundaries.
                        let (mut x, mut y) = if self.layout.transpose {
                            (left + first, 0)
                        } else {
                            (left, local_y)
                        };
                        let (width, height) = self.layout.axes(w, sh);
                        if self.layout.flip_x {
                            x = self.stride / 6 - x - width;
                        }
                        if self.layout.flip_y {
                            y = out.len() / self.stride - y - height;
                        }
                        let step = if wide.is_some() { 6 } else { 3 };
                        let mut buf = [0; 64 * 6];
                        for j in 0..height {
                            let dy = y + if self.layout.flip_y {
                                height - 1 - j
                            } else {
                                j
                            };
                            let offset = dy * self.stride + 6 * x;
                            let dst = &mut out[offset..offset + 6 * width];
                            if self.layout.transpose && !rotated {
                                // Fallback strips are at most 64 rows high.
                                let src = &mut buf[..sh * step];
                                if step == 6 {
                                    transpose_column::<6, 0>(
                                        &rgb.bytes,
                                        src,
                                        w,
                                        j,
                                        self.layout.flip_x,
                                    );
                                } else {
                                    match sh {
                                        64 => transpose_column::<3, 64>(
                                            &rgb.bytes,
                                            src,
                                            w,
                                            j,
                                            self.layout.flip_x,
                                        ),
                                        32 => transpose_column::<3, 32>(
                                            &rgb.bytes,
                                            src,
                                            w,
                                            j,
                                            self.layout.flip_x,
                                        ),
                                        _ => transpose_column::<3, 0>(
                                            &rgb.bytes,
                                            src,
                                            w,
                                            j,
                                            self.layout.flip_x,
                                        ),
                                    }
                                }
                                hdr.row(x, band.top + dy, src, dst, false);
                            } else {
                                let src = &rgb.bytes[j * width * step..(j + 1) * width * step];
                                hdr.row(x, band.top + dy, src, dst, self.layout.flip_x && !rotated);
                            }
                        }
                    }
                }
                #[cfg(all(not(heif_av1), feature = "bench"))]
                crate::stages::copy(copy);
                first += sh;
            }
            Ok(color)
        })?
    }
}

// Linux arm64 supports 4, 16 and 64 KiB pages. Never let the kernel
// round a discard up into a neighbouring band or allocator metadata.
#[cfg(all(
    feature = "prefault",
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64")
))]
pub(super) fn complete_pages(bytes: &mut [u8]) -> Option<&mut [u8]> {
    let range = heif_pixels::complete_page_range(bytes.as_ptr(), bytes.len())?;
    Some(&mut bytes[range])
}

// A large RGB image is written in its entirety, often by multiple
// workers. Allocate it zeroed so the system allocator can use demand-zero
// pages without a serial pass over hundreds of MiB. The hint is optional:
// normal writable pages work unchanged if THP is disabled or unavailable.
#[cfg(all(
    feature = "prefault",
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64")
))]
fn zeroed_canvas(len: usize, huge: bool) -> Result<Vec<u8>> {
    use std::alloc::{Layout, alloc_zeroed};
    use std::ffi::{c_int, c_void};
    unsafe extern "C" {
        fn madvise(addr: *mut c_void, length: usize, advice: c_int) -> c_int;
    }
    const MADV_HUGEPAGE: c_int = 14;
    let layout = Layout::array::<u8>(len).map_err(|_| Limit)?;
    if len == 0 {
        return Ok(Vec::new());
    }
    // SAFETY: nonzero layout checked above. The global allocator also
    // backs Vec, with identical u8 alignment and allocation size. A null
    // pointer is never handed to Vec and all len bytes are initialized.
    let mut bytes = unsafe {
        let ptr = alloc_zeroed(layout);
        if ptr.is_null() {
            return Err(Limit);
        }
        Vec::from_raw_parts(ptr, len, len)
    };
    if !huge {
        return Ok(bytes);
    }
    if let Some(pages) = complete_pages(&mut bytes) {
        // SAFETY: only complete pages inside the exclusive buffer are
        // advised. This hint changes neither bytes nor access permissions.
        unsafe {
            madvise(pages.as_mut_ptr().cast(), pages.len(), MADV_HUGEPAGE);
        }
    }
    Ok(bytes)
}

// Release physical pages as soon as all output spans using them have
// completed. The allocation stays intact. This is only a memory hint.
// Return the end of the last advised page, relative to this slice.
pub(super) fn discard_pages(_bytes: &mut [u8]) -> usize {
    #[cfg(all(
        feature = "prefault",
        target_os = "linux",
        any(target_arch = "x86_64", target_arch = "aarch64")
    ))]
    {
        use std::ffi::{c_int, c_void};
        unsafe extern "C" {
            fn madvise(addr: *mut c_void, length: usize, advice: c_int) -> c_int;
        }
        const MADV_DONTNEED: c_int = 4;
        if let Some(range) = heif_pixels::complete_page_range(_bytes.as_ptr(), _bytes.len()) {
            let pages = &mut _bytes[range.clone()];
            // SAFETY: these complete pages are exclusively borrowed
            // initialized u8 storage, never used for another pixel.
            // Only the private body is covered. Adjacent rows, live
            // allocation metadata and all other bands are excluded.
            unsafe {
                madvise(pages.as_mut_ptr().cast(), pages.len(), MADV_DONTNEED);
            }
            return range.end;
        }
    }
    0
}

fn canvas_bytes(_target: Target<'_>, len: usize, _huge: bool) -> Result<Vec<u8>> {
    // Avoid faulting in and then clearing the entire HEIC canvas on the
    // caller thread. The tile writers can populate demand-zero pages.
    #[cfg(all(
        not(heif_av1),
        feature = "prefault",
        target_os = "linux",
        target_arch = "x86_64"
    ))]
    if matches!(_target, Target::Rgb) && len >= 1024 * 1024 {
        return zeroed_canvas(len, _huge && len >= 16 * 1024 * 1024);
    }
    #[cfg(all(
        feature = "prefault",
        target_os = "linux",
        any(target_arch = "x86_64", target_arch = "aarch64")
    ))]
    if matches!(_target, Target::Hdr(_)) {
        // Progressive AVIF composition can release gain rows as the
        // destination is first written, even on sub-16 MiB frames.
        if len >= 16 * 1024 * 1024 {
            return zeroed_canvas(len, _huge);
        }
        if cfg!(heif_av1)
            && len >= 256 * 1024
            && matches!(_target, Target::Hdr(h) if h.progressive())
        {
            return zeroed_canvas(len, false);
        }
    }
    let mut bytes = heif_pixels::reserve_pixels(len)?;
    bytes.resize(len, 0);
    Ok(bytes)
}

fn compatible(expected: &mut Option<Nclx>, value: Nclx) -> Result<()> {
    if *expected.get_or_insert(value) != value {
        return Err(Unsupported("mixed grid color signals"));
    }
    Ok(())
}

pub(super) fn decode(
    grid: Grid<'_>,
    threads: u32,
    timing: Option<&mut native::Timing>,
) -> Result<Output> {
    render(grid, threads, timing, Target::Rgb)
}

fn tile_format(item: &PrimaryItem<'_>) -> Result<Format> {
    if item.has_transform {
        crate::tile_format(&item.coded_view())
    } else {
        crate::tile_format(item)
    }
}

/// Inspect the codec headers of an opaque grid's tiles. Returns the
/// common native sample format, rejecting mixed depths and sampling.
pub fn grid_format(grid: &Grid<'_>) -> Result<Format> {
    let mut expected = None;
    for tile in &grid.tiles {
        let format = tile_format(tile)?;
        if *expected.get_or_insert(format) != format {
            return Err(Unsupported("mixed grid formats"));
        }
    }
    let format = expected.ok_or(Invalid("empty grid"))?;
    check_depths(grid, format)?;
    Ok(format)
}

fn check_depths(grid: &Grid<'_>, format: Format) -> Result<()> {
    if grid.pixel_depths.is_some_and(|depths| {
        depths.len() != format.plane_count() || depths.iter().any(|&d| d != format.bit_depth())
    }) {
        return Err(Invalid("grid pixel depth"));
    }
    Ok(())
}

pub(super) fn render(
    grid: Grid<'_>,
    threads: u32,
    timing: Option<&mut native::Timing>,
    target: Target<'_>,
) -> Result<Output> {
    render_grid(&grid, threads, timing, target)
}

// For a medium-sized single 4:4:4 base the three live planes can be as
// large as the final RGB16 raster. Render from our owned backing after
// close, releasing a band of the source on each pass. Access neither
// decoder-owned pages nor pages containing an adjacent live band.
#[cfg(heif_av1)]
fn render_surface(
    grid: &Grid<'_>,
    mut picture: native::owned::Surface444,
    format: Format,
    hdr: &dyn Compose,
) -> Result<Output> {
    let (w, h) = (grid.width as usize, grid.height as usize);
    let color = heif_pixels::source_color(grid.color, picture.color);
    let mut bytes = crate::rgba::zeroed_storage(w * h * 6).ok_or(Limit)?;
    let step = 3 * format.bytes_per_sample();
    // Keep at most 32 KiB of intermediate RGB for ordinary widths.
    let rows = (32 * 1024 / (w * step)).clamp(1, 32);
    let mut words = if step == 6 {
        crate::rgba::zeroed_storage(w * step * rows).ok_or(Limit)?
    } else {
        Vec::new()
    };
    #[cfg(feature = "bench")]
    let _pixels = crate::stages::pixels();
    for first in (0..h).step_by(rows) {
        let n = rows.min(h - first);
        let strip = Strip {
            picture: &picture,
            first,
            width: w,
            format,
        };
        let packed;
        let rgb = if step == 6 {
            let view = crate::PlaneView::new(&strip, grid.width, n as u32, color, format);
            view.write_wide_rgb(crate::WideFormat::RgbLe, &mut words)?;
            &words[..n * w * step]
        } else {
            packed =
                heif_pixels::render_format(&strip, grid.width, n as u32, color, false, format)?;
            &packed.bytes[..]
        };
        picture.retire(first + n);
        #[cfg(feature = "bench")]
        let _compose = crate::stages::compose();
        for (j, src) in rgb.chunks_exact(w * step).enumerate() {
            let y = first + j;
            hdr.row(0, y, src, &mut bytes[y * w * 6..(y + 1) * w * 6], false);
        }
    }
    Ok(Output {
        width: grid.width,
        height: grid.height,
        bytes,
        color,
        format,
    })
}

fn render_grid(
    grid: &Grid<'_>,
    threads: u32,
    timing: Option<&mut native::Timing>,
    target: Target<'_>,
) -> Result<Output> {
    render_grid_checked(grid, threads, timing, target, None)
}

fn render_grid_checked(
    grid: &Grid<'_>,
    threads: u32,
    timing: Option<&mut native::Timing>,
    target: Target<'_>,
    strict: Option<strict::Signals>,
) -> Result<Output> {
    if grid.has_alpha {
        return Err(Unsupported("auxiliary alpha image"));
    }
    if grid.clean_aperture.is_some() || grid.tiles.iter().any(|t| t.has_transform) {
        if let Target::Gain(luma @ (Luma::Samsung | Luma::Vivid(_))) = target {
            if grid_format(grid)? == Format::I420 {
                return scalar::render(grid, threads, timing, luma);
            }
        }
        return planar::render(planar::assemble(grid, threads, timing)?, target);
    }
    let pixels = grid.width.checked_mul(grid.height).ok_or(Limit)?;
    if pixels == 0 || pixels > MAX_PIXELS {
        return Err(Limit);
    }
    let first = grid.tiles.first().ok_or(Invalid("empty grid"))?;
    let tile_pixels = first.width.checked_mul(first.height).ok_or(Limit)?;
    if tile_pixels == 0 || tile_pixels > MAX_PIXELS {
        return Err(Limit);
    }
    // The parser already checked dimg count, uniform tile geometry and
    // coverage. Validate the codec headers before allocating a large canvas.
    let format = grid_format(grid)?;
    // An odd subsampled axis can change chroma phase under orientation.
    // Compose against the same whole-frame chroma as the RGB reference,
    // including samples on opposite sides of an internal tile edge.
    if matches!(target, Target::Hdr(_) | Target::RgbGain)
        && chroma::needs_full_chroma(grid.width, grid.height, format, &grid.orientation)
    {
        return planar::render(planar::assemble(grid, threads, timing)?, target);
    }
    if (grid.columns > 1 && first.width as usize % format.chroma_divisor() != 0)
        || (grid.rows > 1 && first.height as usize % format.chroma_divisor_y() != 0)
    {
        return Err(Unsupported("unaligned grid tiles"));
    }
    let cols = grid.columns as usize;
    let layout = Transform::new(&grid.orientation);
    let (width, height) = layout.axes(grid.width as usize, grid.height as usize);
    let (_, band_height) = layout.axes(first.width as usize, first.height as usize);
    let bpp = match target {
        Target::Alpha => format.bytes_per_sample(),
        Target::RgbGain if format.bit_depth() != 8 => return Err(Unsupported("gain map depth")),
        Target::Rgb | Target::RgbGain => 3,
        Target::Gain(_) if format == Format::I400 => 1,
        Target::Gain(Luma::Samsung | Luma::Vivid(_)) if format == Format::I420 => 1,
        Target::Gain(_) => return Err(Unsupported("gain map must be monochrome 8-bit")),
        Target::Wide(f) | Target::WideAlpha(f) => f.bytes_per_pixel(),
        Target::Hdr(hdr) if format.bit_depth() != hdr.base_depth() => {
            return Err(Unsupported("HDR base depth"));
        }
        Target::Hdr(hdr) => {
            hdr.check_dimensions(width, height)?;
            6
        }
    };
    #[cfg(heif_av1)]
    let mut timing = timing;
    #[cfg(heif_av1)]
    if let Target::Hdr(hdr) = target {
        // These single-tile bases already use one decoder thread.
        // Preserve the ordinary parallel codec path on larger images.
        if cfg!(all(
            feature = "prefault",
            target_os = "linux",
            any(target_arch = "x86_64", target_arch = "aarch64")
        )) && grid.tiles.len() == 1
            && grid.orientation.is_empty()
            && (first.width, first.height) == (grid.width, grid.height)
            && tile_pixels < 1024 * 1024
            && matches!(format, Format::I444 | Format::I444p10)
        {
            if let Some(picture) = native::owned::hdr_surface(first, timing.as_deref_mut())? {
                return render_surface(grid, picture, format, hdr);
            }
        }
    }
    let stride = width * bpp;
    let progressive = matches!(target, Target::Hdr(hdr) if hdr.progressive());
    // Bound all jobs by the available tiles and 16 megapixels of live
    // decoder surfaces, with a minimum of one complete tile.
    let count = (threads as usize)
        .min(grid.tiles.len())
        .min(((16 << 20) / tile_pixels).max(1) as usize);
    #[cfg(heif_av1)]
    let count = {
        let bands = if layout.transpose {
            cols
        } else {
            grid.rows as usize
        };
        layer_workers(
            count,
            pixels as usize,
            bands,
            matches!(target, Target::Hdr(_)),
        )
    };
    // Keep whole-band ownership for oriented output and for compositors
    // that release consumed map rows. The first tile starts on an even
    // scanline and each stripe boundary is also chroma aligned.
    let striped = matches!(target, Target::Hdr(_))
        && !progressive
        && !layout.transpose
        && !layout.flip_y
        && height <= 8192
        && (grid.rows as usize) < count
        && grid.columns > 1
        && first.height % 2 == 0;
    let band_height = if striped { HDR_STRIPE } else { band_height };
    // A horizontal AV1 strip can fault in the whole RGB allocation
    // before the last decoder closes. The same happens with a few HEVC
    // rows processed concurrently. Keep HEVC direct writers for large
    // canvases and when the number of workers cannot cover all rows.
    let overlap = if cfg!(heif_av1) {
        grid.rows == 1
    } else {
        cfg!(target_arch = "x86_64")
            && threads > 1
            && grid.rows <= threads
            && first.height as usize % stage::ROWS == 0
            && pixels <= 4 * 1024 * 1024
    };
    let staged = overlap
        && matches!(target, Target::Rgb)
        && format == Format::I420
        && cols > 1
        && !layout.transpose
        && !layout.flip_x
        && !layout.flip_y
        && width % 2 == 0
        && height % 2 == 0
        && width <= 8192
        && height <= 8192
        && tile_pixels >= 256 * 1024;
    let band_height = if staged { stage::ROWS } else { band_height };
    // A large page spans many adjacent tile columns. If every band is
    // active simultaneously the first column can fault in the entire
    // output before the other columns have released any gain samples.
    let huge = !progressive || height.div_ceil(band_height) > count;
    let len = pixels as usize * bpp;
    let mut bytes = if staged {
        crate::rgba::zeroed_storage(len).ok_or(Limit)?
    } else {
        canvas_bytes(target, len, huge)?
    };
    // Split into disjoint output bands. Only writes into the same band
    // require serialization. Codec decoding never holds a band lock.
    let mut bands = Vec::new();
    let mut rest = bytes.as_mut_slice();
    while !rest.is_empty() {
        let n = rest.len().min(band_height.saturating_mul(stride));
        let (band, next) = if layout.flip_y {
            let (next, band) = rest.split_at_mut(rest.len() - n);
            (band, next)
        } else {
            rest.split_at_mut(n)
        };
        let top = if layout.flip_y {
            next.len() / stride
        } else {
            height - (band.len() + next.len()) / stride
        };
        bands.push(Band {
            top,
            bytes: Mutex::new(band),
        });
        rest = next;
    }
    let canvas = Canvas {
        // Only a single large coded AVIF has no inter-tile parallelism.
        codec_threads: if cfg!(heif_av1)
            && matches!(target, Target::Hdr(_))
            && grid.tiles.len() == 1
            && tile_pixels >= 1024 * 1024
        {
            threads
        } else {
            1
        },
        striped,
        target,
        layout,
        stride,
        bands,
        color: grid.color,
        strict,
        width: grid.width as usize,
        height: grid.height as usize,
    };
    let count = if striped {
        stripe_workers(grid.tiles.len(), count, tile_pixels as usize)
    } else {
        count
    };
    // Within each group of up to one tile row per worker, give direct writers
    // different bands first. Adjacent jobs in one band contend on its
    // try_lock and require a scratch strip instead of writing in place.
    let direct_rgb = cfg!(any(
        target_arch = "x86_64",
        all(target_arch = "aarch64", target_endian = "little")
    )) && matches!(target, Target::Rgb | Target::RgbGain)
        && format == Format::I420;
    let separate_bands = (direct_rgb
        || matches!(
            target,
            Target::Wide(_) | Target::WideAlpha(_) | Target::Alpha | Target::Gain(_)
        ))
        && !layout.flip_x
        && !layout.flip_y
        && !staged;
    let column_first =
        (separate_bands || matches!(target, Target::Hdr(_))) && !layout.transpose && count > 1;
    let next = AtomicUsize::new(count);
    let worker = |mut i: usize, mut timer: Option<&mut native::Timing>| -> Result<Nclx> {
        let mut info = None;
        #[cfg(heif_av1)]
        let mut surface = Vec::new();
        #[cfg(all(not(heif_av1), feature = "bench"))]
        let mut diagnostic = native::Timing::default();
        #[cfg(all(not(heif_av1), feature = "bench"))]
        let mut tiles = 0;

        while i < grid.tiles.len() {
            // Schedule distinct destination bands together. For unrotated
            // HDR the expensive blend would otherwise serialize one row.
            let slot = if column_first {
                let rows = grid.rows as usize;
                if progressive || separate_bands {
                    // Process only one group of output bands at a time.
                    // Completing all columns in a group allows the gain
                    // rows it used to be released before the next group.
                    let first = i / cols / count * count;
                    let within = i - first * cols;
                    let group = (rows - first).min(count);
                    (first + within % group) * cols + within / group
                } else {
                    (i % rows) * cols + i / rows
                }
            } else {
                i
            };
            let tile = &grid.tiles[slot];
            let timer = timer.as_deref_mut();
            #[cfg(all(not(heif_av1), feature = "bench"))]
            let timer = {
                tiles += 1;
                if crate::stages::active() {
                    Some(&mut diagnostic)
                } else {
                    timer
                }
            };

            let result = if staged {
                let left = (slot % cols) * tile.width as usize;
                let top = (slot / cols) * tile.height as usize;
                let w = (tile.width as usize).min(width - left);
                let store = |view: crate::PlaneView<'_>| -> Result<Nclx> {
                    let color = canvas.tile_color(tile, view.source_color())?;
                    #[cfg(all(not(heif_av1), feature = "bench"))]
                    let begin = crate::stages::start();
                    stage::store(
                        &canvas.bands,
                        width,
                        left,
                        w,
                        top,
                        tile.height as usize,
                        &view,
                    )?;
                    #[cfg(all(not(heif_av1), feature = "bench"))]
                    crate::stages::copy(begin);
                    Ok(color)
                };
                let raw = canvas.strict.as_ref().map(|_| strict::coded(tile));
                let tile = raw.as_ref().unwrap_or(tile);
                #[cfg(heif_av1)]
                let stored =
                    native::owned::tile(&mut surface, tile, timer, |picture| store(picture.view()));
                #[cfg(not(heif_av1))]
                let stored = with_tile(tile, 1, timer, |picture| store(picture.view()));
                stored??
            } else {
                canvas.tile(tile, slot % cols, slot / cols, timer)?
            };
            compatible(&mut info, result)?;
            i = next.fetch_add(1, Ordering::Relaxed);
        }
        #[cfg(all(not(heif_av1), feature = "bench"))]
        crate::stages::finish(diagnostic.ns, tiles);
        info.ok_or(Invalid("empty grid worker"))
    };
    let color = if count == 1 {
        worker(0, timing)?
    } else {
        if timing.is_some() {
            return Err(Unsupported("parallel grid core timing"));
        }
        std::thread::scope(|scope| {
            let mut handles = Vec::new();
            #[cfg(feature = "bench")]
            let profiling = crate::stages::active();
            for id in 1..count {
                handles.push(
                    std::thread::Builder::new()
                        .spawn_scoped(scope, move || {
                            #[cfg(feature = "bench")]
                            {
                                crate::stages::worker(profiling, || worker(id, None))
                            }
                            #[cfg(not(feature = "bench"))]
                            worker(id, None)
                        })
                        .map_err(|_| Limit)?,
                );
            }
            let mut info = Some(worker(0, None)?);
            for handle in handles {
                let result = handle.join().map_err(|_| Invalid("grid worker"))?;
                #[cfg(feature = "bench")]
                let result = {
                    crate::stages::join(result.1);
                    result.0
                };
                compatible(&mut info, result?)?;
            }
            info.ok_or(Invalid("empty grid"))
        })?
    };
    if staged {
        #[cfg(all(heif_av1, feature = "bench"))]
        let _pixels = crate::stages::pixels();
        #[cfg(all(not(heif_av1), feature = "bench"))]
        let begin = crate::stages::start();
        stage::expand(&mut bytes, width, color, count)?;
        #[cfg(all(not(heif_av1), feature = "bench"))]
        crate::stages::rgb(begin, false);
    }
    Ok(Output {
        width: width as u32,
        height: height as u32,
        bytes,
        color,
        format,
    })
}

#[cfg(test)]
mod tests {
    use super::stripe_workers;

    #[cfg(all(heif_av1, feature = "encode"))]
    #[test]
    fn owned_hdr_surface_keeps_unaligned_444_planes_and_last_partial_band() {
        use super::*;
        use crate::{EncodeMode, PlanarImage, encode_planar};

        struct CopyRgb(usize, u8);
        impl Compose for CopyRgb {
            fn size(&self) -> (usize, usize) {
                (self.0, 259)
            }
            fn base_depth(&self) -> u8 {
                self.1
            }
            fn row(&self, x: usize, y: usize, src: &[u8], dst: &mut [u8], flip: bool) {
                assert!(x == 0 && y < 259 && !flip);
                if self.1 == 10 {
                    dst.copy_from_slice(src);
                } else {
                    for (word, v) in dst.chunks_exact_mut(2).zip(src) {
                        word.fill(*v);
                    }
                }
            }
        }
        for (width, format) in [(131, Format::I444), (401, Format::I444p10)] {
            let compositor = CopyRgb(width, format.bit_depth());
            let image = PlanarImage {
                width: width as u32,
                height: 259,
                source_color: heif_pixels::ENCODE_COLOR,
                format,
                bytes: (0..3 * width * 259)
                    .flat_map(|i| {
                        let sample = ((i * 5 + i / 41) % (1 << format.bit_depth())) as u16;
                        sample
                            .to_le_bytes()
                            .into_iter()
                            .take(format.bytes_per_sample())
                    })
                    .collect(),
            };
            let file = encode_planar(&image, EncodeMode::Lossless).unwrap();
            let mut grid = heif_core::ImageIndex::parse(&file)
                .unwrap()
                .iso_primary_grid()
                .unwrap();
            let owned = native::owned::hdr_surface(&grid.tiles[0], None)
                .unwrap()
                .unwrap();
            let output = render_surface(&grid, owned, format, &compositor).unwrap();
            // An explicit identity orientation uses the ordinary renderer.
            grid.orientation.push(Orientation::Rotate(0));
            let reference = render(grid, 1, None, Target::Hdr(&compositor)).unwrap();
            assert_eq!(output.color, reference.color);
            assert_eq!(output.bytes.len(), reference.bytes.len());
            assert!(output.bytes == reference.bytes);
        }
    }

    #[cfg(heif_av1)]
    #[test]
    fn avoid_excess_decoder_surfaces_for_small_auxiliaries() {
        use super::layer_workers;
        let k = 1024;
        assert_eq!(layer_workers(4, 64 * k, 2, false), 1);
        assert_eq!(layer_workers(4, 192 * k, 2, true), 2);
        assert_eq!(layer_workers(4, 2 * k * k, 2, true), 2);
        assert_eq!(layer_workers(4, 4 * k * k, 2, true), 4);
        assert_eq!(layer_workers(4, 2 * k * k, 2, false), 4);
        assert_eq!(layer_workers(1, 2 * k * k, 2, true), 1);
    }

    #[test]
    fn short_grid_decoder_budget_respects_tile_size_and_wave_limit() {
        let large = 1024 * 1024;
        assert_eq!(stripe_workers(4, 4, large), 4);
        assert_eq!(stripe_workers(6, 4, large), 3);
        assert_eq!(stripe_workers(12, 4, large), 3);
        assert_eq!(stripe_workers(12, 4, 768 * 1024), 4);
        for jobs in 1usize..=128 {
            for limit in 1..=jobs.min(64) {
                for area in [1, large, large * 16] {
                    let n = stripe_workers(jobs, limit, area);
                    let waves = jobs.div_ceil(limit);
                    assert!((1..=limit).contains(&n));
                    assert!(jobs.div_ceil(n) <= waves + waves / 3);
                }
            }
        }
    }
}
