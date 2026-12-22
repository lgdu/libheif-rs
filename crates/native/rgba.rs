// SPDX-License-Identifier: LGPL-3.0-or-later
//! Shared alpha resolution for the two static-image adapters.
use super::{DecodeError, RgbaImage, check_brand, with_coded};
use heif_core::ImageIndex;

/// Decode an 8-bit primary picture with an optional same-codec alpha image.
/// Missing alpha yields 255. Premultiplied samples are returned as stored.
pub fn decode_rgba(data: &[u8]) -> Result<RgbaImage, DecodeError> {
    decode_rgba_with_threads(data, 1)
}

/// Like [`decode_rgba`], using 1 to 64 threads per decoder. The primary frame
/// stays live while the alpha image is decoded. Only one level is followed.
pub fn decode_rgba_with_threads(data: &[u8], threads: u32) -> Result<RgbaImage, DecodeError> {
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
    // Both frame views are callback-scoped. Neither needs a packed copy.
    with_coded(color, threads, None, |picture| {
        let view = picture.view();
        if view.format().bit_depth() != 8 {
            return Err(Unsupported("RGBA8 source depth"));
        }
        if let Some(alpha) = alpha {
            with_coded(alpha, threads, None, |mask| {
                let a = mask.view();
                if a.format().bit_depth() != 8 {
                    return Err(Unsupported("alpha depth"));
                }
                if (a.width(), a.height()) != (view.width(), view.height()) {
                    return Err(Unsupported("alpha dimensions"));
                }
                view.to_rgba8(Some(&a), premultiplied)
                    .map_err(DecodeError::from)
            })?
        } else {
            view.to_rgba8(None, false).map_err(DecodeError::from)
        }
    })?
}
