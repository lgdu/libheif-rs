// SPDX-License-Identifier: LGPL-3.0-or-later
//! ISO 21496-1 gain-map input, generation and compression.
use super::{EncodeError, EncodeMode, Format, Input, encode_input, storage_dimensions};
use crate::HdrImage;
use crate::{HdrPrimaries, HdrTransfer};
use EncodeError::{Invalid, Limit};
use heif_core::{IsoGainMapMetadata, ItemError, Nclx, mux_iso_gain_map_grid};
use std::sync::atomic::{AtomicUsize, Ordering};

/// Base rendition in display order, without alpha.
#[derive(Clone, Copy, Debug)]
pub enum IsoBase<'a> {
    /// Packed, gamma-encoded sRGB RGB8 for a forward gain map.
    Sdr {
        width: u32,
        height: u32,
        rgb: &'a [u8],
    },
    /// Linear RGB16. A reverse map must describe the resulting BT.2020
    /// PQ or HLG base (or specify gain application in alternate primaries).
    Hdr {
        image: &'a HdrImage,
        source: HdrPrimaries,
        transfer: HdrTransfer,
    },
}

/// Display-oriented 8-bit gain texture. One parameter set uses Y8 and
/// three sets use interleaved RGB8. These are normalized data samples.
#[derive(Clone, Copy, Debug)]
pub struct IsoGainInput<'a> {
    pub width: u32,
    pub height: u32,
    pub samples: &'a [u8],
    pub metadata: IsoGainMapMetadata,
}

/// Independent settings for the base and gain. The alternate colour
/// description belongs to the tone-mapped image, never the gain texture.
#[derive(Clone, Copy, Debug)]
pub struct IsoEncodeOptions {
    pub base: EncodeMode,
    pub gain: EncodeMode,
    pub threads: u32,
    /// Exact tile dimensions for an SDR grid. Both sides must be even,
    /// at least 64, and divide the respective side of the base. A value
    /// of None writes one coded AVIF image or a one-tile HEIC grid.
    pub tile_size: Option<(u32, u32)>,
    pub alternate: Nclx,
}

impl Default for IsoEncodeOptions {
    fn default() -> Self {
        Self {
            base: EncodeMode::Lossy(90),
            gain: EncodeMode::Lossless,
            threads: 1,
            tile_size: None,
            alternate: Nclx {
                primaries: 1,
                transfer: 16,
                matrix: 6,
                full_range: true,
            },
        }
    }
}

fn container_error(error: ItemError) -> EncodeError {
    match error {
        ItemError::Limit => Limit,
        _ => Invalid("ISO gain-map container or metadata"),
    }
}

fn check_scale((w, h): (u32, u32), gain: &IsoGainInput<'_>) -> Result<(), EncodeError> {
    let (x, y) = (gain.width, gain.height);
    storage_dimensions(x, y)?;
    let count = u64::from(x) * u64::from(y) * u64::from(gain.metadata.channels);
    let scale = if gain.metadata.channels == 1 {
        [1, 2, 4].iter().any(|k| (k * x, k * y) == (w, h))
    } else {
        x <= w * crate::hdr::MAX_RGB_GAIN_RATIO as u32
            && w <= 4 * x
            && u64::from(w) * u64::from(y) == u64::from(h) * u64::from(x)
    };
    if !scale || count != gain.samples.len() as u64 {
        return Err(Invalid("gain raster"));
    }
    Ok(())
}

