// SPDX-License-Identifier: LGPL-3.0-or-later
//! Native planes are assembled before parent transforms. In particular a
//! chroma filter must see samples on *both* sides of internal tile edges.
use super::progress::Progress;
use super::{
    DecodeError::Container,
    Grid, Invalid, Limit, Nclx, Orientation, Output, Result, Target, Unsupported,
    chroma::{self, Native},
    grid_format, with_tile,
};
use crate::rgba::OpaqueImage;
use crate::{PlanarImage, PlanarInfo, PlaneView, native::Timing, rgba, with_coded};
use heif_pixels::reserve_pixels;
use std::sync::{
    Mutex,
    atomic::{AtomicUsize, Ordering},
};

pub(crate) fn owned(
    data: &[u8],
    id: Option<u32>,
    threads: u32,
    timing: Option<&mut Timing>,
) -> Result<Output> {
    let image = match rgba::opaque_image(data, id, threads)? {
        OpaqueImage::Coded(item) if crate::transform::required(&item) => {
            crate::transform::standalone(data, item, threads, timing)?
        }
        OpaqueImage::Coded(item) => {
            return with_coded(item, threads, timing, |picture| picture.render(true))?;
        }
        OpaqueImage::Grid(grid) => assemble(&grid, threads, timing)?,
        OpaqueImage::Derived(d) => d.run(threads, timing)?,
        OpaqueImage::Overlay(d) => d.run(threads, timing)?,
    };
    Ok(Output {
        width: image.width,
        height: image.height,
        format: image.format,
        color: image.source_color,
        bytes: image.bytes,
    })
}

