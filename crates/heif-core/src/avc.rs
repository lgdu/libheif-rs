// SPDX-License-Identifier: LGPL-3.0-or-later
//! AVC configuration records and length-prefixed AVC access units.
//! NAL units passed to the writers do not include prefixes or start codes.
use crate::boxes::{ItemError as Error, Reader, Result};
use crate::nal::{self, length_size, scan};

mod sps;
pub use sps::Sps;

const MAX_AVC_PIXELS: u64 = 64 << 20;

// A start code inside an EBSP would turn one length-delimited NAL into
// multiple units on conversion to Annex B, bypassing the avc1 restrictions.
fn kind(nal: &[u8]) -> Result<u8> {
    // end_of_sequence and end_of_stream have no RBSP payload.
    if let &[marker @ (10 | 11)] = nal {
        return Ok(marker);
    }
    if nal.len() < 2
        || nal[0] & 128 != 0
        || nal.windows(3).any(|w| w[0] == 0 && w[1] == 0 && w[2] <= 2)
    {
        return Err(Error::Invalid("AVC NAL header or start code"));
    }
    let kind = nal[0] & 31;
    if matches!(kind, 5 | 7 | 8 | 13 | 15) && nal[0] & 96 == 0 {
        return Err(Error::Invalid("AVC reference NAL"));
    }
    Ok(kind)
}

mod picture;
use picture::Scan;
pub use picture::{Field, Picture};

/// Count pictures in an AVC stream with in-order slices using
/// first_mb_in_slice. Implements the same framing check as libheif.
pub fn picture_count(packet: &[u8], size: usize) -> Result<usize> {
    let mut n = 0;
    scan(packet, size, |nal| {
        let prefix = match kind(nal)? {
            1 | 2 | 5 => 1,
            20 => 4, // coded slice extension
            _ => return Ok(()),
        };
        if nal.get(prefix).ok_or(Error::Truncated)? & 0x80 != 0 {
            n += 1;
        }
        Ok(())
    })?;
    Ok(n)
}

/// Scan all SPS and subset SPS NALs in a length-prefixed parameter stream.
/// Report the largest coded width and height, before cropping.
pub fn max_coded_size(packet: &[u8], size: usize) -> Result<(u32, u32)> {
    let mut max = (0, 0);
    scan(packet, size, |nal| {
        if matches!(kind(nal)?, 7 | 15) {
            let (w, h) = Sps::parse(nal)?.coded;
            max = (w.max(max.0), h.max(max.1));
        }
        Ok(())
    })?;
    if max.0 == 0 {
        return Err(Error::Missing("AVC SPS"));
    }
    Ok(max)
}

/// Make an avc1 media sample from a single access unit. Parameter sets must
/// be carried separately in the configuration record.
pub fn pack(nals: &[&[u8]], nal_length_size: usize) -> Result<Vec<u8>> {
    let mut picture = Scan::default();
    let out = nal::pack(nals, nal_length_size, |unit| picture.push(unit, None))?;
    picture.finish()?;
    Ok(out)
}

/// Build an AVCDecoderConfigurationRecord containing one SPS and one PPS.
pub fn configuration(sps: &[u8], pps: &[u8], nal_length_size: usize) -> Result<Vec<u8>> {
    length_size(nal_length_size)?;
    if sps.len() > u16::MAX.into() || pps.len() > u16::MAX.into() {
        return Err(Error::Limit);
    }
    if kind(sps)? != 7 || kind(pps)? != 8 {
        return Err(Error::Invalid("AVC parameter set type"));
    }
    let info = Sps::parse(sps)?;
    let mut out = vec![
        1,
        sps[1],
        sps[2],
        sps[3],
        0xfc | (nal_length_size - 1) as u8,
        0xe1,
    ];
    out.extend_from_slice(&(sps.len() as u16).to_be_bytes());
    out.extend_from_slice(sps);
    out.push(1);
    out.extend_from_slice(&(pps.len() as u16).to_be_bytes());
    out.extend_from_slice(pps);
    if extended(sps[1]) {
        out.extend([
            0xfc | info.chroma,
            0xf8 | (info.depth - 8),
            0xf8 | (info.chroma_depth - 8),
            0,
        ]);
    }
    Ok(out)
}

fn extended(profile: u8) -> bool {
    !matches!(profile, 66 | 77 | 88)
}

/// Configuration of a single avc1 item or visual sample description.
#[derive(Clone, Debug)]
pub struct AvcEntry<'a> {
    pub avc_config: &'a [u8],
    pub nal_length_size: usize,
    nals: Vec<&'a [u8]>,
    sps: Sps,
    frame_bits: Option<u8>,
    pps_ids: [u64; 4],
    inline_sps: Option<u8>,
    has_extension: bool,
}

