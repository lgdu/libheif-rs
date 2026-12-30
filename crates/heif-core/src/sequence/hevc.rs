// SPDX-License-Identifier: LGPL-3.0-or-later
mod groups;
mod inband;
pub(super) use inband::Runs;

use super::{
    Error, FileType, MAX_PACKET, Reader, Result, SampleEntry, SequenceMovie, VisualTrack, optional,
    required, tracks,
};

/// One enabled HEVC image sequence. A video `hev1` track can replace
/// VPS, SPS and PPS together at a declared sync IDR. The physical stsd
/// and bytes stay intact. [HeicTrack::sample_entry] resolves the active sets.
pub type HeicTrack<'a> = VisualTrack<'a, HevcEntry<'a>>;

/// An HEVC decoder configuration record. All returned data borrows the file.
#[derive(Debug, Clone)]
pub struct HevcEntry<'a> {
    /// Original hvcC. For a video with in-band changes use [Self::config_nals]
    /// for the active parameters, or [Self::decoder_configuration] to remux.
    pub hevc_config: &'a [u8],
    /// Bytes in each big-endian NAL length in a media sample (1, 2 or 4).
    pub nal_length_size: usize,
    in_band: bool,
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
    /// accepts MP4 with self-contained hvc1 or hev1 samples.
    pub fn parse_track(file: &'a [u8], id: u32) -> Result<Self> {
        tracks::select(&SequenceMovie::parse(file)?, Some(id))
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

    /// Classify one single-layer HEVC access unit from its slice NAL headers.
    /// BLA, IDR and CRA are IRAP pictures. This checks framing and slice
    /// boundaries, not the slice payload or dependencies of leading pictures.
    pub fn is_irap(&self, packet: &[u8]) -> Result<bool> {
        Ok(self.picture_nal_type(packet)? >= 16)
    }

    pub(super) fn picture_nal_type(&self, packet: &[u8]) -> Result<u8> {
        self.access_unit(packet).map(|(kind, _)| kind)
    }

    fn access_unit<'b>(&self, packet: &'b [u8]) -> Result<(u8, Option<inband::Sets<'b>>)> {
        self.inspect(packet, self.in_band.then(inband::Prefix::default))
    }

    fn inspect<'b>(
        &self,
        packet: &'b [u8],
        mut sets: Option<inband::Prefix<'b>>,
    ) -> Result<(u8, Option<inband::Sets<'b>>)> {
        let mut picture = None;
        crate::nal::scan(packet, self.nal_length_size, |unit| {
            let kind = nal_type(unit)?;
            if unit[0] & 1 != 0 || unit[1] > 7 {
                return Err(Error::Unsupported("multilayer HEVC"));
            }
            let first_byte = unit.get(2).ok_or(Error::Truncated)?;
            if let Some(sets) = &mut sets {
                sets.visit(kind, unit, self.nal_length_size)?;
            }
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
                32..=34 if self.in_band => (),
                32..=34 => return Err(Error::Unsupported("in-band hvc1 parameter sets")),
                35..=40 => (),
                _ => return Err(Error::Unsupported("reserved HEVC NAL type")),
            }
            Ok(())
        })?;
        let kind = picture.ok_or(Error::Missing("HEVC slice"))?.0;
        Ok((
            kind,
            match sets {
                Some(s) => s.finish(kind, self.hevc_config)?,
                None => None,
            },
        ))
    }

    /// Active parameter sets and optional SEI without length prefixes.
    pub fn config_nals(&self) -> &[&'a [u8]] {
        &self.nals
    }

    /// Read the payload of an `hvcC` property or sample entry child box.
    pub fn parse(config: &'a [u8]) -> Result<Self> {
        Self::configuration(config, false)
    }

    fn configuration(config: &'a [u8], plugin: bool) -> Result<Self> {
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
        if parameters != 7 && !(plugin && header[22] == 0) {
            return Err(Error::Invalid("missing track VPS, SPS or PPS"));
        }
        Ok(Self {
            hevc_config: config,
            in_band: false,
            nal_length_size,
            nals,
            independent: Vec::new(),
        })
    }
}

impl<'a> SampleEntry<'a> for HevcEntry<'a> {
    fn parse_entry(kind: [u8; 4], boxes: &'a [u8]) -> Result<Self> {
        if !matches!(&kind, b"hvc1" | b"hev1") {
            return Err(Error::Unsupported("sample description type"));
        }
        if optional(boxes, b"fiel")?.is_some_and(|f| f != [1, 0]) {
            return Err(Error::Unsupported("interlaced HEVC track"));
        }
        let mut entry = Self::configuration(required(boxes, b"hvcC")?, &kind == b"hev1")?;
        entry.in_band = &kind == b"hev1";
        Ok(entry)
    }

    fn parse_plugin_entry(kind: [u8; 4], boxes: &'a [u8]) -> Result<Self> {
        if &kind != b"hvc1" || optional(boxes, b"fiel")?.is_some_and(|f| f != [1, 0]) {
            return Err(Error::Unsupported("HEVC plugin sample entry"));
        }
        Self::configuration(required(boxes, b"hvcC")?, true)
    }

    fn from_hevc(entry: HevcEntry<'a>) -> Result<Self> {
        Ok(entry)
    }

    fn hevc(&self) -> Option<&HevcEntry<'a>> {
        Some(self)
    }

    fn index_dependencies(&mut self, table: &[u8], count: usize) {
        // Optional hints never relax the checks on ordinary sequential input.
        self.independent = groups::starts(table, count).unwrap_or_default();
    }

    fn monochrome(&self) -> bool {
        self.hevc_config[16] & 3 == 0
    }
}

impl HevcEntry<'_> {
    pub(super) fn video_size(&self, canvas: (u32, u32)) -> Result<(u32, u32)> {
        // The sample entry is a maximum for multi-description video,
        // never permission to allocate a picture larger than the canvas.
        let mut dimensions = None;
        for nal in self.config_nals().iter().filter(|unit| unit[0] >> 1 == 33) {
            let header = self.hevc_config;
            let sps = crate::HevcSps::parse(&nal[2..], header[16] & 3, header[17] & 7)?;
            if sps.visible.0 > canvas.0 || sps.visible.1 > canvas.1 {
                return Err(Error::Invalid("SPS exceeds video canvas"));
            }
            if dimensions
                .replace(sps.visible)
                .is_some_and(|old| old != sps.visible)
            {
                return Err(Error::Unsupported(
                    "variable dimensions within HEVC description",
                ));
            }
        }
        dimensions.ok_or(Error::Missing("video SPS"))
    }
}
