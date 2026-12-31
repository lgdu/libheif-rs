// SPDX-License-Identifier: LGPL-3.0-or-later
use super::{Error, Result, SampleEntry, SequenceMovie, VisualTrack, optional, required, tracks};
use crate::AvcEntry;

/// One enabled AVC track with avc1 or avc3 descriptions.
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
        self.checked_restart(
            index,
            |entry, bytes, initial| Ok(entry.picture(bytes)?.can_restart(initial)),
            true,
            "missing AVC IDR restart",
        )
    }
}
impl<'a> SampleEntry<'a> for AvcEntry<'a> {
    fn parse_entry(kind: [u8; 4], boxes: &'a [u8]) -> Result<Self> {
        let entry = match &kind {
            b"avc1" => Self::parse(required(boxes, b"avcC")?)?,
            b"avc3" => Self::parse_in_band(required(boxes, b"avcC")?)?,
            _ => return Err(Error::Unsupported("AVC sample description")),
        };
        // QuickTime storage and display order. The SPS and VCL headers
        // remain authoritative for the number of pictures in each sample.
        match optional(boxes, b"fiel")? {
            None | Some([1, 0]) => {}
            Some([2, 1 | 6 | 9 | 14]) if entry.interlaced() => {}
            _ => return Err(Error::Unsupported("AVC field detail")),
        }
        Ok(entry)
    }
    fn avc(&self) -> Option<&AvcEntry<'a>> {
        Some(self)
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
