// SPDX-License-Identifier: LGPL-3.0-or-later
//! Shared auxiliary image resolution for the two static-image adapters.
use super::{
    AlphaImage, AlphaPrecision, DecodeError, PlanarImage, PlanarInfo, PlaneView, RgbaImage,
    WideFormat, WideImage, check_brand, native::Timing, with_coded,
};
use heif_core::{ImageIndex, PrimaryItem};

#[path = "item_planes.rs"]
mod item_planes;
#[cfg(not(heif_av1))]
pub use item_planes::decode_transformed_rgb8_observed;
pub use item_planes::{
    decode_tile_canvas, decode_tiled_packet, with_item_planes, with_item_planes_observed,
};

pub(crate) enum OpaqueImage<'a> {
    Coded(PrimaryItem<'a>),
    Grid(heif_core::Grid<'a>),
    Derived(crate::DerivedDecoder<'a>),
    Overlay(Box<crate::OverlayDecoder<'a>>),
}

// Independent opaque primaries need no index. Preserve the fast path while
// rejecting stored alpha at entry points that cannot return coverage.
pub(super) fn opaque_image(
    data: &[u8],
    id: Option<u32>,
    threads: u32,
) -> Result<OpaqueImage<'_>, DecodeError> {
    use DecodeError::{Container, Invalid};
    use heif_core::PrimaryImage;
    if !(1..=64).contains(&threads) {
        return Err(Invalid("thread count"));
    }
    check_brand(data)?;
    // Single-level grids and coded images retain their original fast path.
    // Resolve an extended graph only for a derived root.
    let mut fallback = None;
    if id.is_none() {
        match PrimaryImage::parse(data) {
            Ok(PrimaryImage::Grid(g)) => return Ok(OpaqueImage::Grid(g)),
            Ok(PrimaryImage::Coded(item)) if !matches!(&item.kind, b"iden" | b"iovl") => {
                return Ok(OpaqueImage::Coded(if item.has_auxiliary {
                    check_opaque(&ImageIndex::parse(data).map_err(Container)?, item)?
                } else {
                    item
                }));
            }
            Ok(_) => (),
            Err(error) => fallback = Some(error),
        }
    }
    let index = match ImageIndex::parse(data) {
        Ok(index) => index,
        #[cfg(heif_av1)]
        Err(e @ heif_core::ItemError::Missing(_)) if id.is_some() => {
            // Some sequence writers include a standalone item but no pitm.
            // Only an explicit matching ID can access that still.
            if let Some(item) = PrimaryItem::avis_still(data).map_err(Container)? {
                if Some(item.id) == id {
                    return Ok(OpaqueImage::Coded(item));
                }
                return Err(Container(heif_core::ItemError::Missing("image item")));
            }
            return Err(Container(e));
        }
        Err(e) => return Err(Container(e)),
    };
    let id = id.unwrap_or(index.primary_id());
    if let Some(d) = crate::OverlayDecoder::selected(&index, id)? {
        return Ok(OpaqueImage::Overlay(Box::new(d)));
    }
    if let Some(d) = crate::DerivedDecoder::selected(&index, id)? {
        return Ok(OpaqueImage::Derived(d));
    }
    if let Some(error) = fallback {
        return Err(Container(error));
    }
    if id == index.primary_id() && index.item(id).is_some_and(|i| &i.kind == b"grid") {
        return Ok(OpaqueImage::Grid(index.grid().map_err(Container)?));
    }
    Ok(OpaqueImage::Coded(check_opaque(
        &index,
        index.resolve(id).map_err(Container)?,
    )?))
}

pub(super) fn check_opaque<'a>(
    index: &ImageIndex<'a>,
    item: PrimaryItem<'a>,
) -> Result<PrimaryItem<'a>, DecodeError> {
    use DecodeError::{Container, Unsupported};
    if item.has_auxiliary && index.alpha_image_id(item.id).map_err(Container)?.is_some() {
        return Err(Unsupported("auxiliary alpha image"));
    }
    Ok(item)
}

/// Decode an inline, raw or coded mask with this adapter's codec at the mask's own
/// displayed dimensions. Preserve native Y sample values without rescaling
/// to the annotated rectangle. RGB planes must agree exactly.
pub fn decode_region_mask(
    data: &[u8],
    region: &heif_core::Region,
) -> Result<heif_core::MaskImage, DecodeError> {
    use heif_core::{MaskImage, Region};
    let index = ImageIndex::parse(data).map_err(DecodeError::Container)?;
    if let Region::ReferencedMask { item_id, .. } = region {
        let info = index
            .item(*item_id)
            .filter(|i| i.is_mask)
            .ok_or(DecodeError::Invalid("mask reference"))?;
        if &info.kind != b"mski" {
            // A mask can be encoded differently from the primary picture.
            // Do not relax the primary decoder's file brand or role checks.
            let codec = if cfg!(heif_av1) { *b"av01" } else { *b"hvc1" };
            let mut plane = match &info.kind {
                b"grid" | b"iden" => crate::DerivedDecoder::from_graph(
                    index
                        .derived_image(*item_id)
                        .map_err(DecodeError::Container)?,
                    true,
                )?
                .decode_planar()?,
                b"iovl" => crate::OverlayDecoder::selected(&index, *item_id)?
                    .ok_or(DecodeError::Invalid("overlay mask"))?
                    .decode_planar()?,
                _ if info.kind == codec => {
                    let item = check_opaque(
                        &index,
                        index.resolve(*item_id).map_err(DecodeError::Container)?,
                    )?;
                    crate::transform::decode(&index, item, 1, None)?
                }
                _ => return Err(DecodeError::Unsupported("mask codec")),
            };
            if plane.format.chroma_id() != 0 && plane.source_color.matrix == 0 {
                let n =
                    plane.width as usize * plane.height as usize * plane.format.bytes_per_sample();
                if plane.bytes.len() != 3 * n
                    || plane.bytes[..n] != plane.bytes[n..2 * n]
                    || plane.bytes[..n] != plane.bytes[2 * n..]
                {
                    return Err(DecodeError::Unsupported("non-grey RGB region mask"));
                }
            }
            plane.bytes.truncate(
                plane.width as usize * plane.height as usize * plane.format.bytes_per_sample(),
            );
            return Ok(MaskImage {
                width: plane.width,
                height: plane.height,
                bits: plane.format.bit_depth(),
                bytes: plane.bytes,
            });
        }
    }
    index.region_mask(region).map_err(DecodeError::Container)
}

