// SPDX-License-Identifier: LGPL-3.0-or-later
//! AVC configuration records and length-prefixed AVC access units.
//! NAL units passed to the writers do not include prefixes or start codes.
use crate::boxes::{ItemError as Error, Reader, Result};

mod sps;
pub use sps::Sps;

const MAX_PACKET: usize = 256 << 20;
const MAX_NALS: usize = 65_536;

fn length_size(size: usize) -> Result<()> {
    match size {
        1 | 2 | 4 => Ok(()),
        _ => Err(Error::Invalid("AVC NAL length size")),
    }
}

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

fn access_nal(nal: &[u8], idr: &mut Option<bool>) -> Result<()> {
    match kind(nal)? {
        slice @ (1 | 5) => {
            // The first unsigned Exp-Golomb field is first_mb_in_slice.
            // Its code is a single one bit exactly when the value is zero.
            if (nal[1] & 0x80 != 0) != idr.is_none() {
                return Err(Error::Invalid("AVC access unit picture count"));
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

fn scan(packet: &[u8], size: usize, mut visit: impl FnMut(&[u8]) -> Result<()>) -> Result<()> {
    length_size(size)?;
    if packet.len() > MAX_PACKET {
        return Err(Error::Limit);
    }
    let mut r = Reader(packet);
    for _ in 0..MAX_NALS {
        if r.0.is_empty() {
            return Ok(());
        }
        let len = r.uint(size)?;
        visit(r.take(len)?)?;
    }
    if r.0.is_empty() {
        Ok(())
    } else {
        Err(Error::Limit)
    }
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
    length_size(nal_length_size)?;
    if nals.len() > MAX_NALS {
        return Err(Error::Limit);
    }
    let mut len = 0;
    let mut idr = None;
    for &nal in nals {
        if nal.len() > (u32::MAX >> (8 * (4 - nal_length_size))) as usize
            || nal.len() + nal_length_size > MAX_PACKET - len
        {
            return Err(Error::Limit);
        }
        access_nal(nal, &mut idr)?;
        len += nal_length_size + nal.len();
    }
    idr.ok_or(Error::Missing("AVC slice"))?;
    let mut out = Vec::new();
    out.try_reserve_exact(len).map_err(|_| Error::Limit)?;
    for nal in nals {
        out.extend_from_slice(&(nal.len() as u32).to_be_bytes()[4 - nal_length_size..]);
        out.extend_from_slice(nal);
    }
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
            let info = Sps::parse(nal)?;
            if layout.replace(info).is_some_and(|old| old != info) {
                return Err(Error::Unsupported("AVC layout change within avcC"));
            }
            nals.push(nal);
        }
        let sps = layout.ok_or(Error::Missing("AVC SPS"))?;
        let count = r.uint(1)?;
        if count == 0 {
            return Err(Error::Missing("AVC PPS"));
        }
        for _ in 0..count {
            nals.push(parameter(&mut r, 8)?);
        }
        // Older encoders omit these bytes. libheif 1.23.7 writes the
        // reserved bits as zeros here, so compare only the defined bits.
        if !r.0.is_empty() && extended(header[1]) {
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
        })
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
    /// Slice payload syntax remains the decoder's responsibility.
    pub fn is_idr(&self, packet: &[u8]) -> Result<bool> {
        let mut idr = None;
        scan(packet, self.nal_length_size, |nal| {
            access_nal(nal, &mut idr)
        })?;
        idr.ok_or(Error::Missing("AVC slice"))
    }

    /// Emit Annex B after checking each length-prefixed NAL. Include the
    /// configuration on startup and after a seek or description change.
    pub fn annex_b(&self, packet: &[u8], with_config: bool) -> Result<Vec<u8>> {
        let mut out = Vec::new();
        let mut append = |nal: &[u8]| {
            if nal.len() + 4 > MAX_PACKET - out.len() {
                return Err(Error::Limit);
            }
            out.try_reserve(nal.len() + 4).map_err(|_| Error::Limit)?;
            out.extend_from_slice(&[0, 0, 0, 1]);
            out.extend_from_slice(nal);
            Ok(())
        };
        if with_config {
            for &nal in &self.nals {
                append(nal)?;
            }
        }
        let mut idr = None;
        scan(packet, self.nal_length_size, |nal| {
            access_nal(nal, &mut idr)?;
            append(nal)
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
