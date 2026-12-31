// SPDX-License-Identifier: LGPL-3.0-or-later
//! ISO 21496-1 gain-map input, generation and compression.
use super::{EncodeError, EncodeMode, Format, Input, encode_input, storage_dimensions};
use crate::HdrImage;
use crate::{AlphaMode, AlphaOptions, HdrPrimaries, HdrTransfer};
use EncodeError::{Invalid, Limit};
use heif_core::{GridTransform, GridView, IsoGainMapMetadata, IsoPresentation, ItemError, Nclx};

#[path = "gain_encode/coverage.rs"]
mod coverage;
#[path = "gain_encode/tiled.rs"]
mod tiled;
use coverage::Coverage;
pub use coverage::IsoAlphaGrid;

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

/// Full-range RGB10 data for [encode_iso_gain_map_rgb10]. The texture
/// contains three independent gain channels, not display-referred colour.
#[derive(Clone, Copy, Debug)]
pub struct IsoRgb10Input<'a> {
    pub width: u32,
    pub height: u32,
    /// Packed little-endian RGB words in 0..=1023, six bytes per pixel.
    pub rgb10_le: &'a [u8],
    /// Must contain three parameter sets.
    pub metadata: IsoGainMapMetadata,
}

/// Full-resolution, display-oriented coverage for an ISO gain-map base.
/// The input base is always straight. `mode` selects how it is stored.
/// Coverage is encoded losslessly, independently of the two colour settings.
#[derive(Clone, Copy, Debug)]
pub struct IsoAlphaInput<'a> {
    /// Exactly one full-range sample per base pixel, in raster order.
    /// Use bytes at 8 bits and little-endian words at 10 or 12 bits.
    pub samples: &'a [u8],
    /// The original coverage precision, independent of the colour depth.
    pub bit_depth: u8,
    /// [`AlphaMode::Premultiplied`] multiplies the encoded base RGB by
    /// coverage before chroma subsampling and writes a reverse `prem` link.
    pub mode: AlphaMode,
}

impl IsoAlphaInput<'_> {
    // Validation covers the whole plane before any worker is started.
    // Call only for associated output and on tightly packed RGB8/RGB10.
    pub(super) fn associate<const WORD: bool>(self, first: usize, rgb: &mut [u8]) {
        let max = (1u32 << self.bit_depth) - 1;
        let bpp = if WORD { 6 } else { 3 };
        for (offset, pixel) in rgb.chunks_exact_mut(bpp).enumerate() {
            let i = first + offset;
            let a = if self.bit_depth == 8 {
                u32::from(self.samples[i])
            } else {
                u32::from(u16::from_le_bytes([
                    self.samples[i * 2],
                    self.samples[i * 2 + 1],
                ]))
            };
            let scale = |code: u16| ((u32::from(code) * a + max / 2) / max) as u16;
            if WORD {
                for word in pixel.chunks_exact_mut(2) {
                    let code = u16::from_le_bytes([word[0], word[1]]);
                    word.copy_from_slice(&scale(code).to_le_bytes());
                }
            } else {
                for code in pixel {
                    *code = scale(u16::from(*code)) as u8;
                }
            }
        }
    }
}