/// Decode the depth image attached to `master_id` at its own dimensions and
/// native sample depth. Only the depth image is decoded, applying its own
/// aperture, rotation and mirror in property order. All stored planes are
/// returned, including chroma if present. No scaling, depth representation
/// metadata interpretation or conversion to metres is performed.
pub fn decode_depth(data: &[u8], master_id: u32) -> Result<PlanarImage, DecodeError> {
    check_brand(data)?;
    let index = ImageIndex::parse(data).map_err(DecodeError::Container)?;
    let depth_id = index
        .depth_image_id(master_id)
        .map_err(DecodeError::Container)?
        .ok_or(DecodeError::Unsupported("missing depth image"))?;
    let item = index.resolve(depth_id).map_err(DecodeError::Container)?;
    crate::transform::decode(&index, item, 1, None)
}

/// Decode an 8-bit primary picture with an optional same-codec alpha image.
#[cfg_attr(
    not(heif_av1),
    doc = "Transparent 10/12-bit HEIC also supports direct RGBA8 conversion."
)]
/// Higher-depth alpha is rounded directly to eight bits. To keep all
/// original coverage levels, use [`decode_wide_rgba`].
/// Missing alpha yields 255. Premultiplied samples are returned as stored.
pub fn decode_rgba(data: &[u8]) -> Result<RgbaImage, DecodeError> {
    decode_rgba_with_precision(data, AlphaPrecision::default())
}

/// Like [`decode_rgba`] with explicit alpha quantization. Choose
/// [`AlphaPrecision::Libheif`] to truncate instead of rounding.
pub fn decode_rgba_with_precision(
    data: &[u8],
    precision: AlphaPrecision,
) -> Result<RgbaImage, DecodeError> {
    decode_rgba_with_threads_and_precision(data, 1, precision)
}

/// Like [`decode_rgba`] for the image selected by ID. Only its alpha child
/// contributes coverage, even when depth or other auxiliaries are present.
pub fn decode_item_rgba(data: &[u8], id: u32) -> Result<RgbaImage, DecodeError> {
    decode_item_rgba_with_precision(data, id, AlphaPrecision::default())
}

/// Like [`decode_item_rgba`] with explicit alpha quantization.
pub fn decode_item_rgba_with_precision(
    data: &[u8],
    id: u32,
    precision: AlphaPrecision,
) -> Result<RgbaImage, DecodeError> {
    packed_rgba(data, Some(id), 1, precision, None)
}

/// Like [`decode_rgba`], using 1 to 64 threads per decoder. The primary frame
/// stays live while the alpha image is decoded. Only one level is followed.
pub fn decode_rgba_with_threads(data: &[u8], threads: u32) -> Result<RgbaImage, DecodeError> {
    decode_rgba_with_threads_and_precision(data, threads, AlphaPrecision::default())
}

/// Like [`decode_rgba_with_precision`] with 1 to 64 threads per decoder.
pub fn decode_rgba_with_threads_and_precision(
    data: &[u8],
    threads: u32,
    precision: AlphaPrecision,
) -> Result<RgbaImage, DecodeError> {
    packed_rgba(data, None, threads, precision, None)
}

#[cfg(feature = "bench")]
pub fn run(
    data: &[u8],
    threads: u32,
    timing: Option<&mut Timing>,
) -> Result<RgbaImage, DecodeError> {
    packed_rgba(data, None, threads, AlphaPrecision::default(), timing)
}

pub(super) fn check_rgba8_depth(depth: u8, has_alpha: bool) -> Result<(), DecodeError> {
    if depth != 8 && (cfg!(heif_av1) || !has_alpha) {
        return Err(DecodeError::Unsupported("RGBA8 source depth"));
    }
    Ok(())
}

fn packed_rgba(
    data: &[u8],
    id: Option<u32>,
    threads: u32,
    precision: AlphaPrecision,
    timing: Option<&mut Timing>,
) -> Result<RgbaImage, DecodeError> {
    let index = alpha_index(data, threads)?;
    let mut timing = timing;
    if let Some(d) = crate::OverlayDecoder::selected(&index, id.unwrap_or(index.primary_id()))? {
        return d.rgba(crate::CompositeMode::Libheif, threads, timing);
    }
    if let Some(nested) =
        crate::alpha_grid::Nested::decode(&index, id, threads, timing.as_deref_mut())?
    {
        return nested.views(|view, mask, prem| {
            check_rgba8_depth(view.format().bit_depth(), mask.is_some())?;
            Ok(view.to_rgba8_with_precision(mask.as_ref(), prem, precision)?)
        });
    }
    if let Some(d) = crate::DerivedDecoder::selected(&index, id.unwrap_or(index.primary_id()))? {
        let native = crate::grid::chroma::Native::new(d.run(threads, timing)?);
        check_rgba8_depth(native.view().format().bit_depth(), false)?;
        return Ok(native
            .view()
            .to_rgba8_with_precision(None, false, precision)?);
    }
    if let Some(result) =
        crate::alpha_grid::rgba8(&index, id, threads, precision, timing.as_deref_mut())?
    {
        return Ok(result);
    }
    with_alpha(index, id, threads, timing, |view, mask, premultiplied| {
        check_rgba8_depth(view.format().bit_depth(), mask.is_some())?;
        view.to_rgba8_with_precision(mask.as_ref(), premultiplied, precision)
            .map_err(DecodeError::from)
    })
}