pub(crate) fn visit<T>(
    data: &[u8],
    threads: u32,
    timing: Option<&mut Timing>,
    f: impl FnOnce(PlaneView<'_>) -> T,
) -> Result<T> {
    let image = match rgba::opaque_image(data, None, threads)? {
        OpaqueImage::Coded(item) if crate::transform::required(&item) => {
            crate::transform::standalone(data, item, threads, timing)?
        }
        OpaqueImage::Coded(item) => {
            return with_coded(item, threads, timing, |picture| f(picture.view()));
        }
        OpaqueImage::Grid(grid) => assemble(&grid, threads, timing)?,
        OpaqueImage::Derived(d) => d.run(threads, timing)?,
        OpaqueImage::Overlay(d) => d.run(threads, timing)?,
    };
    Ok(f(Native::new(image).view()))
}

pub(super) fn coded(
    n: &heif_core::DerivedNode<'_>,
    process: bool,
    threads: u32,
    timing: Option<&mut Timing>,
    backend: crate::DecoderBackend,
    strict: bool,
) -> Result<PlanarImage> {
    let mut coded = n.item.coded_view();
    if strict || process && n.item.has_transform {
        coded.color = None;
    }
    if backend != crate::backend::DEFAULT {
        #[cfg(heif_alt)]
        return crate::backend::coded(&coded, threads, backend);
        #[cfg(not(heif_alt))]
        return Err(crate::DecodeError::BackendUnavailable(backend));
    }
    with_tile(&coded, threads, timing, |pic| -> Result<_> {
        let view = pic.view();
        if strict {
            super::validate_signal(view.source_color())?;
        }
        Ok(view.to_planar()?)
    })?
}

pub(crate) fn transform(
    mut image: PlanarImage,
    ops: &[Orientation],
    crop: Option<&[u8]>,
    index: usize,
    profile: Option<Nclx>,
) -> Result<PlanarImage> {
    let source = image.format.chroma_id();
    let mut rest = ops;
    if let Some(clap) = crop {
        let (before, after) = ops
            .split_at_checked(index)
            .ok_or(Invalid("grid transformation order"))?;
        image = chroma::orient(image, before)?;
        let (x, y, w, h) =
            heif_core::grid_crop(image.width, image.height, clap).map_err(Container)?;
        if (w, h) != (image.width, image.height) {
            image = image.crop(x, image.width - x - w, y, image.height - y - h)?;
        }
        rest = after;
    }
    image = chroma::orient(image, rest)?;
    if source != 3 && image.format.chroma_id() == 3 && !image.source_color.full_range {
        image = chroma::full_range(image)?;
    }
    image.source_color = heif_pixels::source_color(profile, image.source_color);
    Ok(image)
}

// Child transforms belong to the coded image, including its own clean
// aperture. Do not apply the parent's crop while decoding a full tile.
pub(crate) fn child(grid: &Grid<'_>, i: usize, timing: Option<&mut Timing>) -> Result<PlanarImage> {
    let item = grid.tiles.get(i).ok_or(Invalid("grid tile index"))?;
    if !item.has_transform {
        return Ok(with_tile(item, 1, timing, |pic| pic.view().to_planar())??);
    }
    let mut coded = item.coded_view();
    coded.color = None;
    let image = with_tile(&coded, 1, timing, |pic| pic.view().to_planar())??;
    transform(
        image,
        grid.tile_orientation(i),
        item.clean_aperture,
        grid.tile_crop_index(i),
        item.color,
    )
}

pub(super) fn tile(grid: &Grid<'_>, i: usize) -> Result<PlanarImage> {
    let image = child(grid, i, None)?;
    transform(image, &grid.orientation, None, 0, grid.color)
}

// Source and destination are tightly packed and little endian, including
// on hosts whose codec planes use native big-endian words.
pub(super) fn paste(
    canvas: &mut PlanarImage,
    tile: &PlanarImage,
    left: usize,
    top: usize,
) -> Result<()> {
    paste_region(canvas, tile, (left, top), (0, 0))
}

// The canvas and tile may have different origins in the stored grid.
// Copy the intersection without allocating a second, cropped tile.
pub(super) fn paste_region(
    canvas: &mut PlanarImage,
    tile: &PlanarImage,
    (left, top): (usize, usize),
    (skip_x, skip_y): (usize, usize),
) -> Result<()> {
    let fmt = canvas.format;
    if fmt != tile.format {
        return Err(Unsupported("mixed grid formats after tile transform"));
    }
    if canvas.source_color != tile.source_color {
        return Err(Unsupported("mixed grid color signals"));
    }
    let unit = fmt.bytes_per_sample();
    for p in 0..fmt.plane_count() {
        let (dx, dy) = if p == 0 {
            (1, 1)
        } else {
            (fmt.chroma_divisor(), fmt.chroma_divisor_y())
        };
        let (x, y) = (left / dx, top / dy);
        let (sx, sy) = (skip_x / dx, skip_y / dy);
        let (base, pitch, rows) = chroma::geometry(canvas, p);
        let (start, w, h) = chroma::geometry(tile, p);
        if x >= pitch || y >= rows || sx >= w || sy >= h {
            return Err(Invalid("grid tile origin"));
        }
        let len = (w - sx).min(pitch - x) * unit;
        for row in 0..(h - sy).min(rows - y) {
            let src = start + ((sy + row) * w + sx) * unit;
            let dst = base + ((y + row) * pitch + x) * unit;
            canvas.bytes[dst..dst + len].copy_from_slice(&tile.bytes[src..src + len]);
        }
    }
    Ok(())
}

pub(crate) fn assemble(
    grid: &Grid<'_>,
    threads: u32,
    timing: Option<&mut Timing>,
) -> Result<PlanarImage> {
    assemble_using(grid, threads, timing, |i, t| child(grid, i, t))
}

pub(crate) fn assemble_using(
    grid: &Grid<'_>,
    threads: u32,
    timing: Option<&mut Timing>,
    decode: impl Fn(usize, Option<&mut Timing>) -> Result<PlanarImage> + Sync,
) -> Result<PlanarImage> {
    assemble_with_progress(grid, threads, timing, Progress::Serial(None), None, decode)
}

pub(crate) fn assemble_with_progress(
    grid: &Grid<'_>,
    threads: u32,
    timing: Option<&mut Timing>,
    progress: Progress<'_>,
    libheif: Option<heif_pixels::ItemPlaneOptions>,
    decode: impl Fn(usize, Option<&mut Timing>) -> Result<PlanarImage> + Sync,
) -> Result<PlanarImage> {
    if grid.has_alpha {
        return Err(Unsupported("auxiliary alpha image"));
    }
    let (width, height) = (grid.width, grid.height);
    // Bound the pre-crop allocation independently of the displayed size.
    let raw = grid_format(grid)?;
    PlanarInfo::required_bytes(width, height, raw).ok_or(Limit)?;
    let (tw, th) = grid.tile_dimensions().map_err(Container)?;
    let largest = grid
        .tiles
        .iter()
        .map(|t| u64::from(t.width) * u64::from(t.height))
        .max()
        .unwrap_or(1)
        .max(1);
    // In the C API a grid copies native samples before applying the
    // canvas profile. Inherit the first contributing tile's signal in
    // dimg order, even if another worker finished first. Native Rust
    // callers continue to require an unambiguous, uniform colour space.
    let first_signal = Mutex::new(None::<(usize, Nclx)>);
    let mut first = assemble_tiles(
        (width, height),
        (grid.columns, grid.rows),
        (tw, th),
        (largest, threads),
        timing,
        progress,
        |i, t| {
            let mut tile = decode(i, t)?;
            if libheif.is_some() {
                let mut saved = first_signal.lock().map_err(|_| Invalid("grid signal"))?;
                if saved.is_none_or(|(j, _)| i < j) {
                    *saved = Some((i, tile.source_color));
                }
                // Only the label is normalized during the byte copy.
                // Conversion and chroma expansion have already taken place.
                tile.source_color = heif_pixels::ENCODE_COLOR;
            }
            Ok(tile)
        },
    )?;
    let mut profile = grid.color;
    if let Some(options) = libheif {
        let (_, signal) = first_signal
            .into_inner()
            .map_err(|_| Invalid("grid signal"))?
            .ok_or(Invalid("grid cancelled"))?;
        first.source_color = signal;
        if options.autocorrect && signal.full_range {
            if let Some(c) = &mut profile {
                c.full_range = true;
            }
        }
    }
    transform(
        first,
        &grid.orientation,
        grid.clean_aperture,
        grid.crop_index,
        profile,
    )
}

// Both one-level and recursive grids retain only one decoded child per
// worker. A child decoder receives its own timing sink on the serial path.
pub(super) fn assemble_tiles(
    (width, height): (u32, u32),
    (columns, rows): (u32, u32),
    (tw, th): (u32, u32),
    (largest, threads): (u64, u32),
    mut timing: Option<&mut Timing>,
    progress: Progress<'_>,
    decode: impl Fn(usize, Option<&mut Timing>) -> Result<PlanarImage> + Sync,
) -> Result<PlanarImage> {
    let mut progress = match progress {
        Progress::Shared(observed) => {
            return observed.assemble((width, height), (columns, rows), (tw, th), largest, |i| {
                decode(i, None)
            });
        }
        Progress::Serial(observer) => observer,
    };
    let count = (columns * rows) as usize;
    // The observer stays on the calling thread. libheif's serial grid
    // decoder finishes the tile for which it first sees cancellation.
    let cancelled = progress.as_mut().is_some_and(|f| f(0, count));
    let mut first = decode(0, timing.as_deref_mut())?;
    let mut cancel_next = progress.as_mut().is_some_and(|f| f(1, count));
    if cancelled {
        return Err(Invalid("grid cancelled"));
    }
    if (first.width, first.height) != (tw, th) {
        return Err(Invalid("transformed tile dimensions"));
    }
    let format = first.format;
    if (columns > 1 && tw as usize % format.chroma_divisor() != 0)
        || (rows > 1 && th as usize % format.chroma_divisor_y() != 0)
    {
        return Err(Unsupported("unaligned grid tiles"));
    }
    if count > 1 || (width, height) != (tw, th) {
        let len = PlanarInfo::required_bytes(width, height, format).ok_or(Limit)?;
        let mut bytes = reserve_pixels(len)?;
        bytes.resize(len, 0);
        let mut canvas = PlanarImage {
            width,
            height,
            format,
            source_color: first.source_color,
            bytes,
        };
        paste(&mut canvas, &first, 0, 0)?;
        drop(first);
        if let Some(observe) = progress {
            let cols = columns as usize;
            for i in 1..count {
                let tile = decode(i, timing.as_deref_mut())?;
                if (tile.width, tile.height) != (tw, th) {
                    return Err(Invalid("transformed tile dimensions"));
                }
                paste(
                    &mut canvas,
                    &tile,
                    i % cols * tw as usize,
                    i / cols * th as usize,
                )?;
                let cancelled = cancel_next;
                cancel_next = observe(i + 1, count);
                if cancelled {
                    return Err(Invalid("grid cancelled"));
                }
            }
            return Ok(canvas);
        }
        let canvas = Mutex::new(canvas);
        let next = AtomicUsize::new(1);
        let cols = columns as usize;
        let worker = |mut timer: Option<&mut Timing>| -> Result<()> {
            loop {
                let i = next.fetch_add(1, Ordering::Relaxed);
                if i >= count {
                    return Ok(());
                }
                let tile = decode(i, timer.as_deref_mut())?;
                if (tile.width, tile.height) != (tw, th) {
                    return Err(Invalid("transformed tile dimensions"));
                }
                let mut image = canvas.lock().map_err(|_| Invalid("grid worker"))?;
                paste(
                    &mut image,
                    &tile,
                    i % cols * tw as usize,
                    i / cols * th as usize,
                )?;
            }
        };
        let workers = (threads as usize)
            .min(count - 1)
            .min(((16 << 20) / largest).max(1) as usize);
        if workers <= 1 || timing.is_some() {
            worker(timing)?;
        } else {
            std::thread::scope(|scope| -> Result<()> {
                let mut handles = Vec::new();
                for _ in 1..workers {
                    handles.push(
                        std::thread::Builder::new()
                            .spawn_scoped(scope, || worker(None))
                            .map_err(|_| Limit)?,
                    );
                }
                worker(None)?;
                for h in handles {
                    h.join().map_err(|_| Invalid("grid worker"))??;
                }
                Ok(())
            })?;
        }
        first = canvas.into_inner().map_err(|_| Invalid("grid worker"))?;
    }
    Ok(first)
}

pub(crate) fn render(mut image: PlanarImage, target: Target<'_>) -> Result<Output> {
    let (width, height, format, color) =
        (image.width, image.height, image.format, image.source_color);
    // Vendor-specific grids must have been checked and reduced to Y8
    // before transformation. Never infer a scalar texture from RGB/YUV.
    if matches!(target, Target::Gain(_)) && format != crate::Format::I400 {
        return Err(Unsupported("transformed gain map must be monochrome 8-bit"));
    }
    if matches!(target, Target::Alpha | Target::Gain(_)) {
        image
            .bytes
            .truncate(width as usize * height as usize * format.bytes_per_sample());
        return Ok(Output {
            width,
            height,
            color,
            format,
            bytes: image.bytes,
        });
    }
    let native = Native::new(image);
    let view = native.view();
    let bytes = match target {
        Target::RgbGain if format.bit_depth() != 8 => return Err(Unsupported("gain map depth")),
        Target::Rgb | Target::RgbGain => {
            return Ok(heif_pixels::render_format(
                &native, width, height, color, false, format,
            )?);
        }
        Target::Wide(f) if cfg!(heif_av1) => view.to_avif_wide_rgb(f)?.bytes,
        Target::Wide(f) => view.to_wide_rgb(f)?.bytes,
        Target::WideAlpha(f) => view.to_wide_rgba_color(f)?.bytes,
        Target::Hdr(hdr) => hdr_rows(&native, hdr)?,
        Target::Alpha | Target::Gain(_) => unreachable!(),
    };
    Ok(Output {
        width,
        height,
        color,
        format,
        bytes,
    })
}

// Child operations and parent crop have already produced a display-space
// canvas. Feed bounded, chroma-aligned strips to the regular compositor so
// the gain map and premultiplied alpha use the same final coordinates.
fn hdr_rows(native: &Native, hdr: &dyn super::Compose) -> Result<Vec<u8>> {
    let view = native.view();
    let (width, height) = (view.width(), view.height());
    let (w, h) = (width as usize, height as usize);
    let format = view.format();
    let color = view.source_color();
    if format.bit_depth() != hdr.base_depth() || !matches!(format.bit_depth(), 8 | 10) {
        return Err(Unsupported("HDR base depth"));
    }
    hdr.check_dimensions(w, h)?;
    let target = Target::Hdr(hdr);
    let mut bytes = super::canvas_bytes(target, w * h * 6, !hdr.progressive())?;
    let stride = w * 3 * format.bytes_per_sample();
    let rows = ((64 * 1024) / stride).clamp(2, 32) & !1;
    for first in (0..h).step_by(rows) {
        let n = (h - first).min(rows);
        let strip = super::Strip {
            picture: native,
            first,
            width: w,
            format,
        };
        let rgb = if format.bit_depth() == 10 {
            PlaneView::new(&strip, width, n as u32, color, format)
                .to_wide_rgb(crate::WideFormat::RgbLe)?
                .bytes
        } else {
            heif_pixels::render_format(&strip, width, n as u32, color, false, format)?.bytes
        };
        #[cfg(all(heif_av1, feature = "bench"))]
        let _compose = crate::stages::compose();
        for (j, src) in rgb.chunks_exact(stride).enumerate() {
            let y = first + j;
            hdr.row(0, y, src, &mut bytes[6 * w * y..6 * w * (y + 1)], false);
        }
    }
    Ok(bytes)
}
