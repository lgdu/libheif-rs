// SPDX-License-Identifier: LGPL-3.0-or-later
//! Shared HEVC size checks for image items and sequence descriptions.

use crate::boxes::{
    ItemError::{Invalid, Limit, Unsupported},
    Result,
};

mod location;
pub use location::ChromaLocation;

// Read just the SPS prefix required for size, conformance window and format
// validation. Removing escape bytes on demand avoids a full RBSP allocation.
#[derive(Default)]
struct Bits<'a> {
    src: &'a [u8],
    byte: u8,
    left: u8,
    zeros: u8,
}

impl Bits<'_> {
    fn byte(&mut self) -> Result<u8> {
        let (&value, rest) = self
            .src
            .split_first()
            .ok_or(Invalid("truncated HEVC data"))?;
        self.src = rest;
        Ok(value)
    }

    fn read(&mut self, count: u32) -> Result<u32> {
        let mut value = 0;
        for _ in 0..count {
            if self.left == 0 {
                let mut b = self.byte()?;
                if self.zeros == 2 && b == 3 {
                    b = self.byte()?;
                    if b > 3 {
                        return Err(Invalid("SPS escape"));
                    }
                    self.zeros = 0;
                }
                self.zeros = if b == 0 { (self.zeros + 1).min(2) } else { 0 };
                self.byte = b;
                self.left = 8;
            }
            self.left -= 1;
            value = (value << 1) | u32::from((self.byte >> self.left) & 1);
        }
        Ok(value)
    }

    fn ue(&mut self) -> Result<u32> {
        let mut zeroes = 0;
        while self.read(1)? == 0 {
            zeroes += 1;
            if zeroes > 31 {
                return Err(Invalid("SPS code length"));
            }
        }
        Ok((1u32 << zeroes) - 1 + self.read(zeroes)?)
    }
}

/// HEVC geometry before and after the conformance window. This reads
/// only the SPS prefix through both bit depths. Decoders must still check
/// their own pixel limits and the dimensions of each output picture.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HevcSps {
    /// General profile, compatibility flags, constraints and level.
    pub profile: [u8; 12],
    pub coded: (u32, u32),
    pub visible: (u32, u32),
    /// True for three independently coded monochrome planes in a 4:4:4
    /// sequence. The decoder must support colour_plane_id in slice headers.
    pub separate_colour_plane: bool,
}

impl HevcSps {
    /// Parse a single SPS payload without its two-byte NAL header.
    /// The chroma ID and uniform bit depth must agree with hvcC.
    pub fn parse(payload: &[u8], chroma_id: u8, depth_minus_8: u8) -> Result<Self> {
        Self::with_ids(payload, chroma_id, depth_minus_8).map(|(sps, _, _)| sps)
    }

    fn with_ids(payload: &[u8], chroma_id: u8, depth_minus_8: u8) -> Result<(Self, u32, u32)> {
        let mut bits = Bits {
            src: payload,
            ..Bits::default()
        };
        Self::prefix(&mut bits, chroma_id, depth_minus_8)
    }