/// Decode an image with a same-size alpha auxiliary. For explicitly typed
/// AV1 4:2:0 Alpha, only Y supplies coverage (libheif rav1e and SVT). The color
/// and coverage planes each retain their native depth. Use
/// [`AlphaImage::alpha_bit_depth`] to interpret the coverage bytes.
/// This operation requires a stored alpha plane. For an opaque image use
/// [`super::decode_planar`]. No alpha premultiplication is performed.
pub fn decode_planar_with_alpha(data: &[u8]) -> Result<AlphaImage, DecodeError> {
    decode_planar_with_alpha_and_threads(data, 1)
}

/// Like [`decode_planar_with_alpha`] for the image selected by ID.
pub fn decode_item_planar_with_alpha(data: &[u8], id: u32) -> Result<AlphaImage, DecodeError> {
    owned_alpha(data, Some(id), 1, None)
}

/// Like [`decode_planar_with_alpha`], with a budget of 1 to 64 threads per decoder.
pub fn decode_planar_with_alpha_and_threads(
    data: &[u8],
    threads: u32,
) -> Result<AlphaImage, DecodeError> {
    run_planar(data, threads, None)
}

pub fn run_planar(
    data: &[u8],
    threads: u32,
    timing: Option<&mut Timing>,
) -> Result<AlphaImage, DecodeError> {
    owned_alpha(data, None, threads, timing)
}

// Match Vec<u8>'s global allocator and request zeroed storage in a
// single fallible operation. In particular, error concealment cannot
// expose stale samples if the decoder leaves a region untouched.
pub(super) fn zeroed_storage(len: usize) -> Option<Vec<u8>> {
    use std::alloc::{Layout, alloc_zeroed};
    if len == 0 {
        return None;
    }
    let layout = Layout::array::<u8>(len).ok()?;
    // SAFETY: a nonempty array with the exact byte layout used by Vec.
    let ptr = unsafe { alloc_zeroed(layout) };
    if ptr.is_null() {
        return None;
    }
    // SAFETY: this fresh allocation has len initialized bytes and one owner.
    Some(unsafe { Vec::from_raw_parts(ptr, len, len) })
}

fn owned_alpha(
    data: &[u8],
    id: Option<u32>,
    threads: u32,
    mut timing: Option<&mut Timing>,
) -> Result<AlphaImage, DecodeError> {
    let index = alpha_index(data, threads)?;
    if let Some((color, mask, prem)) =
        crate::alpha_grid::planar(&index, id, threads, timing.as_deref_mut())?
    {
        return crate::alpha_grid::pack_planar(color, mask, prem);
    }
    let (color, mask, premultiplied) = alpha_items(&index, id)?;
    let Some(mask) = mask else {
        // Preserve the primary picture's errors even if coverage is missing.
        if crate::transform::required(&color) {
            crate::transform::decode(&index, color, threads, timing)?;
        } else {
            with_coded(color, threads, timing, |_| ())?;
        }
        return Err(DecodeError::Unsupported("missing alpha image"));
    };
    // An owned output needs only one live decoder at a time. Finishing
    // color first also allows the allocator to reuse its decoder workspace.
    let (color, alpha) = if crate::transform::required(&color)
        || crate::transform::required(&mask)
        || (color.width, color.height) != (mask.width, mask.height)
    {
        let (image, mask) = crate::transform::pair(&index, color, Some(mask), threads, timing)?;
        (
            image,
            mask.ok_or(DecodeError::Unsupported("missing alpha image"))?,
        )
    } else {
        super::owned_frames(color, mask, threads, timing)?
    };
    if (alpha.width, alpha.height) != (color.width, color.height) {
        return Err(DecodeError::Unsupported("alpha dimensions"));
    }
    let alpha = if cfg!(heif_av1) && alpha.format.chroma_id() == 1 {
        alpha.into_luma()?
    } else {
        alpha
    };
    if alpha.format.plane_count() != 1 {
        return Err(DecodeError::Unsupported("non-monochrome alpha"));
    }
    Ok(AlphaImage {
        color,
        alpha: alpha.bytes,
        alpha_bit_depth: alpha.format.bit_depth(),
        premultiplied,
    })
}

/// Decode color and coverage into reusable slices at the color bit depth.
/// Returns the color layout and the stored premultiplication flag. Alpha uses
/// one full-resolution sample per pixel. Extra low bits are discarded and
/// missing low bits are filled by repeating the most significant bits.
/// Both outputs use little-endian words for 10- and 12-bit samples.
/// To preserve a different alpha depth, use [`decode_planar_with_native_alpha_into`].
///
/// Both slices stay unchanged on failure. [`DecodeError::OutputTooSmall`]
/// reports the required bytes for the first short slice, checking color first.
/// Extra bytes after each output remain untouched.
pub fn decode_planar_with_alpha_into(
    data: &[u8],
    color: &mut [u8],
    alpha: &mut [u8],
) -> Result<(PlanarInfo, bool), DecodeError> {
    decode_planar_with_alpha_into_and_threads(data, color, alpha, 1)
}

/// Like [`decode_planar_with_alpha_into`], with 1 to 64 threads per decoder.
pub fn decode_planar_with_alpha_into_and_threads(
    data: &[u8],
    color: &mut [u8],
    alpha: &mut [u8],
    threads: u32,
) -> Result<(PlanarInfo, bool), DecodeError> {
    run_planar_into(data, color, alpha, threads, None)
}

