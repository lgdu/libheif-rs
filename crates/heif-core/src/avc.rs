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

// For a sequence allowing interlace, check field_pic_flag in each VCL
// slice. MBAFF pictures are whole frames. Separate field pictures would
// require pairing two access units and assigning one presentation time.
fn check_frame(ebsp: &[u8], frame_bits: u8) -> Result<()> {
    // Three bounded Exp-Golomb values, at most 16 frame_num bits and one
    // flag fit in the first 32 EBSP bytes even with emulation prevention.
    let mut prefix = &ebsp[..ebsp.len().min(32)];
    if ebsp.len() > prefix.len() && prefix.ends_with(&[0, 0, 3]) {
        prefix = &prefix[..prefix.len() - 1];
    }
    let bytes = nal::rbsp(prefix)?;
    let mut b = nal::Bits(&bytes, 0);
    b.ue((MAX_AVC_PIXELS / 256) as u32)?;
    b.ue(9)?; // slice_type
    b.ue(255)?; // pic_parameter_set_id
    b.read(frame_bits.into())?;
    if b.read(1)? != 0 {
        return Err(Error::Unsupported("separate AVC field picture"));
    }
    Ok(())
}

fn access_nal(nal: &[u8], idr: &mut Option<bool>, frame_bits: Option<u8>) -> Result<()> {
    match kind(nal)? {
        slice @ (1 | 5) => {
            // The first unsigned Exp-Golomb field is first_mb_in_slice.
            // Its code is a single one bit exactly when the value is zero.
            if (nal[1] & 0x80 != 0) != idr.is_none() {
                return Err(Error::Invalid("AVC access unit picture count"));
            }
            if let Some(bits) = frame_bits {
                check_frame(&nal[1..], bits)?;
            }
            let key = slice == 5;
            if idr.replace(key).is_some_and(|old| old != key) {
                return Err(Error::Invalid("mixed AVC IDR and non-IDR slices"));
            }
        }
        6 | 9..=12 => {}
        7 | 8 | 13 | 15 => return Err(Error::Invalid("in-band avc1 parameter set")),
        _ => return Err(Error::Unsupported("AVC NAL type")),
    }
    Ok(())
}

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
    let mut idr = None;
    let out = nal::pack(nals, nal_length_size, |unit| {
        access_nal(unit, &mut idr, None)
    })?;
    idr.ok_or(Error::Missing("AVC slice"))?;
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
        for _ in 0..count {
            nals.push(parameter(&mut r, 8)?);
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
            has_extension,
        })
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
        let mut idr = None;
        let mut in_band = false;
        scan(packet, length, |nal| {
            if matches!(nal.first().map(|b| b & 31), Some(7 | 15)) {
                let (w, h) = Sps::parse(nal)?.coded;
                max = (max.0.max(w), max.1.max(h));
                in_band = true;
                check(max)
            } else {
                access_nal(nal, &mut idr, entry.as_ref().and_then(|e| e.frame_bits))
            }
        })?;
        if in_band {
            return Err(Error::Invalid("in-band avc1 parameter set"));
        }
        Ok((
            entry.ok_or(Error::Missing("AVC SPS"))?,
            idr.ok_or(Error::Missing("AVC slice"))?,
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

    /// Validate lengths, in-band parameter restrictions and IDR consistency.
    /// In interlace-capable streams require complete frames. Further slice
    /// syntax remains the decoder's responsibility.
    pub fn is_idr(&self, packet: &[u8]) -> Result<bool> {
        let mut idr = None;
        scan(packet, self.nal_length_size, |nal| {
            access_nal(nal, &mut idr, self.frame_bits)
        })?;
        idr.ok_or(Error::Missing("AVC slice"))
    }

    /// Emit Annex B after checking each length-prefixed NAL. Include the
    /// configuration on startup and after a seek or description change.
    pub fn annex_b(&self, packet: &[u8], with_config: bool) -> Result<Vec<u8>> {
        let mut idr = None;
        let config = if with_config { self.config_nals() } else { &[] };
        let out = nal::annex_b(packet, self.nal_length_size, config, |unit| {
            access_nal(unit, &mut idr, self.frame_bits)
        })?;
        idr.ok_or(Error::Missing("AVC slice"))?;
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
