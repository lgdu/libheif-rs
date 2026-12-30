// SPDX-License-Identifier: LGPL-3.0-or-later
//! Distinguish a complete frame, one field, and a complementary field pair
//! before dispatching an avc1 sample. Slice data stays borrowed.
use super::{AvcEntry, Error, MAX_AVC_PIXELS, Result, kind};
use crate::nal::{self, Bits};

/// Which lines a timed AVC field occupies in the reconstructed picture.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Field {
    Top,
    Bottom,
}
impl Field {
    /// Starting line of this field in every decoded component plane.
    pub fn parity(self) -> usize {
        match self {
            Self::Top => 0,
            Self::Bottom => 1,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Slice {
    field: Option<Field>,
    frame_num: u16,
    pps: u8,
    reference: bool,
    idr: bool,
}

// Three Golomb codes, frame_num and both field flags fit in 32 bytes,
// including emulation prevention. Never unescape a complete VCL NAL.
fn prefix(ebsp: &[u8]) -> Result<Vec<u8>> {
    let mut bytes = &ebsp[..ebsp.len().min(32)];
    if ebsp.len() > bytes.len() && bytes.ends_with(&[0, 0, 3]) {
        bytes = &bytes[..bytes.len() - 1];
    }
    nal::rbsp(bytes)
}

pub(super) fn parameter_id(pps: &[u8]) -> Result<u8> {
    Ok(Bits(&prefix(&pps[1..])?, 0).ue(255)? as u8)
}

pub(super) fn sequence_id(sps: &[u8]) -> Result<u8> {
    let b = prefix(&sps[1..])?;
    Ok(Bits(&b, 24).ue(31)? as u8)
}

pub(super) fn pps_id(pps: &[u8], sps_id: u8) -> Result<usize> {
    let bytes = prefix(&pps[1..])?;
    let mut b = Bits(&bytes, 0);
    let id = b.ue(255)? as usize;
    if b.ue(31)? != u32::from(sps_id) {
        return Err(Error::Invalid("avc3 PPS sequence"));
    }
    Ok(id)
}

impl Slice {
    fn parse(nal: &[u8], idr: bool, entry: Option<&AvcEntry<'_>>) -> Result<Self> {
        let mut slice = Self {
            field: None,
            frame_num: 0,
            pps: 0,
            reference: nal[0] & 96 != 0,
            idr,
        };
        // A progressive sample only needs the framing and IDR checks.
        if let Some(e) = entry.filter(|e| e.frame_bits.is_some() || e.in_band()) {
            let bytes = prefix(&nal[1..])?;
            let mut b = Bits(&bytes, 0);
            b.ue((MAX_AVC_PIXELS / 256) as u32)?;
            b.ue(9)?;
            slice.pps = b.ue(255)? as u8;
            let p = usize::from(slice.pps);
            if e.pps_ids[p / 64] & (1u64 << (p % 64)) == 0 {
                return Err(Error::Invalid("AVC slice PPS"));
            }
            let Some(bits) = e.frame_bits else {
                return Ok(slice);
            };
            slice.frame_num = b.read(bits.into())? as u16;
            if b.read(1)? != 0 {
                slice.field = Some(if b.read(1)? == 0 {
                    Field::Top
                } else {
                    Field::Bottom
                });
            }
        }
        Ok(slice)
    }

    fn complement(self, other: Self) -> bool {
        self.field.is_some()
            && other.field.is_some()
            && self.field != other.field
            && self.frame_num == other.frame_num
            && self.reference == other.reference
            && !other.idr
    }
}

/// Framing information for one sample. A paired sample starts with a
/// complete field access unit and carries its complement in the same packet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Picture {
    first: Slice,
    second: Option<Slice>,
    prefix_complete: bool,
}
impl Picture {
    /// A sync point must start with an IDR picture, never the second field.
    pub fn is_idr(self) -> bool {
        self.first.idr
    }
    /// Safe for a fresh decoder. At the start of a description, avcC
    /// supplies the initial PPS. Later avc3 restarts need all PPS IDs
    /// before the first VCL NAL, since previous samples may have replaced them.
    pub fn can_restart(self, description_start: bool) -> bool {
        self.is_idr() && (self.prefix_complete || description_start)
    }
    /// A single timed field. A stored pair is a full output frame.
    pub fn field(self) -> Option<Field> {
        if self.second.is_none() {
            self.first.field
        } else {
            None
        }
    }
    pub fn is_pair(self) -> bool {
        self.second.is_some()
    }
    /// Check field parity, frame number and reference status across samples.
    /// The caller must also enforce a common description and adjacent times.
    pub fn complementary(self, other: Self) -> bool {
        !self.is_pair() && !other.is_pair() && self.first.complement(other.first)
    }
    pub(super) fn complete(self) -> Result<bool> {
        if self.field().is_some() {
            return Err(Error::Unsupported("separate AVC field picture"));
        }
        Ok(self.is_idr())
    }
}

#[derive(Default)]
pub(super) struct Scan {
    picture: Option<Picture>,
    supplied: [u64; 4],
    pending: bool,
}
impl Scan {
    pub(super) fn push(&mut self, nal: &[u8], entry: Option<&AvcEntry<'_>>) -> Result<()> {
        match kind(nal)? {
            ty @ (1 | 5) => {
                let start = nal[1] & 0x80 != 0;
                let slice = Slice::parse(nal, ty == 5, entry)?;
                if self.pending && !start {
                    return Err(Error::Invalid("AVC parameter within slice group"));
                }
                self.pending = false;
                match &mut self.picture {
                    None if start => {
                        self.picture = Some(Picture {
                            prefix_complete: entry
                                .is_none_or(|e| !e.in_band() || self.supplied == e.pps_ids),
                            first: slice,
                            second: None,
                        })
                    }
                    Some(p) if start && p.second.is_none() && p.first.complement(slice) => {
                        p.second = Some(slice)
                    }
                    Some(p) if !start => {
                        if p.second.unwrap_or(p.first) != slice {
                            return Err(Error::Invalid("inconsistent AVC slice headers"));
                        }
                    }
                    _ => return Err(Error::Invalid("AVC access unit picture count")),
                }
            }
            6 | 9..=12 => {}
            ty @ (7 | 8) if entry.is_some_and(AvcEntry::in_band) => {
                let e = entry.unwrap();
                if ty == 7 {
                    if nal != e.nals[0] {
                        return Err(Error::Unsupported("avc3 SPS change"));
                    }
                } else {
                    let id = pps_id(nal, e.inline_sps.unwrap())?;
                    let mask = 1u64 << (id % 64);
                    if e.pps_ids[id / 64] & mask == 0 {
                        return Err(Error::Invalid("unconfigured avc3 PPS"));
                    }
                    self.supplied[id / 64] |= mask;
                }
                self.pending = true;
            }
            7 | 8 | 13 | 15 => return Err(Error::Invalid("in-band avc1 parameter set")),
            _ => return Err(Error::Unsupported("AVC NAL type")),
        }
        Ok(())
    }

    pub(super) fn finish(self) -> Result<Picture> {
        if self.pending {
            return Err(Error::Invalid("trailing AVC parameter set"));
        }
        self.picture.ok_or(Error::Missing("AVC slice"))
    }
}