pub fn run_planar_into(
    data: &[u8],
    color: &mut [u8],
    alpha: &mut [u8],
    threads: u32,
    timing: Option<&mut Timing>,
) -> Result<(PlanarInfo, bool), DecodeError> {
    run_borrowed(data, threads, timing, |view, mask, premultiplied| {
        let format = view.format();
        let sample_bytes = format.bytes_per_sample();
        let alpha_len = (view.width() * view.height()) as usize * sample_bytes;
        check_capacity(view.byte_len(), alpha_len, color, alpha)?;
        let info = view.copy_into(color)?;
        if mask.format().bit_depth() == format.bit_depth() {
            mask.copy_into(alpha)?;
        } else {
            let stride = view.width() as usize * sample_bytes;
            for (y, dst) in alpha[..alpha_len].chunks_exact_mut(stride).enumerate() {
                let row = mask.row(0, y).ok_or(DecodeError::Invalid("alpha row"))?;
                let src = row.chunks_exact(mask.format().bytes_per_sample());
                for (target, source) in dst.chunks_exact_mut(sample_bytes).zip(src) {
                    let sample = match source {
                        [v] => u16::from(*v),
                        _ => u16::from_ne_bytes([source[0], source[1]]),
                    };
                    let code = mask.format().rescale_alpha(sample, format);
                    target.copy_from_slice(&code.to_le_bytes()[..sample_bytes]);
                }
            }
        }
        Ok((info, premultiplied))
    })?
}

/// Write the exact pixels of [`decode_planar_with_alpha`] into reusable slices.
/// Returns separate native color and alpha layouts and the stored
/// premultiplication flag. High-depth samples use little-endian words.
/// Both slices stay unchanged on failure and unused tails remain untouched.
pub fn decode_planar_with_native_alpha_into(
    data: &[u8],
    color: &mut [u8],
    alpha: &mut [u8],
) -> Result<(PlanarInfo, PlanarInfo, bool), DecodeError> {
    decode_planar_with_native_alpha_into_and_threads(data, color, alpha, 1)
}

/// Like [`decode_planar_with_native_alpha_into`], using 1 to 64 threads per decoder.
pub fn decode_planar_with_native_alpha_into_and_threads(
    data: &[u8],
    color: &mut [u8],
    alpha: &mut [u8],
    threads: u32,
) -> Result<(PlanarInfo, PlanarInfo, bool), DecodeError> {
    with_decoded_alpha_planes_with_threads(data, threads, |view, mask, premultiplied| {
        check_capacity(view.byte_len(), mask.byte_len(), color, alpha)?;
        Ok((
            view.copy_into(color)?,
            mask.copy_into(alpha)?,
            premultiplied,
        ))
    })?
}

// Adapters validate both layouts before lending either view. Check both
// destinations before copying any row, reporting the color requirement first.
fn check_capacity(
    color_len: usize,
    alpha_len: usize,
    color: &[u8],
    alpha: &[u8],
) -> Result<(), DecodeError> {
    for (required, available) in [(color_len, color.len()), (alpha_len, alpha.len())] {
        if available < required {
            return Err(DecodeError::OutputTooSmall { required });
        }
    }
    Ok(())
}

/// Borrow the native color and coverage planes while both decoders are
/// alive. The final argument indicates premultiplication. The views use
/// native byte order, may have different depths and cannot escape the callback.
pub fn with_decoded_alpha_planes<T>(
    data: &[u8],
    consume: impl FnOnce(PlaneView<'_>, PlaneView<'_>, bool) -> T,
) -> Result<T, DecodeError> {
    with_decoded_alpha_planes_with_threads(data, 1, consume)
}

/// Like [`with_decoded_alpha_planes`] with a budget of 1 to 64 threads per decoder.
pub fn with_decoded_alpha_planes_with_threads<T>(
    data: &[u8],
    threads: u32,
    consume: impl FnOnce(PlaneView<'_>, PlaneView<'_>, bool) -> T,
) -> Result<T, DecodeError> {
    run_borrowed(data, threads, None, consume)
}

pub fn run_borrowed<T>(
    data: &[u8],
    threads: u32,
    timing: Option<&mut Timing>,
    consume: impl FnOnce(PlaneView<'_>, PlaneView<'_>, bool) -> T,
) -> Result<T, DecodeError> {
    with_native_alpha(data, None, threads, timing, consume)
}

fn with_native_alpha<T>(
    data: &[u8],
    id: Option<u32>,
    threads: u32,
    mut timing: Option<&mut Timing>,
    consume: impl FnOnce(PlaneView<'_>, PlaneView<'_>, bool) -> T,
) -> Result<T, DecodeError> {
    let index = alpha_index(data, threads)?;
    if let Some((color, mask, prem)) =
        crate::alpha_grid::planar(&index, id, threads, timing.as_deref_mut())?
    {
        use crate::{Format, grid::chroma::Native};
        let format = match mask.format.bit_depth() {
            8 => Format::I400,
            10 => Format::I400p10,
            12 => Format::I400p12,
            _ => return Err(DecodeError::Invalid("grid alpha depth")),
        };
        let mask = Native::new(PlanarImage {
            width: mask.width,
            height: mask.height,
            source_color: mask.color,
            bytes: mask.bytes,
            format,
        });
        let color = Native::new(color);
        return Ok(consume(color.view(), mask.view(), prem));
    }
    with_alpha(index, id, threads, timing, |view, mask, premultiplied| {
        let mask = mask.ok_or(DecodeError::Unsupported("missing alpha image"))?;
        if mask.format().plane_count() != 1 {
            return Err(DecodeError::Unsupported("non-monochrome alpha"));
        }
        Ok(consume(view, mask, premultiplied))
    })
}

