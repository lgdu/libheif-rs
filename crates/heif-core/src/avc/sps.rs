// SPDX-License-Identifier: LGPL-3.0-or-later
use super::{Error, Result, kind};
use crate::nal::{Bits, rbsp};

impl Bits<'_> {
    fn scaling_list(&mut self, n: usize) -> Result<()> {
        let mut scale = 8;
        for _ in 0..n {
            let code = self.ue(256)? as i32;
            let delta = if code & 1 == 1 {
                (code + 1) / 2
            } else {
                -code / 2
            };
            scale = (scale + delta).rem_euclid(256);
            if scale == 0 {
                break;
            }
        }
        Ok(())
    }
}

/// Layout and coded bounds from an AVC sequence parameter set.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Sps {
    pub coded: (u32, u32),
    pub visible: (u32, u32),
    pub interlaced: bool,
    /// 0 monochrome, 1 4:2:0, 2 4:2:2, 3 4:4:4.
    pub chroma: u8,
    pub depth: u8,
    pub chroma_depth: u8,
}

impl Sps {
    /// Read through frame cropping in H.264 section 7.3.2.1.1. Accept ordinary and
    /// subset SPS units. VUI and any extension syntax remain with the decoder.
    pub fn parse(nal: &[u8]) -> Result<Self> {
        Self::with_frame_number(nal).map(|(sps, _)| sps)
    }

    pub(super) fn with_frame_number(nal: &[u8]) -> Result<(Self, Option<u8>)> {
        if nal.len() > u16::MAX.into() {
            return Err(Error::Limit);
        }
        if !matches!(kind(nal)?, 7 | 15) {
            return Err(Error::Invalid("AVC SPS NAL"));
        }
        let rbsp = rbsp(&nal[1..])?;
        let mut bits = Bits(&rbsp, 0);
        let profile = bits.read(8)? as u8;
        bits.read(16)?; // constraints and level
        bits.ue(31)?; // seq_parameter_set_id
        let (chroma, depth, chroma_depth) = match profile {
            66 | 77 | 88 => (1, 8, 8),
            44 | 83 | 86 | 100 | 110 | 118 | 122 | 128 | 134 | 135 | 138 | 139 | 244 => {
                let chroma = bits.ue(3)? as u8;
                if chroma == 3 && bits.read(1)? != 0 {
                    return Err(Error::Unsupported("AVC separate colour planes"));
                }
                let luma = 8 + bits.ue(6)? as u8;
                let chroma_depth = 8 + bits.ue(6)? as u8;
                if !matches!(luma, 8 | 10 | 12) || chroma != 0 && luma != chroma_depth {
                    return Err(Error::Unsupported("AVC component precision"));
                }
                bits.read(1)?; // qpprime_y_zero_transform_bypass_flag
                if bits.read(1)? != 0 {
                    for i in 0..if chroma == 3 { 12 } else { 8 } {
                        if bits.read(1)? != 0 {
                            bits.scaling_list(if i < 6 { 16 } else { 64 })?;
                        }
                    }
                }
                (chroma, luma, chroma_depth)
            }
            _ => return Err(Error::Unsupported("AVC profile")),
        };
        let frame_bits = 4 + bits.ue(12)? as u8; // log2_max_frame_num_minus4
        match bits.ue(2)? {
            0 => {
                bits.ue(12)?;
            }
            1 => {
                bits.read(1)?;
                // Signed offsets have the same code length as unsigned ones.
                bits.ue(u32::MAX)?;
                bits.ue(u32::MAX)?;
                for _ in 0..bits.ue(255)? {
                    bits.ue(u32::MAX)?;
                }
            }
            _ => {}
        }
        bits.ue(16)?; // max_num_ref_frames
        bits.read(1)?; // gaps_in_frame_num_value_allowed_flag
        let width = 16 * (bits.ue(65535)? + 1);
        let rows = bits.ue(65535)? + 1;
        let interlaced = bits.read(1)? == 0;
        let factor = if interlaced {
            bits.read(1)?; // mb_adaptive_frame_field_flag
            2
        } else {
            1
        };
        let height = 16 * rows * factor;
        if u64::from(width) * u64::from(height) > super::MAX_AVC_PIXELS {
            return Err(Error::Limit);
        }
        bits.read(1)?; // direct_8x8_inference_flag
        let coded = (width, height);
        let visible = if bits.read(1)? != 0 {
            let x = if matches!(chroma, 1 | 2) { 2 } else { 1 };
            let y = if chroma == 1 { 2 } else { 1 };
            (bits.crop(width, x)?, bits.crop(height, y * factor)?)
        } else {
            coded
        };
        Ok((
            Self {
                coded,
                visible,
                interlaced,
                chroma,
                depth,
                chroma_depth,
            },
            interlaced.then_some(frame_bits),
        ))
    }
}
