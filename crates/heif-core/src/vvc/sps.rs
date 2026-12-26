// SPDX-License-Identifier: LGPL-3.0-or-later
use super::{Error, Result, kind};
use crate::nal::{Bits, rbsp};

/// Dimensions and component layout in a single-layer VVC sequence parameter set.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Sps {
    pub id: u8,
    pub vps_id: u8,
    pub sublayers: u8,
    pub coded: (u32, u32),
    pub visible: (u32, u32),
    /// 0 monochrome, 1 4:2:0, 2 4:2:2, 3 4:4:4.
    pub chroma: u8,
    pub depth: u8,
}

// Both profile_tier_level() in H.266 and VvcPTLRecord in the file format
// are byte aligned here. The latter adds the constraint-info byte count.
fn profile(bits: &mut Bits<'_>, layers: u8) -> Result<Vec<u8>> {
    let start = bits.1 / 8;
    bits.read(16)?; // profile, tier and level
    let constraints = bits.1 / 8;
    bits.read(2)?; // frame-only and multilayer constraints
    if bits.read(1)? != 0 {
        bits.1 += 71; // fixed fields of general_constraints_info()
        let additional = bits.read(8)?;
        bits.1 += additional as usize;
    }
    if bits.read((8 - bits.1 % 8) % 8)? != 0 {
        return Err(Error::Invalid("VVC constraint alignment"));
    }
    let len = bits.1 / 8 - constraints;
    if layers > 1 {
        let flags = bits.read(8)?;
        if flags & (0xff >> (layers - 1)) != 0 {
            return Err(Error::Invalid("VVC sublayer level flags"));
        }
        bits.1 += 8 * flags.count_ones() as usize;
    }
    let subprofiles = bits.read(8)? as usize;
    bits.1 += subprofiles * 32;
    let mut ptl = vec![len as u8];
    ptl.extend_from_slice(bits.0.get(start..bits.1 / 8).ok_or(Error::Truncated)?);
    Ok(ptl)
}

impl Sps {
    /// Read the SPS through sps_bitdepth_minus8. Parameter sets do not
    /// include a start code or length prefix.
    pub fn parse(nal: &[u8]) -> Result<Self> {
        Self::with_ptl(nal).map(|v| v.0)
    }

    pub(super) fn with_ptl(nal: &[u8]) -> Result<(Self, Vec<u8>)> {
        if nal.len() > u16::MAX.into() {
            return Err(Error::Limit);
        }
        if kind(nal)? != 15 {
            return Err(Error::Invalid("VVC SPS type"));
        }
        let data = rbsp(&nal[2..])?;
        let mut bits = Bits(&data, 0);
        let id = bits.read(4)? as u8;
        let vps_id = bits.read(4)? as u8;
        let sublayers = bits.read(3)? as u8 + 1;
        let chroma = bits.read(2)? as u8;
        if sublayers > 7 || bits.read(2)? > 2 {
            return Err(Error::Invalid("VVC sublayer or CTU count"));
        }
        let ptl = if bits.read(1)? != 0 {
            profile(&mut bits, sublayers)?
        } else {
            Vec::new()
        };
        bits.read(1)?; // gdr_enabled_flag
        if bits.read(1)? != 0 {
            bits.read(1)?; // res_change_in_clvs_allowed_flag
        }
        let coded = (bits.ue(65535)?, bits.ue(65535)?);
        if coded.0 == 0 || coded.1 == 0 || (coded.0 | coded.1) & 7 != 0 {
            return Err(Error::Invalid("VVC coded dimensions"));
        }
        if u64::from(coded.0) * u64::from(coded.1) > 64 << 20 {
            return Err(Error::Limit);
        }
        let visible = if bits.read(1)? != 0 {
            let sx = if matches!(chroma, 1 | 2) { 2 } else { 1 };
            let sy = if chroma == 1 { 2 } else { 1 };
            (bits.crop(coded.0, sx)?, bits.crop(coded.1, sy)?)
        } else {
            coded
        };
        if bits.read(1)? != 0 {
            return Err(Error::Unsupported("VVC subpicture signalling"));
        }
        let depth = 8 + bits.ue(7)? as u8;
        Ok((
            Self {
                id,
                vps_id,
                sublayers,
                coded,
                visible,
                chroma,
                depth,
            },
            ptl,
        ))
    }
}

// A single vvc1 description currently requires a stable layout. Check the
// PPS dimensions as well as the SPS maximum before entering native code.
pub(super) fn picture_set(nal: &[u8], sps_ids: u16, coded: (u32, u32)) -> Result<u8> {
    let data = rbsp(&nal[2..])?;
    let mut bits = Bits(&data, 0);
    let id = bits.read(6)? as u8;
    if sps_ids & (1 << bits.read(4)?) == 0 {
        return Err(Error::Missing("VVC SPS referenced by PPS"));
    }
    if bits.read(1)? != 0 {
        return Err(Error::Unsupported("VVC mixed NAL types"));
    }
    let size = (bits.ue(coded.0)?, bits.ue(coded.1)?);
    if size != coded || bits.read(1)? != 0 {
        return Err(Error::Unsupported("VVC PPS size or crop change"));
    }
    Ok(id)
}
