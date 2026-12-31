// SPDX-License-Identifier: LGPL-3.0-or-later
//! Progressive 4:2:0 sampling sites. Parsing the extra part of the SPS
//! is opt-in, independent of the geometry check performed on every decode.
use super::{Bits, HevcSps, Invalid, Limit, Result, Unsupported};
use crate::{HevcEntry, Nclx, PrimaryItem};

/// H.273 4:2:0 chroma sample locations relative to the first luma sample
/// of each 2×2 block. Applies to the stored raster before display transforms.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum ChromaLocation {
    /// (0, 0.5), AV1 CSP_VERTICAL.
    Left = 0,
    /// (0.5, 0.5).
    Center = 1,
    /// (0, 0), AV1 CSP_COLOCATED.
    TopLeft = 2,
    /// (0.5, 0).
    Top = 3,
    /// (0, 1).
    BottomLeft = 4,
    /// (0.5, 1).
    Bottom = 5,
}

impl ChromaLocation {
    /// Interpret an ISO/IEC 23091-2 location. Component-dependent
    /// positions from the uncompressed format have no single offset.
    pub const fn from_h273(code: u8) -> Option<Self> {
        use ChromaLocation::*;
        match code {
            0 => Some(Left),
            1 => Some(Center),
            2 => Some(TopLeft),
            3 => Some(Top),
            4 => Some(BottomLeft),
            5 => Some(Bottom),
            _ => None,
        }
    }

    /// Horizontal and vertical offsets in units of half a luma sample.
    pub const fn half_offsets(self) -> (u8, u8) {
        use ChromaLocation::*;
        match self {
            Left => (0, 1),
            Center => (1, 1),
            TopLeft => (0, 0),
            Top => (1, 0),
            BottomLeft => (0, 2),
            Bottom => (1, 2),
        }
    }
}

impl PrimaryItem<'_> {
    /// Read a single explicit 4:2:0 site from av1C or HEVC VUI. No
    /// implicit location is assigned to unspecified streams. This reads
    /// configuration data only. Decode the image to validate the payload.
    pub fn chroma_location(&self) -> Result<Option<ChromaLocation>> {
        match &self.kind {
            b"av01" => {
                let config = self.av1_config.ok_or(Invalid("missing av1C"))?;
                if config.len() < 4 || config[0] != 0x81 {
                    return Err(Invalid("av1C header"));
                }
                if config[2] & 0x1c != 0x0c {
                    return Ok(None);
                }
                match config[2] & 3 {
                    0 => Ok(None),
                    1 => Ok(Some(ChromaLocation::Left)),
                    2 => Ok(Some(ChromaLocation::TopLeft)),
                    _ => Err(Invalid("reserved AV1 chroma position")),
                }
            }
            b"hvc1" => {
                let config = self.hevc_config.ok_or(Invalid("missing hvcC"))?;
                let entry = HevcEntry::parse(config).map_err(|_| Invalid("hvcC configuration"))?;
                if config[16] & 3 != 1 {
                    return Ok(None);
                }
                let mut found = None;
                for sps in entry.config_nals().iter().filter(|nal| nal[0] >> 1 == 33) {
                    let value = HevcSps::chroma_location(&sps[2..], config[17] & 7)?;
                    if found
                        .replace(value)
                        .is_some_and(|previous| previous != value)
                    {
                        return Err(Unsupported("conflicting chroma locations"));
                    }
                }
                found.ok_or(Invalid("missing SPS"))
            }
            _ => Err(Unsupported("chroma location for this item type")),
        }
    }
}

impl HevcSps {
    /// Read the explicit VUI location in a single 4:2:0 SPS. As for
    /// [Self::parse], exclude the two-byte NAL header, retain escape bytes.
    pub fn chroma_location(payload: &[u8], depth_minus_8: u8) -> Result<Option<ChromaLocation>> {
        match Self::vui(payload, 1, depth_minus_8)? {
            Some(mut bits) => bits.vui_location(),
            None => Ok(None),
        }
    }

    /// Read HEVC video_signal_type, before any container profile is applied.
    /// The input is a single SPS without its NAL header, as in [Self::parse].
    /// Unspecified primaries, transfer and matrix use code point 2.
    pub fn video_signal(payload: &[u8], chroma_id: u8, depth_minus_8: u8) -> Result<Option<Nclx>> {
        match Self::vui(payload, chroma_id, depth_minus_8)? {
            Some(mut bits) => bits.vui_signal(),
            None => Ok(None),
        }
    }

