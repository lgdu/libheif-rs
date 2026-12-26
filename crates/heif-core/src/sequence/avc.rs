// SPDX-License-Identifier: LGPL-3.0-or-later
use super::{Error, Result, SampleEntry, SequenceMovie, VisualTrack, optional, required, tracks};
use crate::AvcEntry;

/// One enabled AVC track with avc1 descriptions and out-of-band parameter sets.
pub type AvcTrack<'a> = VisualTrack<'a, AvcEntry<'a>>;

impl<'a> AvcTrack<'a> {
    pub fn parse(file: &'a [u8]) -> Result<Self> {
        tracks::select(&SequenceMovie::parse(file)?, None)
    }

    /// ID zero selects the first main visual track.
    pub fn parse_track(file: &'a [u8], id: u32) -> Result<Self> {
        SequenceMovie::parse(file)?.avc_track(id)
    }

    /// Find a declared sync sample that really contains an IDR access unit.
    /// Do not cross a description boundary or restart within a reorder group.
    /// Indices are physical samples in decode order.
    pub fn idr_restart(&self, index: usize) -> Result<usize> {
        let range = self
            .description_range(index)
            .ok_or(Error::Invalid("sample index"))?;
        let entry = self
            .sample_entry(index)
            .ok_or(Error::Invalid("sample entry"))?;
        for i in (range.start..=index).rev() {
            let s = &self.samples[i];
            if s.is_sync
                && self.composition.rank(i) == i
                && (i == 0 || self.composition.input_end(i - 1) == i)
                && entry.is_idr(s.bytes)?
            {
                return Ok(i);
            }
        }
        Err(Error::Invalid("missing AVC IDR restart"))
    }
}
impl<'a> SampleEntry<'a> for AvcEntry<'a> {
    fn parse_entry(kind: [u8; 4], boxes: &'a [u8]) -> Result<Self> {
        if &kind != b"avc1" {
            return Err(Error::Unsupported("AVC sample description"));
        }
        if optional(boxes, b"fiel")?.is_some_and(|f| f != [1, 0]) {
            return Err(Error::Unsupported("interlaced AVC track"));
        }
        let entry = Self::parse(required(boxes, b"avcC")?)?;
        if entry.interlaced() {
            return Err(Error::Unsupported("interlaced AVC SPS"));
        }
        Ok(entry)
    }
    fn monochrome(&self) -> bool {
        self.chroma() == 0
    }
    fn check_dimensions(&self, size: (u32, u32)) -> Result<()> {
        if self.dimensions() != size {
            return Err(Error::Invalid("AVC SPS and sample dimensions"));
        }
        Ok(())
    }
}
