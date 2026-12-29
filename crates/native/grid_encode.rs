// SPDX-License-Identifier: LGPL-3.0-or-later
//! Tiled still images and the worker scheduler shared with ISO gain maps.
use super::{
    AlphaOptions, EncodeError, EncodeMode, Format, Input, encode_input, storage_dimensions,
};
use EncodeError::{Invalid, Limit};
use std::sync::atomic::{AtomicUsize, Ordering};

#[path = "grid_encode/planar.rs"]
pub(crate) mod planar;
pub use planar::{
    encode_grid_planar, encode_grid_planar_with_alpha, encode_tiled_planar,
    encode_tiled_planar_with_alpha,
};

/// Settings for encoding a single-level, row-major image grid.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GridEncodeOptions {
    /// Encoded tile dimensions. Each axis must be even and at least 64.
    /// The right and bottom tiles are clipped at the visible canvas.
    pub tile_size: (u32, u32),
    /// Planar input keeps the original sampling and bit depth.
    /// For packed input, lossless encodes as identity GBR and lossy as YUV 4:2:0,
    /// except for AVIF grids with an odd canvas axis, which use 4:4:4
    /// throughout to comply with MIAF chroma alignment.
    pub color: EncodeMode,
    /// Monochrome coverage. Used only by inputs with alpha.
    pub alpha: EncodeMode,
    /// Total codec thread budget, from 1 to 64.
    pub threads: u32,
    /// From 1 to 4 simultaneous tile jobs, at most [Self::threads].
    /// Each active worker uses the budget divided by the number of
    /// active workers, rounded down, for colour and then alpha.
    pub tile_workers: u32,
}

impl Default for GridEncodeOptions {
    fn default() -> Self {
        Self {
            tile_size: (512, 512),
            color: EncodeMode::Lossy(90),
            alpha: EncodeMode::Lossless,
            threads: 1,
            tile_workers: 1,
        }
    }
}

/// Encode tightly packed RGB8 as a grid. Edge pixels repeat into any
/// unused tile area before compression. The descriptor preserves the
/// requested canvas size. A single tile still produces a grid.
/// Supports at most 256 rows, 256 columns and 999 tiles. See
/// [GridEncodeOptions::color] for sampling on odd-sized AVIF canvases.
pub fn encode_grid(
    rgb: &[u8],
    width: u32,
    height: u32,
    options: GridEncodeOptions,
) -> Result<Vec<u8>, EncodeError> {
    encode(rgb, width, height, options, None)
}

/// Encode tightly packed RGBA8 as colour and monochrome grids sharing the
/// same geometry. Set `premultiplied` only for samples already multiplied by
/// coverage. This records the association without changing input colours.
/// Supports up to 499 tiles per grid. Alpha is lossless by default.
/// Colour uses the same sampling rules as [encode_grid].
pub fn encode_grid_rgba(
    rgba: &[u8],
    width: u32,
    height: u32,
    premultiplied: bool,
    options: GridEncodeOptions,
) -> Result<Vec<u8>, EncodeError> {
    encode(rgba, width, height, options, Some(premultiplied))
}

pub(crate) type EncodedTile = (Vec<u8>, Option<Vec<u8>>);

pub(crate) fn layout(
    width: u32,
    height: u32,
    options: GridEncodeOptions,
    alpha: bool,
) -> Result<(u32, u32), EncodeError> {
    storage_dimensions(width, height)?;
    let (w, h) = options.tile_size;
    if w.min(h) < 64 || (w | h) & 1 != 0 {
        return Err(Invalid("grid tile size"));
    }
    storage_dimensions(w, h)?;
    if !(1..=64).contains(&options.threads)
        || !(1..=4).contains(&options.tile_workers)
        || options.tile_workers > options.threads
        || matches!(options.color, EncodeMode::Lossy(101..))
        || alpha && matches!(options.alpha, EncodeMode::Lossy(101..))
    {
        return Err(Invalid("grid encoder options"));
    }
    let cols = width.div_ceil(w);
    let rows = height.div_ceil(h);
    if cols > 256 || rows > 256 || (1 + cols * rows) * if alpha { 2 } else { 1 } > 1000 {
        return Err(Limit);
    }
    Ok((cols, rows))
}

// MIAF §7.3.11.4.2 requires both visible axes to be even for 4:2:0.
// All colour tiles must make the same decision, including interior tiles.
pub(super) fn requires_444((width, height): (u32, u32)) -> bool {
    cfg!(heif_av1) && (width | height) & 1 != 0
}