/// Decode to RGBA words with the stored premultiplication flag. Choose
/// [`WideFormat::RgbaLe`] or [`WideFormat::RgbaBe`]. Opaque images get full
/// coverage. The default [`AlphaPrecision::Preserve`] uses the greatest of
/// 10, the colour depth and the original alpha depth. Read [`WideImage::bit_depth`]
/// for the effective depth shared by all four channels.
pub fn decode_wide_rgba(data: &[u8], format: WideFormat) -> Result<(WideImage, bool), DecodeError> {
    decode_wide_rgba_with_precision(data, format, AlphaPrecision::default())
}

/// Like [`decode_wide_rgba`] with an explicit policy. Choose
/// [`AlphaPrecision::Libheif`] for the original colour-based depth and
/// coverage conversion. Neither mode changes the premultiplication flag.
pub fn decode_wide_rgba_with_precision(
    data: &[u8],
    format: WideFormat,
    precision: AlphaPrecision,
) -> Result<(WideImage, bool), DecodeError> {
    decode_wide_rgba_with_threads_and_precision(data, format, 1, precision)
}

/// Like [`decode_wide_rgba`] for the image selected by ID.
pub fn decode_item_wide_rgba(
    data: &[u8],
    id: u32,
    format: WideFormat,
) -> Result<(WideImage, bool), DecodeError> {
    decode_item_wide_rgba_with_precision(data, id, format, AlphaPrecision::default())
}

/// Like [`decode_item_wide_rgba`] with an explicit precision policy.
pub fn decode_item_wide_rgba_with_precision(
    data: &[u8],
    id: u32,
    format: WideFormat,
    precision: AlphaPrecision,
) -> Result<(WideImage, bool), DecodeError> {
    wide_rgba(data, Some(id), format, 1, precision)
}

/// Like [`decode_wide_rgba`] with 1 to 64 threads per decoder.
pub fn decode_wide_rgba_with_threads(
    data: &[u8],
    format: WideFormat,
    threads: u32,
) -> Result<(WideImage, bool), DecodeError> {
    decode_wide_rgba_with_threads_and_precision(data, format, threads, AlphaPrecision::default())
}

/// Like [`decode_wide_rgba_with_precision`] with 1 to 64 threads per decoder.
pub fn decode_wide_rgba_with_threads_and_precision(
    data: &[u8],
    format: WideFormat,
    threads: u32,
    precision: AlphaPrecision,
) -> Result<(WideImage, bool), DecodeError> {
    wide_rgba(data, None, format, threads, precision)
}

fn wide_rgba(
    data: &[u8],
    id: Option<u32>,
    format: WideFormat,
    threads: u32,
    precision: AlphaPrecision,
) -> Result<(WideImage, bool), DecodeError> {
    if !matches!(format, WideFormat::RgbaLe | WideFormat::RgbaBe) {
        return Err(DecodeError::Invalid("wide RGBA format"));
    }
    let index = alpha_index(data, threads)?;
    wide_rgba_indexed(index, id, format, threads, precision)
}

// The ISO presentation reader has checked the brand and thread budget
// and parsed all associations before choosing the base rendition.
pub(super) fn wide_rgba_indexed(
    index: ImageIndex<'_>,
    id: Option<u32>,
    format: WideFormat,
    threads: u32,
    precision: AlphaPrecision,
) -> Result<(WideImage, bool), DecodeError> {
    if let Some(d) = crate::OverlayDecoder::selected(&index, id.unwrap_or(index.primary_id()))? {
        return Ok((d.decode_wide_with_threads(format, threads)?, false));
    }
    let convert = |view: PlaneView<'_>, mask: Option<PlaneView<'_>>, prem| {
        let image = if let Some(mask) = mask {
            view.to_wide_rgba_with_precision(format, &mask, precision)?
        } else if cfg!(heif_av1) {
            view.to_avif_wide_rgb(format)?
        } else {
            view.to_wide_rgb(format)?
        };
        Ok((image, prem))
    };
    if let Some(nested) = crate::alpha_grid::Nested::decode(&index, id, threads, None)? {
        return nested.views(convert);
    }
    if let Some(d) = crate::DerivedDecoder::selected(&index, id.unwrap_or(index.primary_id()))? {
        return Ok((d.decode_wide_with_threads(format, threads)?, false));
    }
    if let Some(result) = crate::alpha_grid::wide(&index, id, threads, format, precision)? {
        return Ok(result);
    }
    with_alpha(index, id, threads, None, convert)
}

pub(crate) fn alpha_index(data: &[u8], threads: u32) -> Result<ImageIndex<'_>, DecodeError> {
    if !(1..=64).contains(&threads) {
        return Err(DecodeError::Invalid("thread count"));
    }
    check_brand(data)?;
    ImageIndex::parse(data).map_err(DecodeError::Container)
}

fn alpha_items<'a>(
    index: &ImageIndex<'a>,
    id: Option<u32>,
) -> Result<(PrimaryItem<'a>, Option<PrimaryItem<'a>>, bool), DecodeError> {
    use DecodeError::{Container, Unsupported};
    let id = id.unwrap_or_else(|| index.primary_id());
    let color = index.resolve(id).map_err(Container)?;
    // Typed lookup checks every linked role and validates the reverse prem
    // link before reading any auxiliary bitstream.
    let alpha_id = index.alpha_image_id(id).map_err(Container)?;
    let premultiplied = index
        .references()
        .any(|r| r.from == id && &r.kind == b"prem");
    let alpha = if let Some(id) = alpha_id {
        let item = index.resolve(id).map_err(Container)?;
        if item.has_auxiliary || item.kind != color.kind {
            return Err(Unsupported("dependent or mixed-codec alpha image"));
        }
        Some(item)
    } else {
        None
    };
    Ok((color, alpha, premultiplied))
}

