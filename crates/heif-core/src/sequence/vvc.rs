// SPDX-License-Identifier: LGPL-3.0-or-later
use super::{Error, Result, SampleEntry, SequenceMovie, VisualTrack, optional, required, tracks};
use crate::VvcEntry;

/// One enabled VVC track with vvc1 descriptions and out-of-band parameter sets.
pub type VvcTrack<'a> = VisualTrack<'a, VvcEntry<'a>>;

impl<'a> VvcTrack<'a> {
    pub fn parse(file: &'a [u8]) -> Result<Self> {
        tracks::select(&SequenceMovie::parse(file)?, None)
    }

    /// ID zero selects the first main visual track.
    pub fn parse_track(file: &'a [u8], id: u32) -> Result<Self> {
        SequenceMovie::parse(file)?.vvc_track(id)
    }

    /// Find a declared sync sample that really contains an IDR or CRA access unit.
    /// Do not cross a description boundary or restart within a reorder group.
    /// At the start of a description the entire reorder group, including
    /// leading pictures, is decoded. Indices are physical samples in decode order.
    pub fn irap_restart(&self, index: usize) -> Result<usize> {
        self.checked_restart(
            index,
            |e, b, _| e.is_irap(b),
            true,
            "missing VVC IRAP restart",
        )
    }
}
impl<'a> SampleEntry<'a> for VvcEntry<'a> {
    fn parse_entry(kind: [u8; 4], boxes: &'a [u8]) -> Result<Self> {
        if &kind != b"vvc1" {
            return Err(Error::Unsupported("VVC sample description"));
        }
        if optional(boxes, b"fiel")?.is_some_and(|f| f != [1, 0]) {
            return Err(Error::Unsupported("interlaced VVC track"));
        }
        Self::parse(required(boxes, b"vvcC")?)
    }
    fn monochrome(&self) -> bool {
        self.chroma() == 0
    }
    fn check_dimensions(&self, size: (u32, u32)) -> Result<()> {
        if self.dimensions() != size {
            return Err(Error::Invalid("VVC SPS and sample dimensions"));
        }
        Ok(())
    }
}