fn encode(
    pixels: &[u8],
    width: u32,
    height: u32,
    options: GridEncodeOptions,
    premultiplied: Option<bool>,
) -> Result<Vec<u8>, EncodeError> {
    let alpha = premultiplied.is_some();
    let (cols, rows) = layout(width, height, options, alpha)?;
    let (w, h) = options.tile_size;
    let channels = if alpha { 4 } else { 3 };
    let stride = width as usize * channels;
    if pixels.len() != stride * height as usize {
        return Err(Invalid("grid input length"));
    }
    let tiles = schedule(
        cols * rows,
        options.threads,
        options.tile_workers,
        |id, buf, threads| {
            let (x, y) = (id as u32 % cols * w, id as u32 / cols * h);
            let options = GridEncodeOptions {
                threads,
                tile_workers: 1,
                ..options
            };
            if width == w && height - y >= h {
                return encode_one(
                    &pixels[y as usize * stride..(y + h) as usize * stride],
                    options,
                    alpha,
                    (width, height),
                );
            }
            if !alpha
                && !requires_444((width, height))
                && matches!(options.color, EncodeMode::Lossy(_))
                && width - x >= w
                && height - y >= h
            {
                let start = y as usize * stride + x as usize * channels;
                let len = (h as usize - 1) * stride + w as usize * channels;
                let color = encode_input(
                    Input::RgbStrided(&pixels[start..start + len], stride),
                    w,
                    h,
                    options.color,
                    threads,
                    None,
                )?;
                return Ok((color, None));
            }
            pad_tile(buf, pixels, (width, height), (x, y), (w, h), alpha)?;
            encode_one(buf, options, alpha, (width, height))
        },
    )?;
    assemble(&tiles, (width, height), premultiplied)
}

// The caller has validated the raster, tile dimensions and origin.
pub(crate) fn pad_tile(
    buf: &mut Vec<u8>,
    pixels: &[u8],
    (width, height): (u32, u32),
    (x, y): (u32, u32),
    (w, h): (u32, u32),
    alpha: bool,
) -> Result<(), EncodeError> {
    let step = if alpha { 4 } else { 3 };
    buf.clear();
    buf.try_reserve_exact(w as usize * h as usize * step)
        .map_err(|_| Limit)?;
    append_rect(buf, pixels, (width, height), (x, y), (w, h), step);
    Ok(())
}

// Append one packed tile or a single native plane to the reserved buffer.
// One step spans a whole pixel for RGB(A) and a sample for a planar input.
pub(super) fn append_rect(
    buf: &mut Vec<u8>,
    pixels: &[u8],
    (width, height): (u32, u32),
    (x, y): (u32, u32),
    (w, h): (u32, u32),
    step: usize,
) {
    let stride = width as usize * step;
    let row = w as usize * step;
    let used = (width - x).min(w) as usize * step;
    let lines = (height - y).min(h) as usize;
    for i in 0..lines {
        let start = (y as usize + i) * stride + x as usize * step;
        let src = &pixels[start..start + used];
        buf.extend_from_slice(src);
        for _ in (used..row).step_by(step) {
            buf.extend_from_slice(&src[used - step..]);
        }
    }
    for _ in lines..h as usize {
        buf.extend_from_within(buf.len() - row..);
    }
}

pub(crate) fn encode_rgb10_tile(
    pixels: &[u8],
    visible: (u32, u32),
    options: GridEncodeOptions,
) -> Result<Vec<u8>, EncodeError> {
    let (w, h) = options.tile_size;
    let full = (w * h) as usize * 6;
    let mut padded = Vec::new();
    let data = if pixels.len() == full {
        pixels
    } else if pixels.len() == (visible.0 * visible.1) as usize * 6 {
        padded.try_reserve_exact(full).map_err(|_| Limit)?;
        append_rect(&mut padded, pixels, visible, (0, 0), (w, h), 6);
        &padded
    } else {
        return Err(Invalid("RGB10 buffer length"));
    };
    encode_input(
        Input::Rgb10(data),
        w,
        h,
        options.color,
        options.threads,
        None,
    )
}

pub(crate) fn encode_one(
    pixels: &[u8],
    options: GridEncodeOptions,
    alpha: bool,
    size: (u32, u32),
) -> Result<EncodedTile, EncodeError> {
    let (w, h) = options.tile_size;
    let color = if requires_444(size) && matches!(options.color, EncodeMode::Lossy(_)) {
        let planar = heif_pixels::packed_to_i444(pixels, w, h, alpha).map_err(|_| Limit)?;
        encode_input(
            Input::Planar(&planar, Format::I444),
            w,
            h,
            options.color,
            options.threads,
            None,
        )?
    } else {
        let input = if alpha {
            Input::Rgba(pixels)
        } else {
            Input::Rgb(pixels)
        };
        encode_input(input, w, h, options.color, options.threads, None)?
    };
    if !alpha {
        return Ok((color, None));
    }
    let opts = AlphaOptions {
        color: options.color,
        alpha: options.alpha,
        threads: Some(options.threads),
        premultiplied: false,
    };
    let samples = heif_pixels::rgba_to_alpha(pixels, w, h).map_err(|_| Limit)?;
    let alpha = super::encode_alpha(&samples, w, h, Format::I400, opts, None)?;
    Ok((color, Some(alpha)))
}