impl<'a> AvcEntry<'a> {
    /// Parse the avcC payload. SPS geometry is authoritative, even when
    /// the record's summary profile differs from the actual parameter sets.
    pub fn parse(avc_config: &'a [u8]) -> Result<Self> {
        let mut r = Reader(avc_config);
        let header = r.take(6)?;
        let nal_length_size = usize::from(header[4] & 3) + 1;
        length_size(nal_length_size)?;
        let count = header[5] & 31;
        if header[0] != 1 || header[4] & 0xfc != 0xfc || header[5] & 0xe0 != 0xe0 || count == 0 {
            return Err(Error::Invalid("avcC header"));
        }
        let mut nals = Vec::new();
        let mut layout = None;
        for _ in 0..count {
            let nal = parameter(&mut r, 7)?;
            let info = Sps::with_frame_number(nal)?;
            if layout.replace(info).is_some_and(|old| old != info) {
                return Err(Error::Unsupported("AVC layout change within avcC"));
            }
            nals.push(nal);
        }
        let (sps, frame_bits) = layout.ok_or(Error::Missing("AVC SPS"))?;
        let count = r.uint(1)?;
        if count == 0 {
            return Err(Error::Missing("AVC PPS"));
        }
        let mut pps_ids = [0; 4];
        for _ in 0..count {
            let pps = parameter(&mut r, 8)?;
            if frame_bits.is_some() {
                let id = usize::from(picture::parameter_id(pps)?);
                pps_ids[id / 64] |= 1u64 << (id % 64);
            }
            nals.push(pps);
        }
        // Older encoders omit these bytes. libheif 1.23.7 writes the
        // reserved bits as zeros here, so compare only the defined bits.
        let has_extension = !r.0.is_empty() && extended(header[1]);
        if has_extension {
            let ext = r.take(4)?;
            if ext[0] & 3 != sps.chroma
                || 8 + (ext[1] & 7) != sps.depth
                || 8 + (ext[2] & 7) != sps.chroma_depth
            {
                return Err(Error::Invalid("avcC and SPS component layout"));
            }
            for _ in 0..ext[3] {
                nals.push(parameter(&mut r, 13)?);
            }
        }
        r.end()?;
        Ok(Self {
            avc_config,
            nal_length_size,
            nals,
            sps,
            frame_bits,
            pps_ids,
            inline_sps: None,
            has_extension,
        })
    }

    /// Parse an avc3 record with one fixed SPS and an initial definition
    /// of each PPS. In-band packets can repeat that SPS and replace those
    /// PPS IDs, preserving references to the same sequence geometry.
    pub fn parse_in_band(config: &'a [u8]) -> Result<Self> {
        let mut entry = Self::parse(config)?;
        if entry.nals.iter().filter(|n| n[0] & 31 == 7).count() != 1 {
            return Err(Error::Unsupported("avc3 requires one fixed SPS"));
        }
        let seq = picture::sequence_id(entry.nals[0])?;
        let mut ids = [0u64; 4];
        for &nal in entry.nals.iter().filter(|n| n[0] & 31 == 8) {
            let id = picture::pps_id(nal, seq)?;
            let bit = 1u64 << (id % 64);
            if ids[id / 64] & bit != 0 {
                return Err(Error::Invalid("duplicate avc3 PPS"));
            }
            ids[id / 64] |= bit;
        }
        entry.pps_ids = ids;
        entry.inline_sps = Some(seq);
        Ok(entry)
    }
    /// Whether this entry permits parameter updates in its samples.
    pub fn in_band(&self) -> bool {
        self.inline_sps.is_some()
    }

    /// Validate a still picture's parameter sets and return its IDR status.
    /// Even a record without SPS can have one in the item data. Account for
    /// the largest coded width and height before applying avc1's requirement
    /// that parameter sets be carried exclusively in avcC.
    pub fn parse_picture(
        config: &'a [u8],
        packet: &[u8],
        ispe: (u32, u32),
    ) -> Result<(Self, bool)> {
        let header = config.first_chunk::<6>().ok_or(Error::Truncated)?;
        let length = usize::from(header[4] & 3) + 1;
        let entry = if header[5] & 31 == 0 {
            None
        } else {
            Some(Self::parse(config)?)
        };
        let mut max = entry.as_ref().map_or((0, 0), Self::coded_dimensions);
        let limit = crate::coded_pixel_limit(ispe, 64, MAX_AVC_PIXELS);
        let check = |(w, h): (u32, u32)| {
            if u64::from(w) * u64::from(h) > limit {
                Err(Error::Limit)
            } else {
                Ok(())
            }
        };
        check(max)?;
        let mut picture = Scan::default();
        let mut in_band = false;
        scan(packet, length, |nal| {
            if matches!(nal.first().map(|b| b & 31), Some(7 | 15)) {
                let (w, h) = Sps::parse(nal)?.coded;
                max = (max.0.max(w), max.1.max(h));
                in_band = true;
                check(max)
            } else {
                picture.push(nal, entry.as_ref())
            }
        })?;
        if in_band {
            return Err(Error::Invalid("in-band avc1 parameter set"));
        }
        Ok((
            entry.ok_or(Error::Missing("AVC SPS"))?,
            picture.finish()?.complete()?,
        ))
    }

