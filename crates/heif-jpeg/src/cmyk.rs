// SPDX-License-Identifier: LGPL-3.0-or-later
//! Retain the K plate and the original device profile, separately from
//! the fast, unmanaged three-plane JPEG API.
use crate::{ColorModel, DecoderBackend, Error, Result, heif_rs_jpeg_read, packet};
use heif_core::ImageIndex;

mod profile;
pub use profile::{InkBlackPoint, InkIntent, InkProfile};

/// Polarity of four-component JPEG samples after any YCCK transform.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum CmykPolarity {
    /// Require APP14. Neither the CMYK component IDs nor the ICC profile
    /// specify polarity in a JPEG without that marker.
    #[default]
    RequireAdobe,
    /// 255 encodes no ink. Used by Adobe, including YCCK.
    Inverted,
    /// 0 encodes no ink. Use for a known, non-inverted source.
    Coverage,
}

/// Interleaved device CMYK8. Zero always denotes no ink. K is never alpha.
#[derive(Debug)]
pub struct CmykImage {
    pub width: u32,
    pub height: u32,
    pub model: ColorModel,
    pub inks: Vec<u8>,
    /// Reassembled APP2 profile or the identical HEIF item profile. No
    /// colour model or rendering intent is inferred from its presence.
    pub icc_profile: Option<Vec<u8>>,
}

impl CmykImage {
    /// Convert all four plates to interleaved sRGB8 using the attached
    /// device profile. Missing or unsupported tables return an error.
    pub fn to_srgb(&self, intent: InkIntent) -> Result<Vec<u8>> {
        let profile = self
            .icc_profile
            .as_deref()
            .ok_or(Error::Invalid("missing CMYK ICC profile"))?;
        let pixels = u64::from(self.width) * u64::from(self.height);
        if pixels == 0
            || pixels > u64::from(crate::MAX_PIXELS)
            || self.inks.len() != pixels as usize * 4
        {
            return Err(Error::Invalid("CMYK raster"));
        }
        InkProfile::parse(profile, intent)?.to_srgb(&self.inks)
    }
}

// JPEG ICC APP2 fields use one-based ordinals, not file order. A profile can
// be split across an abbreviated packet and a separate jpgC prefix.
#[derive(Default)]
struct Parts<'a> {
    slots: Vec<Option<&'a [u8]>>,
    bytes: usize,
}
impl<'a> Parts<'a> {
    fn push(&mut self, data: &'a [u8]) -> Result<()> {
        let [index, count, payload @ ..] = data else {
            return Err(Error::Invalid("short JPEG ICC marker"));
        };
        if *index == 0 || index > count || payload.is_empty() {
            return Err(Error::Invalid("JPEG ICC numbering"));
        }
        if self.slots.is_empty() {
            self.slots.resize(usize::from(*count), None);
        }
        if self.slots.len() != usize::from(*count)
            || self.slots[usize::from(*index) - 1]
                .replace(payload)
                .is_some()
        {
            return Err(Error::Invalid("inconsistent JPEG ICC markers"));
        }
        self.bytes += payload.len();
        Ok(())
    }
    fn finish(self, container: Option<&[u8]>) -> Result<Option<Vec<u8>>> {
        if self.slots.is_empty() && container.is_none() {
            return Ok(None);
        }
        let mut profile = Vec::new();
        let n = if self.slots.is_empty() {
            container.map_or(0, <[u8]>::len)
        } else {
            self.bytes
        };
        if n > 16 << 20 {
            return Err(Error::Limit);
        }
        profile.try_reserve_exact(n).map_err(|_| Error::Limit)?;
        if self.slots.is_empty() {
            profile.extend_from_slice(container.unwrap());
        } else {
            for slot in self.slots {
                profile.extend_from_slice(slot.ok_or(Error::Invalid("missing JPEG ICC segment"))?);
            }
            if container.is_some_and(|p| p != profile) {
                return Err(Error::Invalid("conflicting JPEG and HEIF profiles"));
            }
        }
        Ok(Some(profile))
    }
}

/// Decode one JPEG or Motion JPEG sample to ink coverages using libjpeg-turbo.
/// Supply an empty prefix for standalone files.
pub fn decode_cmyk_packet(
    prefix: &[u8],
    bytes: &[u8],
    size: (u32, u32),
    polarity: CmykPolarity,
) -> Result<CmykImage> {
    read(prefix, bytes, size, polarity, None)
}

/// Decode one untransformed opaque JPEG primary item. The HEIF and JPEG
/// profiles, when both present, must agree byte for byte.
pub fn decode_cmyk(file: &[u8], polarity: CmykPolarity) -> Result<CmykImage> {
    let index = ImageIndex::parse(file)?;
    let item = index.resolve(index.primary_id())?;
    if &item.kind != b"jpeg"
        || item.has_transform
        || item.has_auxiliary
        || item.auxiliary_type.is_some()
    {
        return Err(Error::Unsupported("JPEG primary item or transforms"));
    }
    if item.av1_config.is_some()
        || item.hevc_config.is_some()
        || item
            .pixel_depths
            .is_some_and(|d| !matches!(d.len(), 3 | 4) || d.iter().any(|&v| v != 8))
    {
        return Err(Error::Invalid("JPEG item configuration"));
    }
    let profile = index.rendition_properties(item.id)?.icc_profile;
    read(
        item.jpeg_config.unwrap_or_default(),
        &item.data,
        (item.width, item.height),
        polarity,
        profile,
    )
}

fn read(
    prefix: &[u8],
    bytes: &[u8],
    size: (u32, u32),
    polarity: CmykPolarity,
    container: Option<&[u8]>,
) -> Result<CmykImage> {
    let data = packet::join(prefix, bytes)?;
    let mut parts = Parts::default();
    let limit = heif_core::coded_pixel_limit(size, 64, u64::from(crate::MAX_PIXELS));
    let (header, model) = packet::visit(&data, false, limit, |p| parts.push(p))?;
    if !model.four() {
        return Err(Error::Unsupported("expected CMYK or YCCK"));
    }
    let (w, h) = size;
    if (header.width, header.height) != size {
        return Err(Error::Invalid("JPEG dimensions"));
    }
    let mode = match polarity {
        CmykPolarity::Coverage => 1,
        CmykPolarity::Inverted => 2,
        CmykPolarity::RequireAdobe if model == (ColorModel::Cmyk { adobe: false }) => {
            return Err(Error::Unsupported("unspecified CMYK polarity"));
        }
        CmykPolarity::RequireAdobe => 2,
    };
    let icc_profile = parts.finish(container)?;
    let n = (w as usize)
        .checked_mul(h as usize)
        .and_then(|a| a.checked_mul(4))
        .ok_or(Error::Limit)?;
    let mut inks = Vec::new();
    inks.try_reserve_exact(n).map_err(|_| Error::Limit)?;
    inks.resize(n, 0);
    // SAFETY: the checked JPEG size fits c_ulong and the adapter verifies
    // width, height and four output samples per pixel before writing. Only
    // the two interleaved CMYK modes are used here. The buffers stay live.
    if unsafe {
        heif_rs_jpeg_read(
            data.as_ptr(),
            data.len() as _,
            w,
            h,
            4,
            mode,
            inks.as_mut_ptr(),
        )
    } != 0
    {
        return Err(Error::Backend(DecoderBackend::LibjpegTurbo));
    }
    Ok(CmykImage {
        width: w,
        height: h,
        model,
        inks,
        icc_profile,
    })
}