    fn vui(payload: &[u8], chroma_id: u8, depth_minus_8: u8) -> Result<Option<Bits<'_>>> {
        let mut bits = Bits {
            src: payload,
            ..Bits::default()
        };
        Self::prefix(&mut bits, chroma_id, depth_minus_8)?;
        let layers = (payload[0] >> 1) & 7;
        let poc = bits.ue()?;
        if poc > 12 {
            return Err(Invalid("HEVC POC width"));
        }
        let first = if bits.read(1)? == 0 { layers } else { 0 };
        for _ in first..=layers {
            bits.ue()?;
            bits.ue()?;
            bits.ue()?;
        }
        for _ in 0..6 {
            bits.ue()?;
        }
        if bits.read(1)? != 0 && bits.read(1)? != 0 {
            bits.skip_scaling_list()?;
        }
        bits.read(2)?; // AMP and SAO
        if bits.read(1)? != 0 {
            bits.read(8)?;
            bits.ue()?;
            bits.ue()?;
            bits.read(1)?;
        }
        bits.skip_short_term_sets()?;
        if bits.read(1)? != 0 {
            let count = bits.ue()?;
            if count > 32 {
                return Err(Limit);
            }
            bits.read(count * (poc + 5))?;
        }
        bits.read(2)?; // temporal MVP and strong intra smoothing
        if bits.read(1)? == 0 {
            return Ok(None);
        }
        Ok(Some(bits))
    }
}

impl Bits<'_> {
    fn skip_scaling_list(&mut self) -> Result<()> {
        for id in 0..=3 {
            for _ in 0..if id == 3 { 2 } else { 6 } {
                if self.read(1)? == 0 {
                    self.ue()?;
                    continue;
                }
                // Only code lengths matter when skipping signed deltas.
                if id > 1 {
                    self.ue()?;
                }
                for _ in 0..if id == 0 { 16 } else { 64 } {
                    self.ue()?;
                }
            }
        }
        Ok(())
    }

    // In the SPS the reference of a predicted RPS is always the
    // previous set. Only NumDeltaPocs is needed to skip prediction flags.
    fn skip_short_term_sets(&mut self) -> Result<()> {
        let count = self.ue()?;
        if count > 64 {
            return Err(Limit);
        }
        let mut previous = 0;
        for i in 0..count {
            let n = if i > 0 && self.read(1)? != 0 {
                self.read(1)?;
                self.ue()?;
                let mut n = 0;
                for _ in 0..=previous {
                    if self.read(1)? != 0 || self.read(1)? != 0 {
                        n += 1;
                    }
                }
                n
            } else {
                let n = self.ue()?.checked_add(self.ue()?).ok_or(Limit)?;
                if n > 16 {
                    return Err(Limit);
                }
                for _ in 0..n {
                    self.ue()?;
                    self.read(1)?;
                }
                n
            };
            if n > 16 {
                return Err(Limit);
            }
            previous = n;
        }
        Ok(())
    }

    fn vui_signal(&mut self) -> Result<Option<Nclx>> {
        if self.read(1)? != 0 && self.read(8)? == 255 {
            self.read(32)?;
        }
        if self.read(1)? != 0 {
            self.read(1)?;
        }
        if self.read(1)? == 0 {
            return Ok(None);
        }
        self.read(3)?;
        let full_range = self.read(1)? != 0;
        let (primaries, transfer, matrix) = if self.read(1)? == 0 {
            (2, 2, 2)
        } else {
            (
                self.read(8)? as u16,
                self.read(8)? as u16,
                self.read(8)? as u16,
            )
        };
        Ok(Some(Nclx {
            primaries,
            transfer,
            matrix,
            full_range,
        }))
    }

    fn vui_location(&mut self) -> Result<Option<ChromaLocation>> {
        self.vui_signal()?;
        if self.read(1)? == 0 {
            return Ok(None);
        }
        let top = self.ue()?;
        let bottom = self.ue()?;
        if top > 5 || bottom > 5 {
            return Err(Invalid("HEVC VUI chroma location"));
        }
        if top != bottom {
            return Err(Unsupported("different field chroma locations"));
        }
        Ok(ChromaLocation::from_h273(top as u8))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn separate_fields_are_not_merged() {
        let read = |bytes: &[u8]| {
            Bits {
                src: bytes,
                ..Bits::default()
            }
            .vui_location()
        };
        assert_eq!(read(&[0]), Ok(None));
        assert_eq!(read(&[0b00011100]), Ok(Some(ChromaLocation::Left)));
        assert_eq!(
            read(&[0b00010110, 0b11000000]),
            Ok(Some(ChromaLocation::TopLeft))
        );
        assert!(matches!(read(&[0b00011010]), Err(Unsupported(_))));
        assert!(read(&[0b00010000]).is_err());
        assert!(ChromaLocation::from_h273(6).is_none());
    }
}