    pub fn config_nals(&self) -> &[&'a [u8]] {
        &self.nals
    }
    pub fn bit_depth(&self) -> u8 {
        self.sps.depth
    }
    pub fn chroma(&self) -> u8 {
        self.sps.chroma
    }
    pub fn dimensions(&self) -> (u32, u32) {
        self.sps.visible
    }
    pub fn coded_dimensions(&self) -> (u32, u32) {
        self.sps.coded
    }
    pub fn interlaced(&self) -> bool {
        self.sps.interlaced
    }

    /// Inspect either a complete output frame or a single timed field.
    /// Use [Picture::complementary] before decoding fields from two samples.
    pub fn picture(&self, packet: &[u8]) -> Result<Picture> {
        let mut picture = Scan::default();
        scan(packet, self.nal_length_size, |nal| {
            picture.push(nal, Some(self))
        })?;
        picture.finish()
    }

    /// Check IDR status, requiring a full frame or a complementary pair.
    pub fn is_idr(&self, packet: &[u8]) -> Result<bool> {
        self.picture(packet)?.complete()
    }

    /// Like [Self::annex_b], allowing single fields for a paired track reader.
    pub fn annex_b_sample(&self, packet: &[u8], with_config: bool) -> Result<(Vec<u8>, Picture)> {
        let mut picture = Scan::default();
        let config = if with_config { self.config_nals() } else { &[] };
        let out = nal::annex_b(packet, self.nal_length_size, config, |nal| {
            picture.push(nal, Some(self))
        })?;
        Ok((out, picture.finish()?))
    }

    /// Emit Annex B for a complete frame. Include the configuration on
    /// startup and after a seek or description change.
    pub fn annex_b(&self, packet: &[u8], with_config: bool) -> Result<Vec<u8>> {
        let (out, picture) = self.annex_b_sample(packet, with_config)?;
        picture.complete()?;
        Ok(out)
    }
}

fn parameter<'a>(r: &mut Reader<'a>, expected: u8) -> Result<&'a [u8]> {
    let size = r.uint(2)?;
    let nal = r.take(size)?;
    if kind(nal)? != expected {
        return Err(Error::Invalid("avcC parameter type"));
    }
    Ok(nal)
}

/// libheif-style dump of the avcC record in an ordinary eight-byte box.
/// A record without the optional extension reports the avcC defaults. The
/// decoder uses the SPS values exposed by `chroma` and `bit_depth` instead.
impl std::fmt::Display for AvcEntry<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let Some(&[version, profile, compat, level]) = self.avc_config.first_chunk::<4>() else {
            return f.write_str("invalid avcC");
        };
        let profile_name = match profile {
            44 => "CALVC 4:4:4",
            66 => "Constrained Baseline",
            77 => "Main",
            88 => "Extended",
            100 => "High variant",
            110 => "High 10",
            122 => "High 4:2:2",
            244 => "High 4:4:4",
            _ => "Unknown",
        };
        let (chroma, y, c) = if self.has_extension {
            (self.sps.chroma, self.sps.depth, self.sps.chroma_depth)
        } else {
            (1, 8, 8)
        };
        let sampling = ["4:0:0", "4:2:0", "4:2:2", "4:4:4"][usize::from(chroma)];
        writeln!(f, "Box: avcC -----")?;
        writeln!(f, "size: {}   (header size: 8)", self.avc_config.len() + 8)?;
        writeln!(f, "configuration_version: {version}")?;
        writeln!(f, "AVCProfileIndication: {profile} ({profile_name})")?;
        writeln!(f, "profile_compatibility: {compat}")?;
        writeln!(f, "AVCLevelIndication: {level}")?;
        writeln!(f, "Chroma format: {sampling}")?;
        writeln!(f, "Bit depth luma: {y}")?;
        writeln!(f, "Bit depth chroma: {c}")?;
        for (kind, name) in [(7, "SPS"), (13, "SPS-EXT"), (8, "PPS")] {
            for nal in self.nals.iter().filter(|n| n[0] & 31 == kind) {
                write!(f, "{name}: ")?;
                for b in *nal {
                    write!(f, "{b:02x} ")?;
                }
                writeln!(f)?;
            }
        }
        Ok(())
    }
}