fn with_alpha<T>(
    index: ImageIndex<'_>,
    id: Option<u32>,
    threads: u32,
    timing: Option<&mut Timing>,
    consume: impl FnOnce(PlaneView<'_>, Option<PlaneView<'_>>, bool) -> Result<T, DecodeError>,
) -> Result<T, DecodeError> {
    with_alpha_observed(index, id, threads, timing, None, consume)
}

fn with_alpha_observed<T>(
    index: ImageIndex<'_>,
    id: Option<u32>,
    threads: u32,
    mut timing: Option<&mut Timing>,
    observer: Option<&dyn heif_pixels::GridProgress>,
    consume: impl FnOnce(PlaneView<'_>, Option<PlaneView<'_>>, bool) -> Result<T, DecodeError>,
) -> Result<T, DecodeError> {
    use DecodeError::Unsupported;
    let (mut color, alpha, premultiplied) = alpha_items(&index, id)?;
    // Expose the original signal to the warning collector, then put the
    // override back on the borrowed view. No second decode or plane copy.
    let profile = if observer.is_some() {
        color.color.take()
    } else {
        None
    };
    // alpha_items has already checked auxC, auxl and prem. A few AV1
    // plugins expand monochrome input to 4:2:0. Keep other roles unchanged.
    let consume = |mut view: PlaneView<'_>, mask: Option<PlaneView<'_>>, prem| {
        if let Some(events) = observer {
            events.color_signal(view.source_color());
            view = view.with_container_color(profile);
        }
        consume(
            view,
            mask.map(|a| {
                if cfg!(heif_av1) && a.format().chroma_id() == 1 {
                    a.luma()
                } else {
                    a
                }
            }),
            prem,
        )
    };
    if crate::transform::required(&color)
        || alpha.as_ref().is_some_and(|a| {
            crate::transform::required(a) || (color.width, color.height) != (a.width, a.height)
        })
    {
        return super::transform::with_alpha(
            &index,
            color,
            alpha,
            premultiplied,
            threads,
            timing,
            consume,
        );
    }
    drop(index);
    // Both frame views are callback-scoped. The color decoder still owns
    // its timer while its callback runs; add the other decoder separately.
    let mut aux_time = Timing::default();
    let aux_timer = timing.is_some().then_some(&mut aux_time);
    let result = with_coded(color, threads, timing.as_deref_mut(), |picture| {
        let view = picture.view();
        if let Some(alpha) = alpha {
            with_coded(alpha, threads, aux_timer, |mask| {
                let a = mask.view();
                if (a.width(), a.height()) != (view.width(), view.height()) {
                    return Err(Unsupported("alpha dimensions"));
                }
                consume(view, Some(a), premultiplied)
            })?
        } else {
            consume(view, None, false)
        }
    })?;
    if let Some(t) = timing {
        t.ns += aux_time.ns;
        t.calls += aux_time.calls;
    }
    result
}

#[cfg(all(test, feature = "encode"))]
mod tests {
    use super::*;
    use crate::{EncodeMode, Format, encode_lossless, encode_planar};
    use heif_core::ImageCollection;

    // Turn a known role into a custom type without changing box sizes or
    // touching compressed bytes.
    fn change_type(data: &mut [u8], child: u32) {
        let ty = ImageIndex::parse(data)
            .unwrap()
            .auxiliary_type(child)
            .unwrap();
        let offset = ty.as_ptr().addr() - data.as_ptr().addr();
        data[offset + ty.len() - 1] = b'x';
    }

    #[test]
    fn mixed_alpha_preserves_native_planes_and_respects_output_capacity() {
        use crate::{AlphaOptions, encode_planar_with_alpha_depth};
        use Format::{I400, I400p10, I400p12, I420, I420p10, I420p12};
        for (format, mask) in [
            (I420, I400p10),
            (I420, I400p12),
            (I420p10, I400),
            (I420p10, I400p12),
            (I420p12, I400),
            (I420p12, I400p10),
        ] {
            // Include an aligned high-depth color picture whose decoder
            // scratch allocation cannot be reused for an 8-bit alpha plane.
            let (width, height) = if (format, mask) == (I420p10, I400) {
                (512, 256)
            } else {
                (64, 64)
            };
            let source = PlanarImage {
                width,
                height,
                source_color: heif_pixels::ENCODE_COLOR,
                format,
                bytes: vec![0; PlanarInfo::required_bytes(width, height, format).unwrap()],
            };
            let depth = mask.bit_depth();
            let max = (1u16 << depth) - 1;
            let samples = (0..width * height).map(|i| i as u16 & max);
            let pack = |v: u16, f: Format| v.to_le_bytes().into_iter().take(f.bytes_per_sample());
            let native: Vec<_> = samples.clone().flat_map(|v| pack(v, mask)).collect();
            let options = AlphaOptions {
                threads: Some(1),
                premultiplied: depth > format.bit_depth(),
                ..AlphaOptions::new(EncodeMode::Lossless)
            };
            let data = encode_planar_with_alpha_depth(&source, &native, depth, options).unwrap();
            let decoded = decode_planar_with_alpha(&data).unwrap();
            assert_eq!(decoded.alpha_bit_depth, depth);
            assert_eq!(decoded.alpha, native);
            assert_eq!(decoded.color.bytes, source.bytes);
            assert_eq!(decoded.premultiplied, options.premultiplied);

            let mut color = vec![0xa5; source.bytes.len() + 1];
            let mut alpha = vec![0xa5; native.len() + 1];
            let short = &mut alpha[..native.len() - 1];
            assert_eq!(
                decode_planar_with_native_alpha_into(&data, &mut color, short).unwrap_err(),
                DecodeError::OutputTooSmall {
                    required: native.len()
                }
            );
            assert!(color.iter().chain(&alpha).all(|&v| v == 0xa5));
            let (c, a, prem) =
                decode_planar_with_native_alpha_into_and_threads(&data, &mut color, &mut alpha, 2)
                    .unwrap();
            assert_eq!(
                (c.format, a.format, prem),
                (format, mask, options.premultiplied)
            );
            assert_eq!(color[..c.byte_len], source.bytes);
            assert_eq!(alpha[..a.byte_len], native);
            assert_eq!((color[c.byte_len], alpha[a.byte_len]), (0xa5, 0xa5));

            let matched: Vec<_> = samples
                .flat_map(|v| pack(mask.rescale_alpha(v, format), format))
                .collect();
            let mut alpha = vec![0x37; matched.len() + 1];
            color.fill(0x37);
            assert_eq!(
                decode_planar_with_alpha_into(&data, &mut color, &mut alpha[..matched.len() - 1])
                    .unwrap_err(),
                DecodeError::OutputTooSmall {
                    required: matched.len()
                }
            );
            assert!(color.iter().chain(&alpha).all(|&v| v == 0x37));
            let (info, prem) =
                decode_planar_with_alpha_into(&data, &mut color, &mut alpha).unwrap();
            assert_eq!((info, prem), (c, options.premultiplied));
            assert_eq!(alpha[..matched.len()], matched);
            assert_eq!((color[c.byte_len], alpha[matched.len()]), (0x37, 0x37));
        }
    }

