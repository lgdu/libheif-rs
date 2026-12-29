// SPDX-License-Identifier: LGPL-3.0-or-later
//! Static HDR properties carried directly by one HEIF item.
use super::{Error, ImageIndex, Reader, Result, required, visit_associations};
use crate::BoxView;

/// Content light level (`clli`), in cd/m².
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ContentLightLevel {
    /// MaxCLL.
    pub max_content_light_level: u16,
    /// MaxFALL (also called MaxPALL).
    pub max_pic_average_light_level: u16,
}

/// Encoded mastering display colour volume (`mdcv`).
/// Coordinates are in units of 0.00002, luminances in 0.0001 cd/m².
/// Primaries retain their signalled order (usually green, blue, red).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct MasteringDisplayColourVolume {
    pub display_primaries_x: [u16; 3],
    pub display_primaries_y: [u16; 3],
    pub white_point_x: u16,
    pub white_point_y: u16,
    pub max_display_mastering_luminance: u32,
    pub min_display_mastering_luminance: u32,
}

/// CIE 1931 xy coordinates and luminances in cd/m². Zero denotes
/// an unspecified or out-of-range field.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DecodedMasteringDisplayColourVolume {
    pub display_primaries_x: [f32; 3],
    pub display_primaries_y: [f32; 3],
    pub white_point_x: f32,
    pub white_point_y: f32,
    pub max_display_mastering_luminance: f64,
    pub min_display_mastering_luminance: f64,
}

impl MasteringDisplayColourVolume {
    /// Decode each field independently, as in libheif 1.23.7's
    /// `heif_mastering_display_colour_volume_decode`.
    pub fn decode(self) -> DecodedMasteringDisplayColourVolume {
        let x = |n: u16| match n {
            5..=37_000 => (f64::from(n) * 0.00002) as f32,
            _ => 0.0,
        };
        let y = |n: u16| match n {
            5..=42_000 => (f64::from(n) * 0.00002) as f32,
            _ => 0.0,
        };
        DecodedMasteringDisplayColourVolume {
            display_primaries_x: self.display_primaries_x.map(x),
            display_primaries_y: self.display_primaries_y.map(y),
            white_point_x: x(self.white_point_x),
            white_point_y: y(self.white_point_y),
            max_display_mastering_luminance: match self.max_display_mastering_luminance {
                n @ 50_000..=100_000_000 => f64::from(n) * 0.0001,
                _ => 0.0,
            },
            min_display_mastering_luminance: match self.min_display_mastering_luminance {
                n @ 1..=50_000 => f64::from(n) * 0.0001,
                _ => 0.0,
            },
        }
    }
}

/// Static display metadata. An all-zero property is still present.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct HdrMetadata {
    pub content_light_level: Option<ContentLightLevel>,
    pub mastering_display_colour_volume: Option<MasteringDisplayColourVolume>,
}

impl HdrMetadata {
    pub(super) fn read(&mut self, p: BoxView<'_>) -> Result<()> {
        let mut r = Reader(p.payload);
        match &p.kind {
            b"clli" if p.payload.len() == 4 && self.content_light_level.is_none() => {
                self.content_light_level = Some(ContentLightLevel {
                    max_content_light_level: r.uint(2)? as u16,
                    max_pic_average_light_level: r.uint(2)? as u16,
                });
            }
            b"mdcv" if p.payload.len() == 24 && self.mastering_display_colour_volume.is_none() => {
                let mut x = [0; 3];
                let mut y = [0; 3];
                for i in 0..3 {
                    x[i] = r.uint(2)? as u16;
                    y[i] = r.uint(2)? as u16;
                }
                self.mastering_display_colour_volume = Some(MasteringDisplayColourVolume {
                    display_primaries_x: x,
                    display_primaries_y: y,
                    white_point_x: r.uint(2)? as u16,
                    white_point_y: r.uint(2)? as u16,
                    max_display_mastering_luminance: r.uint(4)? as u32,
                    min_display_mastering_luminance: r.uint(4)? as u32,
                });
            }
            b"clli" | b"mdcv" => return Err(Error::Invalid("HDR display metadata")),
            _ => {}
        }
        Ok(())
    }
}

impl<'a> ImageIndex<'a> {
    /// Read the `clli` and `mdcv` properties associated with one unprotected
    /// image or `tmap` item. This does not resolve pixel data, follow references
    /// or merge metadata from tiles, gain maps or codec bitstreams.
    pub fn hdr_metadata(&self, id: u32) -> Result<HdrMetadata> {
        Ok(self.read_display_properties(id, false)?.hdr)
    }

    /// Borrow the ICC data and read the static HDR properties of exactly
    /// one item. This neither inherits metadata nor evaluates an ICC curve.
    pub fn rendition_properties(&self, id: u32) -> Result<crate::IsoRenditionProperties<'a>> {
        self.read_display_properties(id, true)
    }

    fn read_display_properties(
        &self,
        id: u32,
        icc: bool,
    ) -> Result<crate::IsoRenditionProperties<'a>> {
        let item = self.item(id).ok_or(Error::Missing("image item"))?;
        if item.protected || (!item.is_image && &item.kind != b"tmap") {
            return Err(Error::Unsupported("non-image or protected item"));
        }
        let mut metadata = crate::IsoRenditionProperties::default();
        let mut seen = false;
        visit_associations(required(self.meta, b"iprp")?, |current, associations| {
            if current != id {
                return Ok(());
            }
            if seen {
                return Err(Error::Invalid("duplicate primary association"));
            }
            seen = true;
            associations.for_each(|p, _| {
                if icc
                    && &p.kind == b"colr"
                    && (p.payload.starts_with(b"prof") || p.payload.starts_with(b"rICC"))
                {
                    let profile = &p.payload[4..];
                    if profile.is_empty() || metadata.icc_profile.replace(profile).is_some() {
                        return Err(Error::Invalid("ICC profile"));
                    }
                }
                metadata.hdr.read(p)
            })
        })?;
        Ok(metadata)
    }

    /// Return the primary and alternate properties in one typed view.
    /// The preference is the first rendition in their altr group, if any.
    /// Use [Self::preferred_iso_rendition] to also check visibility and brands.
    pub fn iso_presentation(&self) -> Result<Option<crate::IsoPresentation<'a>>> {
        let Some((tmap, _)) = self.tmap_pair()? else {
            return Ok(None);
        };
        Ok(Some(crate::IsoPresentation {
            base: self.rendition_properties(self.primary_id())?,
            alternate: self.rendition_properties(tmap)?,
            preferred: self.iso_rendition_order()?.map(|order| order[0]),
        }))
    }
}
