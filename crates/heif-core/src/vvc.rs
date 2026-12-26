// SPDX-License-Identifier: LGPL-3.0-or-later
//! Single-layer VVC configuration records and framed `vvc1` samples.
//! All configuration APIs include the four version and flag bytes of vvcC.
//! NALs passed to the writers exclude both length prefixes and start codes.
use crate::boxes::{ItemError as Error, Reader, Result};
use crate::nal;
mod sps;
pub use sps::Sps;

const MAX_CONFIG: usize = 16 << 20;
const MAX_PARAMETERS: usize = 4096;

fn kind(unit: &[u8]) -> Result<u8> {
    // The first byte consists of two zero bits and the six-bit layer ID.
    if unit.len() < 3
        || unit[0] != 0
        || unit[1] & 7 == 0
        || unit.windows(3).any(|b| b[0] == 0 && b[1] == 0 && b[2] <= 2)
    {
        return Err(Error::Invalid("VVC NAL header or start code"));
    }
    Ok(unit[1] >> 3)
}

/// Count standalone picture headers and those embedded in slice headers.
pub fn picture_count(packet: &[u8], size: usize) -> Result<usize> {
    let mut count = 0;
    nal::scan(packet, size, |unit| {
        let k = kind(unit)?;
        if k == 19 || (k <= 11 && unit[2] & 0x80 != 0) {
            count += 1;
        }
        Ok(())
    })?;
    Ok(count)
}

/// Check every SPS in a length-prefixed stream. Return the maximum dimensions
/// before applying any conformance window.
pub fn max_coded_size(packet: &[u8], size: usize) -> Result<(u32, u32)> {
    let mut max = (0, 0);
    nal::scan(packet, size, |unit| {
        if kind(unit)? == 15 {
            let (w, h) = Sps::parse(unit)?.coded;
            max = (w.max(max.0), h.max(max.1));
        }
        Ok(())
    })?;
    if max.0 == 0 {
        return Err(Error::Missing("VVC SPS"));
    }
    Ok(max)
}

#[derive(Default)]
struct AccessUnit {
    header: bool,
    slice: Option<u8>,
}
impl AccessUnit {
    fn push(&mut self, unit: &[u8]) -> Result<()> {
        let k = kind(unit)?;
        match k {
            // TRAIL, STSA, RADL, RASL, IDR, CRA and GDR.
            0..=3 | 7..=10 => {
                if unit[2] & 0x80 != 0 {
                    self.picture_header()?;
                }
                if !self.header || self.slice.replace(k).is_some_and(|old| old != k) {
                    return Err(Error::Invalid("VVC slice header or type"));
                }
            }
            19 => self.picture_header()?,
            // Prefix/suffix APS, AUD, EOS, EOB, SEI, filler.
            17 | 18 | 20..=25 => {}
            12..=16 => return Err(Error::Invalid("in-band vvc1 parameter set")),
            _ => return Err(Error::Unsupported("VVC NAL type")),
        }
        Ok(())
    }
    fn picture_header(&mut self) -> Result<()> {
        if self.header {
            return Err(Error::Invalid("multiple VVC pictures"));
        }
        self.header = true;
        Ok(())
    }
    fn finish(self) -> Result<u8> {
        self.slice.ok_or(Error::Missing("VVC slice"))
    }
}

/// Write one framed sample. VPS, SPS and PPS belong in the separate vvcC.
pub fn pack(nals: &[&[u8]], nal_length_size: usize) -> Result<Vec<u8>> {
    let mut au = AccessUnit::default();
    let out = nal::pack(nals, nal_length_size, |unit| au.push(unit))?;
    au.finish()?;
    Ok(out)
}

fn config_kind(k: u8) -> Result<()> {
    if !matches!(k, 12..=17 | 23 | 24) {
        return Err(Error::Unsupported("vvcC array type"));
    }
    Ok(())
}