    #[test]
    fn transformed_depth_preserves_precision_and_does_not_supply_alpha() {
        use crate::{AlphaOptions, GridTransform, encode_planar_with_alpha_and_transforms};
        let color = PlanarImage {
            width: 80,
            height: 64,
            format: Format::I400,
            source_color: heif_pixels::ENCODE_COLOR,
            bytes: vec![27; 80 * 64],
        };
        let samples: Vec<_> = (0..80 * 64u16)
            .flat_map(|n| (n & 1023).to_le_bytes())
            .collect();
        let mut data = encode_planar_with_alpha_and_transforms(
            &color,
            &samples,
            10,
            AlphaOptions::new(EncodeMode::Lossless),
            &[
                GridTransform::Rotate(3),
                GridTransform::Crop {
                    left: 3,
                    top: 1,
                    width: 51,
                    height: 63,
                },
            ],
        )
        .unwrap();
        // Change only the auxiliary role, retaining the depth item's own
        // ordered properties, its 10-bit payload and its link to item 1.
        let ty = ImageIndex::parse(&data).unwrap().auxiliary_type(2).unwrap();
        let end = ty.as_ptr().addr() - data.as_ptr().addr() + ty.len();
        let role: &[u8] = if cfg!(heif_av1) { b"depth" } else { b"2" };
        data[end - role.len()..end].copy_from_slice(role);

        let depth = decode_depth(&data, 1).unwrap();
        assert_eq!(
            (depth.width, depth.height, depth.format),
            (51, 63, Format::I400p10)
        );
        for (i, pixel) in depth.bytes.chunks_exact(2).enumerate() {
            let src = (63 - (3 + i % 51)) * 80 + 1 + i / 51;
            assert_eq!(pixel, &samples[2 * src..2 * src + 2]);
        }
        let missing = DecodeError::Unsupported("missing alpha image");
        assert_eq!(decode_planar_with_alpha(&data).unwrap_err(), missing);
        assert_eq!(
            decode_item_planar_with_alpha(&data, 1).unwrap_err(),
            missing
        );
        assert_eq!(with_decoded_alpha_planes(&data, |_, _, _| ()), Err(missing));
    }

    #[test]
    fn depth_preserves_non_monochrome_samples() {
        let source = PlanarImage {
            width: 64,
            height: 64,
            format: Format::I444,
            source_color: heif_pixels::ENCODE_COLOR,
            bytes: (0..3 * 64 * 64).map(|i| (i * 47) as u8).collect(),
        };
        let color = encode_lossless(&[23; 96 * 80 * 3], 96, 80).unwrap();
        let multichannel = encode_planar(&source, EncodeMode::Lossless).unwrap();
        let mono = PlanarImage {
            format: Format::I400,
            bytes: vec![127; 64 * 64],
            ..source
        };
        let mask = encode_planar(&mono, EncodeMode::Lossless).unwrap();
        let mut images = ImageCollection::new(&[&color, &mask, &multichannel], 1).unwrap();
        images.set_depth(2, 1).unwrap();
        let mut data = images.write().unwrap();
        // The writer only emits monochrome depth. Reuse item 3's extent,
        // configuration and pixi, keeping item 2's depth auxC and geometry.
        // Item 1 has different dimensions and pixels from the depth map.
        let offset = |tag: &[u8]| data.windows(4).position(|p| p == tag).unwrap() + 4;
        let iloc = offset(b"iloc") + 8;
        let first = offset(b"ipma") + 8 + 3;
        let second = first + data[first - 1] as usize + 3;
        let third = second + data[second - 1] as usize + 3;
        data[second] = data[third];
        data[second + 2] = data[third + 3];
        data.copy_within(iloc + 36 + 4..iloc + 54, iloc + 18 + 4);
        let depth = decode_depth(&data, 1).unwrap();
        assert_eq!((depth.width, depth.height), (64, 64));
        assert_eq!(depth.format, Format::I444);
        assert_eq!(depth.bytes, source.bytes);
    }

