// SPDX-License-Identifier: LGPL-3.0-or-later
//! Presentation properties of the base and the rendered ISO 21496-1 variant.
use super::{Invalid, Limit, MAX_BYTES, Result, collection::Properties};
use crate::{HdrMetadata, IsoRendition, RgbIccProfile};

/// Independent colour and display metadata for one visible rendition.
/// The profile is the complete RGB ICC file without a HEIF property prefix.
/// The encoder retains the NCLX coding description and does not transform
/// the input samples to the supplied profile.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct IsoRenditionProperties<'a> {
    pub icc_profile: Option<&'a [u8]>,
    pub hdr: HdrMetadata,
}

/// Metadata on the primary and its tone-mapped rendition. Nothing here is
/// copied to the gain texture, alpha plane or individual tiles.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct IsoPresentation<'a> {
    pub base: IsoRenditionProperties<'a>,
    pub alternate: IsoRenditionProperties<'a>,
    /// Explicitly order the base and visible tone map in an altr group.
    /// None keeps the legacy defaults (alternate first in AVIF, hidden
    /// tone map without a group in HEIC). The base is always the primary.
    pub preferred: Option<IsoRendition>,
}

impl IsoPresentation<'_> {
    /// Check the source profiles before starting expensive pixel work.
    /// Profile interpretation and agreement with the input gamut remain
    /// the caller's responsibility.
    pub fn validate(&self) -> Result<()> {
        let mut bytes = 0usize;
        for icc in [self.base.icc_profile, self.alternate.icc_profile]
            .into_iter()
            .flatten()
        {
            bytes = bytes
                .checked_add(icc.len())
                .and_then(|n| n.checked_add(4))
                .ok_or(Limit)?;
            if bytes > MAX_BYTES {
                return Err(Limit);
            }
            RgbIccProfile::parse(icc).ok_or(Invalid("ISO rendition RGB ICC profile"))?;
        }
        Ok(())
    }

    pub(super) fn encode(self) -> Result<[Fields; 2]> {
        self.validate()?;
        Ok([Fields::new(self.base)?, Fields::new(self.alternate)?])
    }
}

// The property table borrows these payloads until the single output allocation
// is filled. Its usual interning rules cover repeated ICC and HDR properties.
#[derive(Default)]
pub(super) struct Fields {
    icc: Vec<u8>,
    clli: Option<[u8; 4]>,
    mdcv: Option<[u8; 24]>,
}

impl Fields {
    fn new(info: IsoRenditionProperties<'_>) -> Result<Self> {
        let mut icc = Vec::new();
        if let Some(p) = info.icc_profile {
            icc.try_reserve_exact(p.len() + 4).map_err(|_| Limit)?;
            icc.extend_from_slice(b"prof");
            icc.extend_from_slice(p);
        }
        let clli = info.hdr.content_light_level.map(|value| {
            let mut bytes = [0; 4];
            bytes[..2].copy_from_slice(&value.max_content_light_level.to_be_bytes());
            bytes[2..].copy_from_slice(&value.max_pic_average_light_level.to_be_bytes());
            bytes
        });
        let mdcv = info.hdr.mastering_display_colour_volume.map(|m| {
            let mut bytes = [0; 24];
            for (i, xy) in bytes[..12].chunks_exact_mut(4).enumerate() {
                xy[..2].copy_from_slice(&m.display_primaries_x[i].to_be_bytes());
                xy[2..].copy_from_slice(&m.display_primaries_y[i].to_be_bytes());
            }
            bytes[12..14].copy_from_slice(&m.white_point_x.to_be_bytes());
            bytes[14..16].copy_from_slice(&m.white_point_y.to_be_bytes());
            bytes[16..20].copy_from_slice(&m.max_display_mastering_luminance.to_be_bytes());
            bytes[20..].copy_from_slice(&m.min_display_mastering_luminance.to_be_bytes());
            bytes
        });
        Ok(Self { icc, clli, mdcv })
    }

    pub(super) fn attach<'a>(&'a self, table: &mut Properties<'a>) -> Result<[u8; 3]> {
        let mut indices = [0; 3];
        if !self.icc.is_empty() {
            indices[0] = table.field(*b"colr", &self.icc)?;
        }
        if let Some(value) = &self.clli {
            indices[1] = table.field(*b"clli", value)?;
        }
        if let Some(value) = &self.mdcv {
            indices[2] = table.field(*b"mdcv", value)?;
        }
        Ok(indices)
    }
}