/// Construct a vvcC FullBox payload from parameter sets. Use the SPS
/// profile, tier, level and constraints when present. Frame rate is left
/// unspecified since sample durations are independent container fields.
pub fn configuration(nals: &[&[u8]], nal_length_size: usize) -> Result<Vec<u8>> {
    nal::length_size(nal_length_size)?;
    if nals.len() > MAX_PARAMETERS {
        return Err(Error::Limit);
    }
    let mut arrays: [Vec<&[u8]>; 32] = Default::default();
    let mut bytes = 0;
    for &unit in nals {
        if unit.len() > u16::MAX.into() || unit.len() + 2 > MAX_CONFIG - bytes {
            return Err(Error::Limit);
        }
        bytes += unit.len() + 2;
        let k = kind(unit)?;
        config_kind(k)?;
        arrays[k as usize].push(unit);
    }
    let (sps, ptl) = Sps::with_ptl(arrays[15].first().ok_or(Error::Missing("VVC SPS"))?)?;
    let mut out = vec![
        0,
        0,
        0,
        0,
        0xf8 | (((nal_length_size - 1) as u8) << 1) | u8::from(!ptl.is_empty()),
    ];
    if !ptl.is_empty() {
        out.extend([
            0,
            (sps.sublayers << 4) | sps.chroma,
            ((sps.depth - 8) << 5) | 31,
        ]);
        out.extend(ptl);
        out.extend((sps.coded.0 as u16).to_be_bytes());
        out.extend((sps.coded.1 as u16).to_be_bytes());
        out.extend([0, 0]);
    }
    out.push(arrays.iter().filter(|a| !a.is_empty()).count() as u8);
    for (k, units) in arrays.iter().enumerate().filter(|(_, a)| !a.is_empty()) {
        out.push(0x80 | k as u8);
        if matches!(k, 12 | 13) {
            // OPI and DCI arrays have a single unit and no num_nalus.
            if units.len() != 1 {
                return Err(Error::Invalid("VVC OPI or DCI count"));
            }
        } else {
            out.extend((units.len() as u16).to_be_bytes());
        }
        for unit in units {
            out.extend((unit.len() as u16).to_be_bytes());
            out.extend_from_slice(unit);
        }
    }
    VvcEntry::parse(&out)?;
    Ok(out)
}

/// Decoder configuration of a `vvc1` item or sample description.
#[derive(Clone, Debug)]
pub struct VvcEntry<'a> {
    /// Entire vvcC payload including version and flags.
    pub vvc_config: &'a [u8],
    pub nal_length_size: usize,
    nals: Vec<&'a [u8]>,
    sps: Sps,
}

struct Summary {
    layers: u8,
    chroma: u8,
    depth: u8,
    coded: (u32, u32),
}
impl Summary {
    fn parse(r: &mut Reader<'_>) -> Result<Self> {
        let fields = r.uint(2)?;
        let layers = (fields >> 4 & 7) as u8;
        let chroma = (fields & 3) as u8;
        let sample = r.uint(1)?;
        let depth = (sample >> 5) as u8 + 8;
        if layers == 0 || sample & 31 != 31 {
            return Err(Error::Invalid("vvcC sublayers or bit depth"));
        }
        let len = r.uint(1)? & 0x3f;
        if len == 0 {
            return Err(Error::Invalid("vvcC constraint size"));
        }
        r.take(2 + len)?;
        if layers > 1 {
            let flags = r.uint(1)?;
            if flags & (0xff >> (layers - 1)) != 0 {
                return Err(Error::Invalid("vvcC sublayer flags"));
            }
            r.take(flags.count_ones() as usize)?;
        }
        let profiles = r.uint(1)?;
        r.take(4 * profiles)?;
        let coded = (r.uint(2)? as u32, r.uint(2)? as u32);
        r.take(2)?; // avg_frame_rate
        Ok(Self {
            layers,
            chroma,
            depth,
            coded,
        })
    }
}