pub(crate) fn assemble(
    tiles: &[EncodedTile],
    size: (u32, u32),
    premultiplied: Option<bool>,
) -> Result<Vec<u8>, EncodeError> {
    assemble_with_transforms(tiles, size, premultiplied, &[], &[])
}

pub(crate) fn assemble_tiled(
    tiles: &[EncodedTile],
    size: (u32, u32),
    association: Option<bool>,
    fields: heif_core::TiledFields,
) -> Result<Vec<u8>, EncodeError> {
    let color: Vec<_> = tiles.iter().map(|t| t.0.as_slice()).collect();
    if let Some(prem) = association {
        let masks: Vec<_> = tiles.iter().filter_map(|t| t.1.as_deref()).collect();
        heif_core::mux_tiled_with_alpha(&color, &masks, size, fields, prem)
    } else {
        heif_core::mux_tiled(&color, size, fields)
    }
    .map_err(|error| match error {
        heif_core::ItemError::Limit => Limit,
        heif_core::ItemError::Invalid(what) => Invalid(what),
        _ => EncodeError::Packet,
    })
}

pub(crate) fn assemble_with_transforms(
    tiles: &[EncodedTile],
    size: (u32, u32),
    premultiplied: Option<bool>,
    canvas: &[heif_core::GridTransform],
    children: &[&[heif_core::GridTransform]],
) -> Result<Vec<u8>, EncodeError> {
    let color: Vec<_> = tiles.iter().map(|t| t.0.as_slice()).collect();
    let masks: Vec<_> = tiles.iter().filter_map(|t| t.1.as_deref()).collect();
    let alpha = premultiplied.map(|prem| (masks.as_slice(), prem));
    heif_core::mux_grid_with_transforms(
        &color,
        heif_core::GridView {
            size,
            canvas,
            tiles: children,
        },
        alpha,
    )
    .map_err(|error| match error {
        heif_core::ItemError::Limit => Limit,
        heif_core::ItemError::Invalid(what) if !canvas.is_empty() || !children.is_empty() => {
            Invalid(what)
        }
        _ => EncodeError::Packet,
    })
}

pub(super) fn schedule<T: Send + Default>(
    count: u32,
    threads: u32,
    tile_workers: u32,
    encode_tile: impl Fn(usize, &mut Vec<u8>, u32) -> Result<T, EncodeError> + Sync,
) -> Result<Vec<T>, EncodeError> {
    let workers = tile_workers.min(count);
    let budget = threads / workers;
    let count = count as usize;
    if workers == 1 {
        let mut buf = Vec::new();
        return (0..count)
            .map(|id| encode_tile(id, &mut buf, budget))
            .collect();
    }

    // Tiles can have very different coding costs. Dispatch dynamically
    // but keep the output dimg references in their original raster order.
    let next = AtomicUsize::new(0);
    let run = || {
        let mut buf = Vec::new();
        let mut done = Vec::new();
        loop {
            let id = next.fetch_add(1, Ordering::Relaxed);
            if id >= count {
                return Ok::<_, EncodeError>(done);
            }
            let data = encode_tile(id, &mut buf, budget).inspect_err(|_| {
                next.store(count, Ordering::Relaxed);
            })?;
            done.push((id, data));
        }
    };
    std::thread::scope(|scope| {
        let mut jobs = Vec::with_capacity(workers as usize - 1);
        for _ in 1..workers {
            jobs.push(
                std::thread::Builder::new()
                    .spawn_scoped(scope, run)
                    .map_err(|_| {
                        next.store(count, Ordering::Relaxed);
                        Limit
                    })?,
            );
        }
        let mut tiles = Vec::with_capacity(count);
        tiles.resize_with(count, T::default);
        for (id, data) in run()? {
            tiles[id] = data;
        }
        for job in jobs {
            for (id, data) in job.join().map_err(|_| EncodeError::Codec)?? {
                tiles[id] = data;
            }
        }
        Ok(tiles)
    })
}

#[cfg(test)]
#[path = "grid_encode/tests.rs"]
mod tests;