/// Independent settings for the base and gain. The alternate colour
/// description belongs to the tone-mapped image, never the gain texture.
#[derive(Clone, Copy, Debug)]
pub struct IsoEncodeOptions {
    pub base: EncodeMode,
    pub gain: EncodeMode,
    pub threads: u32,
    /// Exact tile dimensions for a base grid. Both sides must be even,
    /// at least 64. Partial edge tiles repeat their last pixels. A value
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

fn check_scale(
    (w, h): (u32, u32),
    (x, y): (u32, u32),
    gain: &IsoGainInput<'_>,
    wide: bool,
) -> Result<(), EncodeError> {
    let count = u64::from(gain.width)
        * u64::from(gain.height)
        * u64::from(gain.metadata.channels)
        * if wide { 2 } else { 1 };
    let codec = if cfg!(heif_av1) { *b"av01" } else { *b"hvc1" };
    if !gain.metadata.supports_dimensions(codec, (w, h), (x, y))
        || count != gain.samples.len() as u64
    {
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
    associate: Option<IsoAlphaInput<'_>>,
) -> Result<Vec<Vec<u8>>, EncodeError> {
    if rgb.len() != 3 * w as usize * h as usize {
        return Err(Invalid("RGB8 buffer length"));
    }
    let (tw, th) = opts.tile_size.unwrap_or((w, h));
    let (cols, rows) = (w.div_ceil(tw), h.div_ceil(th));
    let use_444 = opts.tile_size.is_some()
        && super::grid::requires_444((w, h))
        && matches!(opts.base, EncodeMode::Lossy(_));
    let stride = 3 * w as usize;
    let row = 3 * tw as usize;
    let tile_bytes = row * th as usize;
    let encode_tile = |id: usize, buf: &mut Vec<u8>, budget: u32| {
        if w == tw && (id + 1) * th as usize <= h as usize && associate.is_none() && !use_444 {
            return encode_input(
                Input::Rgb(&rgb[id * tile_bytes..(id + 1) * tile_bytes]),
                tw,
                th,
                opts.base,
                budget,
                None,
            );
        }
        let first = (id / cols as usize) * stride * th as usize;
        let x = (id % cols as usize) * row;
        if associate.is_none()
            && matches!(opts.base, EncodeMode::Lossy(_))
            && !use_444
            && x + row <= stride
            && th as usize <= (rgb.len() - first) / stride
        {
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
        // Share one staging area per worker between gathering the tile
        // and premultiplication. Coverage stays in full canvas coordinates.
        buf.clear();
        buf.try_reserve_exact(tile_bytes).map_err(|_| Limit)?;
        let used = row.min(stride - x);
        for (y, line) in rgb[first..]
            .chunks_exact(stride)
            .take(th as usize)
            .enumerate()
        {
            buf.extend_from_slice(&line[x..x + used]);
            if let Some(mask) = associate {
                mask.associate::<false>((first + x + y * stride) / 3, &mut buf[y * row..]);
            }
            for _ in (used..row).step_by(3) {
                buf.extend_from_within(buf.len() - 3..);
            }
        }
        while buf.len() < tile_bytes {
            buf.extend_from_within(buf.len() - row..);
        }
        let planar;
        let input = if use_444 {
            planar = heif_pixels::packed_to_i444(buf, tw, th, false).map_err(|_| Limit)?;
            Input::Planar(&planar, Format::I444)
        } else {
            Input::Rgb(buf)
        };
        encode_input(input, tw, th, opts.base, budget, None)
    };
    super::grid::schedule(cols * rows, opts.threads, tile_workers, encode_tile)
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

/// Like [encode_iso_gain_map], with explicit base tile concurrency.
/// Choose 1 through 4 workers including the caller, up to
/// [IsoEncodeOptions::threads]. The cap bounds simultaneous codec frame
/// allocations. Untiled HDR has no tile work and requires one worker.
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
    encode_map(base, gain, None, options, None, tile_workers)
}

/// Encode a straight base and a separate lossless alpha plane with an ISO
/// 21496-1 gain map. Set [`IsoAlphaInput::mode`] to [`AlphaMode::Premultiplied`]
/// to associate the base in sRGB, PQ or HLG signal space. Supply the gain
/// texture for the unassociated renditions. Gain samples and metadata are
/// never multiplied by alpha. Use [`crate::decode_iso_hdr_rgba`] to render.
pub fn encode_iso_gain_map_with_alpha(
    base: IsoBase<'_>,
    gain: IsoGainInput<'_>,
    alpha: IsoAlphaInput<'_>,
    options: IsoEncodeOptions,
) -> Result<Vec<u8>, EncodeError> {
    encode_iso_gain_map_with_alpha_and_tile_workers(base, gain, alpha, options, 1)
}

/// Like [`encode_iso_gain_map_with_alpha`] with the same tile worker limits
/// of [`encode_iso_gain_map_with_tile_workers`]. Alpha is a single image
/// spanning the entire visible base, including when the base is tiled.
pub fn encode_iso_gain_map_with_alpha_and_tile_workers(
    base: IsoBase<'_>,
    gain: IsoGainInput<'_>,
    alpha: IsoAlphaInput<'_>,
    options: IsoEncodeOptions,
    tile_workers: u32,
) -> Result<Vec<u8>, EncodeError> {
    encode_map(base, gain, Some(alpha), options, None, tile_workers)
}

/// Encode an ISO 21496-1 image with an independently tiled gain texture.
/// The optional base grid uses [IsoEncodeOptions::tile_size]. Both grids
/// accept even tile sides of at least 64. Visible edges are padded per plane.
/// SDR, PQ and HLG bases may use a single full-resolution alpha plane.
/// The two grids are encoded in separate phases within the same budget.
pub fn encode_iso_gain_map_tiled(
    base: IsoBase<'_>,
    gain: IsoGainInput<'_>,
    alpha: Option<IsoAlphaInput<'_>>,
    options: IsoEncodeOptions,
    gain_tile_size: (u32, u32),
    tile_workers: u32,
) -> Result<Vec<u8>, EncodeError> {
    encode_map(
        base,
        gain,
        alpha,
        options,
        Some(IsoGridOptions {
            gain_tile_size,
            alpha_tile_size: None,
            base_transforms: &[],
            gain_transforms: &[],
        }),
        tile_workers,
    )
}

/// Independent grid layouts and ordered canvas properties for an ISO gain map.
/// Coordinates refer to the full input rasters before the respective transforms.
#[derive(Clone, Copy, Debug)]
pub struct IsoGridOptions<'a> {
    pub gain_tile_size: (u32, u32),
    /// Independent lossless coverage tiles, or one full-resolution plane.
    pub alpha_tile_size: Option<(u32, u32)>,
    /// Applied identically to the base and coverage grids.
    pub base_transforms: &'a [GridTransform],
    pub gain_transforms: &'a [GridTransform],
}

/// Like [encode_iso_gain_map_tiled], with independent Alpha tile dimensions
/// and ordered crop, rotation and mirror properties. The base tile size is
/// set by [IsoEncodeOptions::tile_size]. A transformed base and its coverage
/// must both be tiled. Gain scaling is checked on the displayed rasters.
/// For AVIF, a tiled PQ or HLG base requires even stored canvas dimensions.
pub fn encode_iso_gain_map_grids(
    base: IsoBase<'_>,
    gain: IsoGainInput<'_>,
    alpha: Option<IsoAlphaInput<'_>>,
    options: IsoEncodeOptions,
    grids: IsoGridOptions<'_>,
    tile_workers: u32,
) -> Result<Vec<u8>, EncodeError> {
    encode_map(base, gain, alpha, options, Some(grids), tile_workers)
}

fn encode_map(
    base: IsoBase<'_>,
    gain: IsoGainInput<'_>,
    alpha: Option<IsoAlphaInput<'_>>,
    options: IsoEncodeOptions,
    grids: Option<IsoGridOptions<'_>>,
    tile_workers: u32,
) -> Result<Vec<u8>, EncodeError> {
    encode_iso_gain_map_with_presentation(
        base,
        gain,
        alpha,
        options,
        grids,
        tile_workers,
        IsoPresentation::default(),
    )
}

/// Encode a primary and an ISO 21496-1 alternate with independent ICC,
/// content light level and mastering display properties. The original NCLX
/// descriptions are retained. Supply profiles that describe the stored and
/// rendered colours. They do not change the pixel conversion or gain values.
///
/// Pass no grids for one coded gain texture, or use [IsoGridOptions] for
/// independent tiles, partial edges and display transforms. The base and
/// its full-resolution alpha retain the same displayed size. A preference
/// controls the altr group without changing the primary image ID.
pub fn encode_iso_gain_map_with_presentation(
    base: IsoBase<'_>,
    gain: IsoGainInput<'_>,
    alpha: Option<IsoAlphaInput<'_>>,
    options: IsoEncodeOptions,
    grids: Option<IsoGridOptions<'_>>,
    tile_workers: u32,
    presentation: IsoPresentation<'_>,
) -> Result<Vec<u8>, EncodeError> {
    encode_texture(
        base,
        (gain, false),
        alpha.map(Coverage::Matched),
        options,
        grids,
        tile_workers,
        presentation,
    )
}

/// Encode an ISO pair using a full-range RGB10 gain texture. All three
/// channels retain their exact code values through lossless 4:4:4 identity
/// coding. Set `options.gain` to [EncodeMode::Lossless]. The base and
/// optional mask have their own formats and may use different tile sizes.
/// See [encode_iso_gain_map_with_presentation] for geometry and metadata.
pub fn encode_iso_gain_map_rgb10(
    base: IsoBase<'_>,
    gain: IsoRgb10Input<'_>,
    alpha: Option<IsoAlphaInput<'_>>,
    options: IsoEncodeOptions,
    grids: Option<IsoGridOptions<'_>>,
    tile_workers: u32,
    presentation: IsoPresentation<'_>,
) -> Result<Vec<u8>, EncodeError> {
    encode_texture(
        base,
        (wide_input(gain, options)?, true),
        alpha.map(Coverage::Matched),
        options,
        grids,
        tile_workers,
        presentation,
    )
}

fn wide_input(
    gain: IsoRgb10Input<'_>,
    options: IsoEncodeOptions,
) -> Result<IsoGainInput<'_>, EncodeError> {
    if gain.metadata.channels != 3 || options.gain != EncodeMode::Lossless {
        return Err(Invalid("RGB10 gain format or mode"));
    }
    Ok(IsoGainInput {
        width: gain.width,
        height: gain.height,
        samples: gain.rgb10_le,
        metadata: gain.metadata,
    })
}

fn encode_texture(
    base: IsoBase<'_>,
    (gain, wide): (IsoGainInput<'_>, bool),
    coverage: Option<Coverage<'_>>,
    options: IsoEncodeOptions,
    grids: Option<IsoGridOptions<'_>>,
    tile_workers: u32,
    presentation: IsoPresentation<'_>,
) -> Result<Vec<u8>, EncodeError> {
    presentation.validate().map_err(container_error)?;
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
                && (tile_workers == 1 || options.tile_size.is_some() || grids.is_some()) =>
        {
            (image.width, image.height)
        }
        _ => return Err(Invalid("base rendition or tile layout")),
    };
    if m.base_hdr_headroom.max(m.alternate_hdr_headroom) > 7.
        || m.gain_map_min.iter().any(|&v| v < -32.)
        || m.gain_map_max.iter().any(|&v| v > 32.)
        || !matches!(
            (options.alternate.primaries, options.alternate.transfer),
            (11, 13 | 16 | 17) | (1 | 9 | 12, 13 | 16 | 18)
        )
        || !matches!(options.alternate.matrix, 0 | 1 | 5 | 6 | 9)
    {
        return Err(Invalid("gain range or alternate primaries"));
    }
    let stored = storage_dimensions(w, h)?;
    let gain_size = (gain.width, gain.height);
    let stored_gain = storage_dimensions(gain.width, gain.height)?;
    let alpha_tile_size = grids.and_then(|g| g.alpha_tile_size);
    let base_ops = grids.map_or(&[][..], |g| g.base_transforms);
    let gain_ops = grids.map_or(&[][..], |g| g.gain_transforms);
    let (alpha, alpha_size, alpha_ops) = match coverage {
        Some(Coverage::Grid(a)) => {
            if alpha_tile_size.is_none() {
                return Err(Invalid("missing independent alpha tile size"));
            }
            storage_dimensions(a.size.0, a.size.1)?;
            GridTransform::display_size(a.size, a.transforms).map_err(container_error)?;
            (Some(a.plane), a.size, a.transforms)
        }
        Some(Coverage::Matched(a)) => (Some(a), (w, h), base_ops),
        None => (None, (w, h), base_ops),
    };
    if alpha_tile_size.is_some() && alpha.is_none()
        || !base_ops.is_empty()
            && (options.tile_size.is_none() || alpha.is_some() && alpha_tile_size.is_none())
        || options.tile_size.is_some()
            && matches!(base, IsoBase::Hdr { .. })
            && super::grid::requires_444((w, h))
    {
        return Err(Invalid("ISO grid geometry"));
    }
    check_scale(
        GridTransform::display_size((w, h), base_ops).map_err(container_error)?,
        GridTransform::display_size(gain_size, gain_ops).map_err(container_error)?,
        &gain,
        wide,
    )?;
    if wide && !heif_pixels::valid_ten(gain.samples) {
        return Err(Invalid("RGB10 samples"));
    }
    let mask = alpha
        .map(|a| {
            crate::encode_rgba::alpha_format(
                a.samples,
                (alpha_size.0 * alpha_size.1) as usize,
                a.bit_depth,
            )
            .map(|format| (a, format))
        })
        .transpose()?;
    let base_layout = options
        .tile_size
        .map(|s| tiled::Layout::new((w, h), s))
        .transpose()?;
    let gain_layout = grids
        .map(|g| Ok((g, tiled::Layout::new(gain_size, g.gain_tile_size)?)))
        .transpose()?;
    let alpha_layout = alpha_tile_size
        .map(|s| tiled::Layout::new(alpha_size, s))
        .transpose()?;
    // One descriptor per grid and one tmap. Flat HEVC images with hidden
    // padding may themselves need a single-tile grid.
    let base_count = base_layout.map_or(1 + u32::from(!cfg!(heif_av1)), |l| 1 + l.count);
    let gain_count = gain_layout.map_or(1 + u32::from(stored_gain != gain_size), |(_, l)| {
        1 + l.count
    });
    let alpha_count = if mask.is_some() {
        alpha_layout.map_or(1 + u32::from(stored != (w, h)), |l| 1 + l.count)
    } else {
        0
    };
    if base_count + gain_count + alpha_count + 1 > 1000 {
        return Err(Limit);
    }
    let (tiles, premultiplied) = {
        // Release the temporary raster before encoding either auxiliary grid.
        let scaled;
        let associate = match coverage {
            Some(Coverage::Grid(a)) if a.plane.mode == AlphaMode::Premultiplied => {
                scaled = a.for_association((w, h), base_ops)?;
                Some(IsoAlphaInput {
                    samples: &scaled,
                    ..a.plane
                })
            }
            _ => alpha.filter(|a| a.mode == AlphaMode::Premultiplied),
        };
        let tiles = match base {
            IsoBase::Sdr { rgb, .. } => compress_sdr(rgb, w, h, options, tile_workers, associate)?,
            IsoBase::Hdr {
                image,
                source,
                transfer,
            } => {
                if let Some(layout) = base_layout {
                    layout.hdr(image, (source, transfer), associate, options, tile_workers)?
                } else {
                    vec![encode_input(
                        Input::Hdr(image, source, transfer, associate),
                        w,
                        h,
                        options.base,
                        options.threads,
                        None,
                    )?]
                }
            }
        };
        (tiles, associate.is_some())
    };
    let coverage = if let Some((alpha, format)) = mask {
        let opts = AlphaOptions {
            color: options.base,
            alpha: EncodeMode::Lossless,
            premultiplied,
            threads: Some(options.threads),
        };
        Some(if let Some(layout) = alpha_layout {
            layout.coverage(alpha, format, opts, tile_workers)?
        } else {
            vec![super::encode_alpha(
                alpha.samples,
                w,
                h,
                format,
                opts,
                None,
            )?]
        })
    } else {
        None
    };
    if let Some((grids, layout)) = gain_layout {
        let maps = layout.gain(gain, wide, options, tile_workers)?;
        return tiled::mux(
            &tiles,
            (w, h),
            &maps,
            gain,
            coverage.as_deref().map(|packets| tiled::Mask {
                packets,
                size: alpha_size,
                transforms: alpha_tile_size.map(|_| alpha_ops),
                premultiplied,
            }),
            (options, grids),
            presentation,
        );
    }
    let input = if wide {
        Input::Rgb10(gain.samples)
    } else if m.channels == 1 {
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
    let views = tiles.iter().map(Vec::as_slice).collect::<Vec<_>>();
    heif_core::mux_iso_gain_map_with_presentation(
        &views,
        options.tile_size.map(|_| GridView::new((w, h))),
        &packed,
        coverage
            .as_ref()
            .map(|items| (items[0].as_slice(), premultiplied)),
        &m,
        options.alternate,
        presentation,
    )
    .map_err(container_error)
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

#[cfg(test)]
#[path = "gain_encode/tests.rs"]
mod tests;