impl<'a> VvcEntry<'a> {
    /// Check the full configuration, all parameter lengths and types, and
    /// the layout advertised by every SPS and PPS before native decoding.
    pub fn parse(vvc_config: &'a [u8]) -> Result<Self> {
        if vvc_config.len() > MAX_CONFIG {
            return Err(Error::Limit);
        }
        let mut r = Reader(vvc_config);
        r.full(0, 0)?;
        let header = r.uint(1)?;
        if header & 0xf8 != 0xf8 {
            return Err(Error::Invalid("vvcC reserved bits"));
        }
        let nal_length_size = 1 + (header >> 1 & 3);
        nal::length_size(nal_length_size)?;
        let summary = if header & 1 != 0 {
            Some(Summary::parse(&mut r)?)
        } else {
            None
        };
        let mut nals = Vec::new();
        let mut seen = 0u32;
        let mut sps_ids = 0u16;
        let mut vps_ids = 1u16; // VPS zero is implicitly present
        let mut info: Option<Sps> = None;
        for _ in 0..r.uint(1)? {
            let desc = r.uint(1)? as u8;
            let k = desc & 31;
            config_kind(k)?;
            if desc & 0x60 != 0 || seen & (1 << k) != 0 {
                return Err(Error::Invalid("vvcC array header"));
            }
            seen |= 1 << k;
            let count = if matches!(k, 12 | 13) { 1 } else { r.uint(2)? };
            if count == 0 {
                return Err(Error::Invalid("empty vvcC array"));
            }
            if count + nals.len() > MAX_PARAMETERS {
                return Err(Error::Limit);
            }
            for _ in 0..count {
                let size = r.uint(2)?;
                let unit = r.take(size)?;
                if kind(unit)? != k {
                    return Err(Error::Invalid("vvcC parameter set type"));
                }
                if k == 14 {
                    let id = 1 << (unit[2] >> 4);
                    if vps_ids & id != 0 {
                        return Err(Error::Invalid("duplicate VVC VPS ID"));
                    }
                    vps_ids |= id;
                } else if k == 15 {
                    let item = Sps::parse(unit)?;
                    let bit = 1 << item.id;
                    if sps_ids & bit != 0 {
                        return Err(Error::Invalid("duplicate VVC SPS ID"));
                    }
                    if vps_ids & (1 << item.vps_id) == 0 {
                        return Err(Error::Missing("VVC VPS"));
                    }
                    if let Some(prev) = info {
                        if (item.coded, item.visible, item.depth, item.chroma)
                            != (prev.coded, prev.visible, prev.depth, prev.chroma)
                        {
                            return Err(Error::Unsupported("VVC layout change within vvcC"));
                        }
                    }
                    if summary.as_ref().is_some_and(|v| {
                        v.coded != item.coded
                            || v.depth != item.depth
                            || v.chroma != item.chroma
                            || v.layers < item.sublayers
                    }) {
                        return Err(Error::Invalid("vvcC and SPS layout"));
                    }
                    sps_ids |= bit;
                    info = Some(item);
                }
                nals.push(unit);
            }
        }
        r.end()?;
        let sps = info.ok_or(Error::Missing("VVC SPS"))?;
        let mut pps_ids = 0u64;
        for unit in nals.iter().filter(|u| u[1] >> 3 == 16) {
            let bit = 1 << sps::picture_set(unit, sps_ids, sps.coded)?;
            if pps_ids & bit != 0 {
                return Err(Error::Invalid("duplicate VVC PPS ID"));
            }
            pps_ids |= bit;
        }
        if pps_ids == 0 {
            return Err(Error::Missing("VVC PPS"));
        }
        Ok(Self {
            vvc_config,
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
    fn slice_type(&self, packet: &[u8]) -> Result<u8> {
        let mut au = AccessUnit::default();
        nal::scan(packet, self.nal_length_size, |unit| au.push(unit))?;
        au.finish()
    }
    /// True for IDR_W_RADL or IDR_N_LP, excluding CRA.
    pub fn is_idr(&self, packet: &[u8]) -> Result<bool> {
        Ok(matches!(self.slice_type(packet)?, 7 | 8))
    }
    /// True for instantaneous decoder refresh (IDR) or clean random access (CRA).
    pub fn is_irap(&self, packet: &[u8]) -> Result<bool> {
        Ok(matches!(self.slice_type(packet)?, 7..=9))
    }
    /// Emit a validated Annex B stream. Prepend the parameter sets at the
    /// start of a new decoder session and on random access.
    pub fn annex_b(&self, packet: &[u8], with_config: bool) -> Result<Vec<u8>> {
        let mut au = AccessUnit::default();
        let config = if with_config { self.config_nals() } else { &[] };
        let out = nal::annex_b(packet, self.nal_length_size, config, |unit| au.push(unit))?;
        au.finish()?;
        Ok(out)
    }
}