    #[cfg(heif_av1)]
    #[test]
    fn typed_420_alpha_keeps_only_luma() {
        // Simulate the libheif rav1e and SVT plugins converting coverage
        // to YUV. Preserve the explicit role and point it at a 4:2:0 item.
        let mut image = PlanarImage {
            width: 64,
            height: 64,
            source_color: heif_pixels::ENCODE_COLOR,
            format: Format::I400,
            bytes: (0..4096).map(|i| i as u8).collect(),
        };
        let mask = encode_planar(&image, EncodeMode::Lossless).unwrap();
        image.format = Format::I420;
        image.bytes.resize(6144, 128);
        let color = encode_planar(&image, EncodeMode::Lossless).unwrap();
        let mut images = ImageCollection::new(&[&color, &mask, &color], 1).unwrap();
        images.set_alpha(2, 1, false).unwrap();
        let mut data = images.write().unwrap();
        let offset = |tag: &[u8]| data.windows(4).position(|p| p == tag).unwrap() + 4;
        let iloc = offset(b"iloc") + 8;
        let first = offset(b"ipma") + 8 + 3;
        let second = first + data[first - 1] as usize + 3;
        let third = second + data[second - 1] as usize + 3;
        data[second] = data[third];
        data[second + 2] = data[third + 3];
        data.copy_within(iloc + 36 + 4..iloc + 54, iloc + 18 + 4);
        let actual = decode_planar_with_alpha(&data).unwrap();
        assert_eq!(actual.alpha, image.bytes[..4096]);
        let mut coverage = vec![0; 4096];
        let mut pixels = vec![0; 6144];
        decode_planar_with_native_alpha_into(&data, &mut pixels, &mut coverage).unwrap();
        assert_eq!(pixels, image.bytes);
        assert_eq!(coverage, actual.alpha);
        let rgba = decode_rgba(&data).unwrap();
        assert!(rgba.rgba.chunks_exact(4).map(|p| p[3]).eq(coverage));
        change_type(&mut data, 2);
        assert!(decode_planar_with_alpha(&data).is_err());
    }

    #[test]
    fn coverage_uses_only_the_alpha_child() {
        let color = encode_lossless(&[0; 64 * 64 * 3], 64, 64).unwrap();
        let samples = PlanarImage {
            width: 64,
            height: 64,
            format: Format::I400,
            source_color: heif_pixels::ENCODE_COLOR,
            bytes: (0..64 * 64).map(|i| i as u8).collect(),
        };
        let mask = encode_planar(&samples, EncodeMode::Lossless).unwrap();
        let mut images = ImageCollection::new(&[&color, &mask, &mask], 1).unwrap();
        images.set_depth(2, 1).unwrap();
        let mut data = images.write().unwrap();
        assert_eq!(decode_depth(&data, 1).unwrap().bytes, samples.bytes);
        for custom in [false, true] {
            if custom {
                change_type(&mut data, 2);
                assert!(decode_depth(&data, 1).is_err());
            }
            assert!(crate::decode(&data).unwrap().rgb.iter().all(|&v| v == 0));
            assert!(crate::decode_item_planar(&data, 1).is_ok());
            assert!(crate::with_decoded_planes(&data, |_| ()).is_ok());
            assert!(decode_planar_with_alpha(&data).is_err());
            let rgba = decode_rgba(&data).unwrap();
            assert!(!rgba.premultiplied);
            assert!(rgba.rgba.chunks_exact(4).all(|p| p[3] == 255));
            let (wide, prem) = decode_wide_rgba(&data, WideFormat::RgbaLe).unwrap();
            assert!(!prem);
            assert!(wide.bytes.chunks_exact(8).all(|p| p[6..] == [255, 3]));
        }

        images.set_alpha(3, 1, true).unwrap();
        let mut data = images.write().unwrap();
        for custom in [false, true] {
            if custom {
                change_type(&mut data, 2);
            }
            assert!(crate::decode(&data).is_err());
            assert!(crate::decode_item(&data, 1).is_err());
            assert!(crate::decode_item_planar(&data, 1).is_err());
            assert!(crate::decode_wide(&data, WideFormat::RgbaLe).is_err());
            assert!(crate::with_decoded_planes(&data, |_| ()).is_err());
            let rgba = decode_item_rgba(&data, 1).unwrap();
            assert!(rgba.premultiplied);
            assert!(
                rgba.rgba
                    .chunks_exact(4)
                    .map(|p| p[3])
                    .eq(samples.bytes.iter().copied())
            );
            let native = decode_item_planar_with_alpha(&data, 1).unwrap();
            assert!(native.premultiplied);
            assert_eq!(native.alpha, samples.bytes);
            let mut rgb = vec![0; native.color.bytes.len()];
            let mut alpha = vec![0; samples.bytes.len()];
            assert!(
                decode_planar_with_alpha_into(&data, &mut rgb, &mut alpha)
                    .unwrap()
                    .1
            );
            assert_eq!(alpha, samples.bytes);
            assert_eq!(rgb, native.color.bytes);
            assert!(
                with_decoded_alpha_planes(&data, |_, mask, prem| {
                    prem && mask.to_planar().unwrap().bytes == samples.bytes
                })
                .unwrap()
            );
        }

        // The reverse prem link now points to a non-alpha child. Returning
        // an opaque image would silently misinterpret premultiplied samples.
        change_type(&mut data, 3);
        assert!(crate::decode(&data).is_err());
        assert!(decode_rgba(&data).is_err());
        assert!(decode_item_wide_rgba(&data, 1, WideFormat::RgbaLe).is_err());
        assert!(decode_planar_with_alpha(&data).is_err());
        assert!(decode_item_rgba(&data, 99).is_err());
    }
}
