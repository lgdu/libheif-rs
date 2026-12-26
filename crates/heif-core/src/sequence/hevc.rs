// SPDX-License-Identifier: LGPL-3.0-or-later
mod groups;

use super::{
    Error, FileType, MAX_PACKET, Reader, Result, SampleEntry, SequenceMovie, VisualTrack, optional,
    required, tracks,
};

/// One enabled HEVC image sequence with `hvc1` descriptions.
pub type HeicTrack<'a> = VisualTrack<'a, HevcEntry<'a>>;

/// An HEVC decoder configuration record. All returned data borrows the file.
#[derive(Debug, Clone)]
pub struct HevcEntry<'a> {
    pub hevc_config: &'a [u8],
    /// Bytes in each big-endian NAL length in a media sample (1, 2 or 4).
    pub nal_length_size: usize,
    independent: Vec<bool>,
    nals: Vec<&'a [u8]>,
}

impl<'a> HeicTrack<'a> {
    /// Select the unique enabled `pict` or `vide` track independently of the still
    /// primary. Require a sequence brand and self-contained HEVC samples.
    /// Composition offsets are applied before edits. Samples remain in decode order.
    pub fn parse(file: &'a [u8]) -> Result<Self> {
        Self::parse_with_limits(file, super::SequenceLimits::default())
    }

    /// As [Self::parse], bounding the sample tables before expanding them.
    pub fn parse_with_limits(file: &'a [u8], limits: super::SequenceLimits) -> Result<Self> {
        let ftyp = FileType::parse(file).map_err(|_| Error::Invalid("sequence ftyp"))?;
        let sequence = |b: [u8; 4]| matches!(&b, b"msf1" | b"hevc" | b"hevx");
        if !sequence(ftyp.major_brand) && !ftyp.compatible_brands().any(sequence) {
            return Err(Error::Unsupported("HEIC sequence brand"));
        }
        tracks::select(&SequenceMovie::parse_with_limits(file, limits)?, None)
    }

    /// Select by track ID, or zero for the first main visual track. Also
    /// accepts non-fragmented MP4 with self-contained hvc1 samples.
    pub fn parse_track(file: &'a [u8], id: u32) -> Result<Self> {
        tracks::select(&SequenceMovie::parse(file)?, Some(id))
    }

    /// Play the complete media timeline once. Keep composition order and
    /// non-output markers. Original file and track header durations remain
    /// available for inspection.
    pub fn without_edits(mut self) -> Result<Self> {
        self.plays = super::SequencePlays::Finite(1);
        self.presentation = super::edits::Presentation::plain(
            self.timescale,
            self.duration,
            &self.samples,
            &self.composition,
        )?;
        for aux in [&mut self.alpha, &mut self.depth, &mut self.thumbnail] {
            if let Some(track) = aux.take() {
                *aux = Some(Box::new(track.without_edits()?));
            }
        }
        Ok(self)
    }

    /// Whether the optional `refs` sample grouping describes the start of a
    /// self-contained group. This is only a container hint. Check sync flags
    /// and HEVC slices before restarting the codec.
    pub fn independent_group_start(&self, index: usize) -> bool {
        self.independent.get(index).copied().unwrap_or(false)
    }
}

fn nal_type(unit: &[u8]) -> Result<u8> {
    if unit.len() < 2 || unit[0] & 0x80 != 0 || unit[1] & 7 == 0 {
        return Err(Error::Invalid("HEVC NAL header"));
    }
    Ok(unit[0] >> 1)
}

impl<'a> HevcEntry<'a> {
    /// Count the first slices of coded pictures in all HEVC layers.
    /// Non-VCL NAL units do not contribute to the picture budget.
    pub fn picture_count(packet: &[u8], nal_length_size: usize) -> Result<usize> {
        let mut count = 0;
        crate::nal::scan(packet, nal_length_size, |unit| {
            if nal_type(unit)? <= 31 && unit.get(2).ok_or(Error::Truncated)? & 0x80 != 0 {
                count += 1;
            }
            Ok(())
        })?;
        Ok(count)
    }