    fn prefix(bits: &mut Bits<'_>, chroma_id: u8, depth_minus_8: u8) -> Result<(Self, u32, u32)> {
        let vps_id = bits.read(4)?;
        let layers = bits.read(3)? as usize;
        if layers > 6 {
            return Err(Invalid("SPS sublayers"));
        }
        bits.read(1)?; // sps_temporal_id_nesting_flag
        let mut profile = [0; 12];
        for byte in &mut profile {
            *byte = bits.read(8)? as u8;
        }
        if layers != 0 {
            let mut flags = [0; 6];
            for flag in &mut flags[..layers] {
                *flag = bits.read(2)?;
            }
            bits.read(2 * (8 - layers as u32))?;
            for flag in &flags[..layers] {
                if flag & 2 != 0 {
                    bits.read(88)?;
                }
                if flag & 1 != 0 {
                    bits.read(8)?;
                }
            }
        }
        let sps_id = bits.ue()?;
        if sps_id > 15 {
            return Err(Invalid("SPS id"));
        }
        let chroma = bits.ue()?;
        if chroma > 3 {
            return Err(Invalid("SPS chroma_format_idc"));
        }
        if chroma != u32::from(chroma_id) {
            return Err(Invalid("SPS and hvcC chroma format"));
        }
        // The hvcC chroma ID remains 3. Independent planes have
        // ChromaArrayType 0 and use the same 1x1 crop units as 4:4:4.
        let separate_colour_plane = chroma == 3 && bits.read(1)? != 0;
        let w = bits.ue()?;
        let h = bits.ue()?;
        if w == 0 || h == 0 || w % 2 != 0 || h % 2 != 0 {
            return Err(Invalid("coded dimensions"));
        }
        let mut visible = [w, h];
        if bits.read(1)? != 0 {
            // Conformance offsets are in units of SubWidthC and SubHeightC,
            // respectively. Both are one for a monochrome picture.
            let units = [
                if matches!(chroma, 1 | 2) { 2 } else { 1 },
                if chroma == 1 { 2 } else { 1 },
            ];
            for (dim, unit) in visible.iter_mut().zip(units) {
                let a = bits.ue()?;
                let b = bits.ue()?;
                let trim = a
                    .checked_add(b)
                    .and_then(|n| n.checked_mul(unit))
                    .ok_or(Limit)?;
                *dim = dim
                    .checked_sub(trim)
                    .ok_or(Invalid("SPS conformance window"))?;
            }
        }
        if visible.contains(&0) {
            return Err(Invalid("SPS conformance window"));
        }
        let depth_minus_8 = u32::from(depth_minus_8);
        if bits.ue()? != depth_minus_8 || bits.ue()? != depth_minus_8 {
            return Err(Invalid("SPS and hvcC bit depth"));
        }
        Ok((
            Self {
                profile,
                coded: (w, h),
                visible: (visible[0], visible[1]),
                separate_colour_plane,
            },
            vps_id,
            sps_id,
        ))
    }

    pub(crate) fn idr_pps(nal: &[u8]) -> Result<u32> {
        let mut slice = Bits {
            src: &nal[2..],
            ..Bits::default()
        };
        slice.read(2)?; // first_slice_segment_in_pic_flag, no_output_of_prior_pics_flag
        slice.ue()
    }

    // A self-contained switch must identify the same VPS, SPS and PPS all
    // the way through the IDR slice. Never borrow an ID from a previous GOP.
    pub(crate) fn replacement(
        [vps, sps, pps]: [&[u8]; 3],
        idr_pps: u32,
        config: &[u8],
    ) -> Result<Self> {
        let (header, vps_id, sps_id) = Self::with_ids(&sps[2..], config[16] & 3, config[17] & 7)?;
        let mut p = Bits {
            src: &pps[2..],
            ..Bits::default()
        };
        let pps_id = p.ue()?;
        if vps_id != u32::from(vps[2] >> 4) || p.ue()? != sps_id || pps_id > 63 || idr_pps != pps_id
        {
            return Err(Invalid("unlinked in-band HEVC parameter sets"));
        }
        Ok(header)
    }
}

impl crate::HevcEntry<'_> {
    /// Probe a non-IRAP TRAIL_R anchor. This checks the slice and its PPS,
    /// not picture dependencies. Restart also requires a complete refs map
    /// and a single slice in the base layer.
    pub fn is_intra_anchor(&self, nal: &[u8]) -> Result<bool> {
        if nal.len() < 3 || nal[0] != 2 || nal[1] != 1 || nal[2] & 128 == 0 {
            return Ok(false);
        }

        let mut slice = Bits {
            src: &nal[2..],
            ..Bits::default()
        };
        slice.read(1)?; // first_slice_segment_in_pic_flag, no IRAP-only flag
        let id = slice.ue()?;
        if id > 63 {
            return Err(Invalid("slice PPS id"));
        }
        let mut flags = None;
        for pps in self.config_nals().iter().filter(|p| p[0] >> 1 == 34) {
            let mut bits = Bits {
                src: &pps[2..],
                ..Bits::default()
            };
            if bits.ue()? != id {
                continue;
            }
            if flags.is_some() || bits.ue()? > 15 {
                return Err(Invalid("ambiguous restart PPS"));
            }
            bits.read(1)?; // dependent_slice_segments_enabled_flag
            let output = bits.read(1)? != 0;
            flags = Some((output, bits.read(3)?));
        }
        let (output, extra) = flags.ok_or(Invalid("missing restart PPS"))?;
        slice.read(extra)?;
        Ok(slice.ue()? == 2 && (!output || slice.read(1)? == 1))
    }
}
