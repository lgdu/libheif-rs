// SPDX-License-Identifier: LGPL-3.0-or-later
//! Shared alpha resolution for the two static-image adapters.
use super::{
    AlphaImage, DecodeError, PlanarInfo, PlaneView, RgbaImage, WideFormat, WideImage, check_brand,
    native::Timing, with_coded,
};
use heif_core::ImageIndex;

/// Decode an 8-bit primary picture with an optional same-codec alpha image.
/// Missing alpha yields 255. Premultiplied samples are returned as stored.
pub fn decode_rgba(data: &[u8]) -> Result<RgbaImage, DecodeError> {
    decode_rgba_with_threads(data, 1)
}

/// Like [`decode_rgba`], using 1 to 64 threads per decoder. The primary frame
/// stays live while the alpha image is decoded. Only one level is followed.
pub fn decode_rgba_with_threads(data: &[u8], threads: u32) -> Result<RgbaImage, DecodeError> {
    run(data, threads, None)
}

pub fn run(
    data: &[u8],
    threads: u32,
    timing: Option<&mut Timing>,
) -> Result<RgbaImage, DecodeError> {
    with_alpha(data, threads, timing, |view, mask, premultiplied| {
        if view.format().bit_depth() != 8 {
            return Err(DecodeError::Unsupported("RGBA8 source depth"));
        }
        view.to_rgba8(mask.as_ref(), premultiplied)
            .map_err(DecodeError::from)
    })
}

/// Decode an image with a same-depth, same-size monochrome alpha auxiliary.
/// This operation requires a stored alpha plane. For an opaque image use
/// [`super::decode_planar`]. No alpha premultiplication is performed.
pub fn decode_planar_with_alpha(data: &[u8]) -> Result<AlphaImage, DecodeError> {
    decode_planar_with_alpha_and_threads(data, 1)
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
    run_borrowed(data, threads, timing, |view, mask, premultiplied| {
        Ok(AlphaImage {
            color: view.to_planar()?,
            alpha: mask.to_planar()?.bytes,
            premultiplied,
        })
    })?
}

/// Decode the same bytes as [`decode_planar_with_alpha`] into reusable slices.
/// Returns the color layout and the stored premultiplication flag. Alpha uses
/// one full-resolution sample per pixel at the color depth. Both outputs use
/// little-endian words for 10- and 12-bit samples.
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
        // The adapters validate every plane's layout before lending either
        // view. Check both destinations before copying the first visible row.
        for (required, available) in [
            (view.byte_len(), color.len()),
            (mask.byte_len(), alpha.len()),
        ] {
            if available < required {
                return Err(DecodeError::OutputTooSmall { required });
            }
        }
        let info = view.copy_into(color)?;
        mask.copy_into(alpha)?;
        Ok((info, premultiplied))
    })?
}

/// Borrow the native color and coverage planes while both decoders are
/// alive. The final argument indicates premultiplication. The views use
/// native byte order and cannot escape the callback.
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
    with_alpha(data, threads, timing, |view, mask, premultiplied| {
        let mask = mask.ok_or(DecodeError::Unsupported("missing alpha image"))?;
        if mask.format().plane_count() != 1 {
            return Err(DecodeError::Unsupported("non-monochrome alpha"));
        }
        Ok(consume(view, mask, premultiplied))
    })
}

/// Decode to RGBA words with the stored premultiplication flag. Choose
/// [`WideFormat::RgbaLe`] or [`WideFormat::RgbaBe`]. Opaque images get full
/// coverage. 8-bit inputs expand to 10 bits; 10/12-bit inputs keep their depth.
pub fn decode_wide_rgba(data: &[u8], format: WideFormat) -> Result<(WideImage, bool), DecodeError> {
    decode_wide_rgba_with_threads(data, format, 1)
}

/// Like [`decode_wide_rgba`] with 1 to 64 threads per decoder.
pub fn decode_wide_rgba_with_threads(
    data: &[u8],
    format: WideFormat,
    threads: u32,
) -> Result<(WideImage, bool), DecodeError> {
    if !matches!(format, WideFormat::RgbaLe | WideFormat::RgbaBe) {
        return Err(DecodeError::Invalid("wide RGBA format"));
    }
    with_alpha(data, threads, None, |view, mask, premultiplied| {
        let image = if let Some(mask) = mask {
            view.to_wide_rgba(format, &mask)?
        } else {
            view.to_wide_rgb(format)?
        };
        Ok((image, premultiplied))
    })
}

fn with_alpha<T>(
    data: &[u8],
    threads: u32,
    mut timing: Option<&mut Timing>,
    consume: impl FnOnce(PlaneView<'_>, Option<PlaneView<'_>>, bool) -> Result<T, DecodeError>,
) -> Result<T, DecodeError> {
    use DecodeError::{Container, Invalid, Unsupported};
    if !(1..=64).contains(&threads) {
        return Err(Invalid("thread count"));
    }
    check_brand(data)?;
    let index = ImageIndex::parse(data).map_err(Container)?;
    let color = index.primary().map_err(Container)?;
    let mut refs = index.auxiliary_images(color.id);
    let alpha_id = refs.next();
    if refs.next().is_some() {
        return Err(Unsupported("multiple auxiliary images"));
    }
    let mut prem = index
        .references()
        .filter(|r| r.from == color.id && &r.kind == b"prem");
    let premultiplied = if let Some(r) = prem.next() {
        if Some(r.to) != alpha_id || prem.next().is_some() {
            return Err(Invalid("premultiplied alpha reference"));
        }
        true
    } else {
        false
    };
    let alpha = if let Some(id) = alpha_id {
        let item = index.resolve(id).map_err(Container)?;
        if item.has_auxiliary || item.kind != color.kind {
            return Err(Unsupported("dependent or mixed-codec alpha image"));
        }
        match item.auxiliary_type {
            Some(
                b"urn:mpeg:hevc:2015:auxid:1"
                | b"urn:mpeg:avc:2015:auxid:1"
                | b"urn:mpeg:mpegB:cicp:systems:auxiliary:alpha",
            ) => {}
            Some(_) => return Err(Unsupported("auxiliary type")),
            None => return Err(Invalid("missing auxiliary type")),
        }
        Some(item)
    } else {
        None
    };
    // Both frame views are callback-scoped. The color decoder still owns
    // its timer while its callback runs; add the other decoder separately.
    let mut aux_time = Timing::default();
    let aux_timer = timing.is_some().then_some(&mut aux_time);
    let result = with_coded(color, threads, timing.as_deref_mut(), |picture| {
        let view = picture.view();
        if let Some(alpha) = alpha {
            with_coded(alpha, threads, aux_timer, |mask| {
                let a = mask.view();
                if a.format().bit_depth() != view.format().bit_depth() {
                    return Err(Unsupported("alpha depth"));
                }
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