    /// Classify one single-layer `hvc1` access unit from its slice NAL headers.
    /// BLA, IDR and CRA are IRAP pictures. This checks framing and slice
    /// boundaries, not the slice payload or dependencies of leading pictures.
    pub fn is_irap(&self, packet: &[u8]) -> Result<bool> {
        let mut picture = None;
        crate::nal::scan(packet, self.nal_length_size, |unit| {
            let kind = nal_type(unit)?;
            if unit[0] & 1 != 0 || unit[1] > 7 {
                return Err(Error::Unsupported("multilayer HEVC"));
            }
            let first_byte = unit.get(2).ok_or(Error::Truncated)?;
            match kind {
                0..=9 | 16..=21 => {
                    let first_slice = first_byte & 0x80 != 0;
                    if first_slice != picture.is_none()
                        || picture.is_some_and(|p| p != (kind, unit[1]))
                        || (kind >= 16 && unit[1] != 1)
                    {
                        return Err(Error::Invalid("HEVC picture boundary"));
                    }
                    picture = Some((kind, unit[1]));
                }
                32..=34 => return Err(Error::Unsupported("in-band hvc1 parameter sets")),
                35..=40 => (),
                _ => return Err(Error::Unsupported("reserved HEVC NAL type")),
            }
            Ok(())
        })?;
        Ok(picture.ok_or(Error::Missing("HEVC slice"))?.0 >= 16)
    }

    /// Parameter sets and optional SEI, in record order, without length prefixes.
    pub fn config_nals(&self) -> &[&'a [u8]] {
        &self.nals
    }

    /// Read the payload of an `hvcC` property or sample entry child box.
    pub fn parse(config: &'a [u8]) -> Result<Self> {
        if config.len() > MAX_PACKET {
            return Err(Error::Limit);
        }
        let mut r = Reader(config);
        let header = r.take(23)?;
        let nal_length_size = usize::from(header[21] & 3) + 1;
        if header[0] != 1 || nal_length_size == 3 {
            return Err(Error::Invalid("track hvcC"));
        }
        let mut parameters = 0;
        let mut nals = Vec::new();
        for _ in 0..header[22] {
            let kind = r.uint(1)? & 63;
            if !matches!(kind, 32..=34 | 39 | 40) {
                return Err(Error::Unsupported("track hvcC NAL type"));
            }
            let count = r.uint(2)?;
            if count + nals.len() > 4096 {
                return Err(Error::Limit);
            }
            for _ in 0..count {
                let len = r.uint(2)?;
                let nal = r.take(len)?;
                // Check forbidden_zero_bit, type, single layer and temporal_id_plus1.
                if nal.len() < 3 || nal[0] != (kind as u8) << 1 || !(1..=7).contains(&nal[1]) {
                    return Err(Error::Invalid("track hvcC NAL header"));
                }
                if kind <= 34 {
                    parameters |= 1 << (kind - 32);
                }
                nals.push(nal);
            }
        }
        r.end()?;
        if parameters != 7 {
            return Err(Error::Invalid("missing track VPS, SPS or PPS"));
        }
        Ok(Self {
            hevc_config: config,
            nal_length_size,
            nals,
            independent: Vec::new(),
        })
    }
}

impl<'a> SampleEntry<'a> for HevcEntry<'a> {
    fn parse_entry(kind: [u8; 4], boxes: &'a [u8]) -> Result<Self> {
        if &kind != b"hvc1" {
            return Err(Error::Unsupported("sample description type"));
        }
        if optional(boxes, b"fiel")?.is_some_and(|f| f != [1, 0]) {
            return Err(Error::Unsupported("interlaced HEVC track"));
        }
        Self::parse(required(boxes, b"hvcC")?)
    }

    fn index_dependencies(&mut self, table: &[u8], count: usize) {
        // Optional hints never relax the checks on ordinary sequential input.
        self.independent = groups::starts(table, count).unwrap_or_default();
    }

    fn monochrome(&self) -> bool {
        self.hevc_config[16] & 3 == 0
    }
}