fn compress_sdr(
    rgb: &[u8],
    w: u32,
    h: u32,
    opts: IsoEncodeOptions,
    tile_workers: u32,
    wrapped_gain: bool,
) -> Result<Vec<Vec<u8>>, EncodeError> {
    if rgb.len() != 3 * w as usize * h as usize {
        return Err(Invalid("RGB8 buffer length"));
    }
    let encode = |data: &[u8], tw, th, threads| {
        encode_input(Input::Rgb(data), tw, th, opts.base, threads, None)
    };
    let Some((tw, th)) = opts.tile_size else {
        return Ok(vec![encode(rgb, w, h, opts.threads)?]);
    };
    if tw < 64 || th < 64 || tw % 2 != 0 || th % 2 != 0 || w % tw != 0 || h % th != 0 {
        return Err(Invalid("ISO base tile size"));
    }
    let (cols, rows) = (w / tw, h / th);
    if cols > 256 || rows > 256 || cols * rows > 997 - u32::from(wrapped_gain) {
        return Err(Limit);
    }
    let count = (cols * rows) as usize;
    let workers = tile_workers.min(cols * rows);
    let budget = opts.threads / workers;
    let stride = 3 * w as usize;
    let row = 3 * tw as usize;
    let tile_bytes = row * th as usize;
    let encode_tile = |id: usize, buf: &mut Vec<u8>| {
        if cols == 1 {
            return encode(&rgb[id * tile_bytes..(id + 1) * tile_bytes], tw, th, budget);
        }
        let first = (id / cols as usize) * stride * th as usize;
        let x = (id % cols as usize) * row;
        if matches!(opts.base, EncodeMode::Lossy(_)) {
            // Convert directly from the interleaved source. The final
            // row need not be followed by any padding.
            let start = first + x;
            let len = (th as usize - 1) * stride + row;
            return encode_input(
                Input::RgbStrided(&rgb[start..start + len], stride),
                tw,
                th,
                opts.base,
                budget,
                None,
            );
        }
        // Only lossless GBR conversion needs a tightly packed RGB tile.
        // Reuse one staging area per active encoder.
        buf.clear();
        buf.try_reserve_exact(tile_bytes).map_err(|_| Limit)?;
        for line in rgb[first..].chunks_exact(stride).take(th as usize) {
            buf.extend_from_slice(&line[x..x + row]);
        }
        encode(buf, tw, th, budget)
    };
    if workers == 1 {
        let mut buf = Vec::new();
        return (0..count).map(|id| encode_tile(id, &mut buf)).collect();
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
            let data = encode_tile(id, &mut buf).inspect_err(|_| {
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
        let mut tiles = vec![Vec::new(); count];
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

/// Encode a primary rendition, one gain image and a version-zero tmap
/// whose ordered inputs are the primary and the gain. Supply the actual
/// gain texture, or compute one with [derive_iso_gain_map]. No XMP
/// fallback is generated. RGB8 lossy compression uses 4:2:0. Lossless
/// RGB8 uses identity GBR. For HDR, lossless refers to quantized 4:2:0.
///
/// The supported gain scales and headroom follow [crate::decode_iso_hdr].
/// The caller is responsible for matching the alternate colour space
/// and metadata to the supplied pixels.
pub fn encode_iso_gain_map(
    base: IsoBase<'_>,
    gain: IsoGainInput<'_>,
    options: IsoEncodeOptions,
) -> Result<Vec<u8>, EncodeError> {
    encode_iso_gain_map_with_tile_workers(base, gain, options, 1)
}

/// Like [encode_iso_gain_map], with explicit SDR tile concurrency.
/// Choose 1 through 4 workers including the caller, up to
/// [IsoEncodeOptions::threads]. The cap bounds simultaneous codec frame
/// allocations. HDR bases require 1 tile worker.
///
/// Each active encoder receives the total thread budget divided by the
/// number of active tile workers, rounded down. A single primary and
/// the gain image each receive the entire budget in separate phases.
/// Changing the number of codec workers can change the bitstream.
pub fn encode_iso_gain_map_with_tile_workers(
    base: IsoBase<'_>,
    gain: IsoGainInput<'_>,
    options: IsoEncodeOptions,
    tile_workers: u32,
) -> Result<Vec<u8>, EncodeError> {
    let m = gain.metadata;
    m.to_tmap().map_err(container_error)?;
    if !(1..=64).contains(&options.threads)
        || !(1..=4).contains(&tile_workers)
        || tile_workers > options.threads
        || [options.base, options.gain]
            .iter()
            .any(|v| matches!(v, EncodeMode::Lossy(q) if *q > 100))
    {
        return Err(Invalid("gain-map encoder options"));
    }
    let (w, h) = match base {
        IsoBase::Sdr { width, height, .. }
            if m.base_hdr_headroom == 0. && m.alternate_hdr_headroom > 0. =>
        {
            (width, height)
        }
        IsoBase::Hdr { image, .. }
            if m.base_hdr_headroom > m.alternate_hdr_headroom
                && options.tile_size.is_none()
                && tile_workers == 1 =>
        {
            (image.width, image.height)
        }
        _ => return Err(Invalid("base rendition or tile layout")),
    };
    if m.base_hdr_headroom.max(m.alternate_hdr_headroom) > 7.
        || m.gain_map_min.iter().any(|&v| v < -32.)
        || m.gain_map_max.iter().any(|&v| v > 32.)
        || !matches!(options.alternate.primaries, 1 | 9 | 12)
        || !matches!(options.alternate.transfer, 13 | 16 | 18)
        || !matches!(options.alternate.matrix, 0 | 1 | 5 | 6 | 9)
    {
        return Err(Invalid("gain range or alternate primaries"));
    }
    storage_dimensions(w, h)?;
    check_scale((w, h), &gain)?;
    let tiles = match base {
        IsoBase::Sdr { rgb, .. } => compress_sdr(
            rgb,
            w,
            h,
            options,
            tile_workers,
            storage_dimensions(gain.width, gain.height)? != (gain.width, gain.height),
        )?,
        IsoBase::Hdr {
            image,
            source,
            transfer,
        } => vec![super::encode_hdr_with_threads(
            image,
            source,
            transfer,
            options.base,
            options.threads,
        )?],
    };
    let input = if m.channels == 1 {
        Input::Planar(gain.samples, Format::I400)
    } else {
        Input::Rgb(gain.samples)
    };
    let packed = encode_input(
        input,
        gain.width,
        gain.height,
        options.gain,
        options.threads,
        None,
    )?;
    #[cfg(heif_av1)]
    if options.tile_size.is_none() {
        return heif_core::mux_iso_gain_map(&tiles[0], &packed, &m, options.alternate)
            .map_err(container_error);
    }
    let views = tiles.iter().map(Vec::as_slice).collect::<Vec<_>>();
    mux_iso_gain_map_grid(&views, (w, h), &packed, &m, options.alternate).map_err(container_error)
}

/// A generated map ready for compression and use with its sRGB base.
#[derive(Debug)]
pub struct DerivedIsoGainMap {
    pub width: u32,
    pub height: u32,
    pub samples: Vec<u8>,
    pub metadata: IsoGainMapMetadata,
}

impl DerivedIsoGainMap {
    /// Borrow the raster without copying its pixels.
    pub fn as_input(&self) -> IsoGainInput<'_> {
        IsoGainInput {
            width: self.width,
            height: self.height,
            samples: &self.samples,
            metadata: self.metadata,
        }
    }
}

/// Estimate a forward map from aligned, display-oriented sRGB RGB8 and
/// linear RGB16 in the same primaries. The map stores the log2 ratio
/// of block means, stabilized at black by a 1/64 offset on both images.
/// Use 1 channel for relative luminance or 3 for independent RGB gains.
/// A scale of 1, 2 or 4 must divide both dimensions. Each channel uses
/// its own observed gain range, including zero, and unit gamma.
///
/// The result describes this SDR input before compression. Lossy
/// compression, chroma subsampling, gain quantization and resizing can
/// change the reconstructed HDR rendition.
pub fn derive_iso_gain_map(
    sdr: &[u8],
    hdr: &HdrImage,
    channels: u8,
    scale: u32,
) -> Result<DerivedIsoGainMap, EncodeError> {
    let (w, h) = (hdr.width, hdr.height);
    storage_dimensions(w, h)?;
    if !matches!(channels, 1 | 3)
        || !matches!(scale, 1 | 2 | 4)
        || w % scale != 0
        || h % scale != 0
        || !hdr.headroom.is_finite()
        || hdr.headroom <= 1.
        || hdr.headroom > 128.
        || sdr.len() != w as usize * h as usize * 3
        || hdr.rgb16_le.len() != sdr.len() * 2
    {
        return Err(Invalid("ISO rendition pair"));
    }
    let (width, height) = (w / scale, h / scale);
    let count = usize::from(channels);
    const OFFSET: f64 = 1. / 64.;
    let mut metadata = IsoGainMapMetadata {
        base_hdr_headroom: 0.,
        alternate_hdr_headroom: f64::from(hdr.headroom).log2(),
        use_base_colour_space: true,
        channels,
        gain_map_min: [0.; 3],
        gain_map_max: [0.; 3],
        gamma: [1.; 3],
        base_offset: [OFFSET; 3],
        alternate_offset: [OFFSET; 3],
    };
    let lut: [f64; 256] = std::array::from_fn(|i| {
        let v = i as f64 / 255.;
        if v <= 0.04045 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    });
    let unit = f64::from(hdr.headroom) / 65535.;
    let offset = OFFSET * f64::from(scale * scale);
    let log_gain = |x: u32, y: u32| {
        let mut low = [0.; 3];
        let mut high = [0.; 3];
        for dy in 0..scale {
            let first = 3 * ((y * scale + dy) * w + x * scale) as usize;
            for dx in 0..scale as usize {
                for c in 0..3 {
                    let p = first + dx * 3 + c;
                    low[c] += lut[usize::from(sdr[p])];
                    let [a, b] = [hdr.rgb16_le[2 * p], hdr.rgb16_le[2 * p + 1]];
                    high[c] += f64::from(u16::from_le_bytes([a, b])) * unit;
                }
            }
        }
        let ratio = |a: f64, b: f64| ((a + offset) / (b + offset)).log2();
        if count == 1 {
            let luma = |v: [f64; 3]| v[0] * 0.2126 + v[1] * 0.7152 + v[2] * 0.0722;
            [ratio(luma(high), luma(low)); 3]
        } else {
            std::array::from_fn(|i| ratio(high[i], low[i]))
        }
    };
    // Two passes keep the only image-sized allocation at one byte per
    // gain sample, even when the base and map have the same dimensions.
    for y in 0..height {
        for x in 0..width {
            for (c, v) in log_gain(x, y).into_iter().enumerate() {
                metadata.gain_map_min[c] = metadata.gain_map_min[c].min(v);
                metadata.gain_map_max[c] = metadata.gain_map_max[c].max(v);
            }
        }
    }
    // Round outward to dyadic fractions that fit 32-bit fields even
    // when one bound is extremely close to zero.
    const UNITS: f64 = (1u32 << 24) as f64;
    metadata.alternate_hdr_headroom = (metadata.alternate_hdr_headroom * UNITS).round() / UNITS;
    metadata.gain_map_min = metadata.gain_map_min.map(|x| (x * UNITS).floor() / UNITS);
    metadata.gain_map_max = metadata.gain_map_max.map(|x| (x * UNITS).ceil() / UNITS);
    // Quantize against the actual representable metadata in the file.
    metadata = IsoGainMapMetadata::parse_tmap(&metadata.to_tmap().map_err(container_error)?)
        .map_err(container_error)?;
    let mut samples = Vec::new();
    samples
        .try_reserve_exact(width as usize * height as usize * count)
        .map_err(|_| Limit)?;
    for y in 0..height {
        for x in 0..width {
            for (c, v) in log_gain(x, y).into_iter().take(count).enumerate() {
                let lo = metadata.gain_map_min[c];
                let span = metadata.gain_map_max[c] - lo;
                samples.push(if span == 0. {
                    0
                } else {
                    ((v - lo) * 255. / span).round() as u8
                });
            }
        }
    }
    Ok(DerivedIsoGainMap {
        width,
        height,
        samples,
        metadata,
    })
}
