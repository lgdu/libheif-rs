// SPDX-License-Identifier: LGPL-3.0-or-later
//! Common single-layer AVC and VVC framing. Codec-specific access-unit
//! checks run before emission, even when parameter sets are not requested.
use crate::boxes::{ItemError as Error, Reader, Result};

const MAX_PACKET: usize = 256 << 20;
const MAX_NALS: usize = 65_536;

pub(crate) fn length_size(size: usize) -> Result<()> {
    match size {
        1 | 2 | 4 => Ok(()),
        _ => Err(Error::Invalid("NAL length size")),
    }
}

/// Traverse length-prefixed NAL units without copying their contents.
pub fn scan<'a>(
    packet: &'a [u8],
    size: usize,
    mut visit: impl FnMut(&'a [u8]) -> Result<()>,
) -> Result<()> {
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

/// Inspect complete non-empty units in a stream with four-byte length
/// prefixes. As in libheif's split_nal_units_4byte_length_prefixed, an
/// incomplete final unit is omitted. For decoder admission use the strict
/// [crate::scan_nal_units] instead. Both share the packet and NAL ceilings.
pub fn split_nal_units(packet: &[u8]) -> Result<Vec<&[u8]>> {
    let mut units = Vec::new();
    let status = scan(packet, 4, |nal| {
        if !nal.is_empty() {
            units.try_reserve(1).map_err(|_| Error::Limit)?;
            units.push(nal);
        }
        Ok(())
    });
    match status {
        Ok(()) | Err(Error::Truncated) => Ok(units),
        Err(err) => Err(err),
    }
}

#[cfg(test)]
mod nal_split;

pub(crate) fn pack(
    nals: &[&[u8]],
    nal_length_size: usize,
    mut visit: impl FnMut(&[u8]) -> Result<()>,
) -> Result<Vec<u8>> {
    length_size(nal_length_size)?;
    if nals.len() > MAX_NALS {
        return Err(Error::Limit);
    }
    let mut len: usize = 0;
    for &nal in nals {
        if nal.len() > (u32::MAX >> (8 * (4 - nal_length_size))) as usize
            || nal.len() > (MAX_PACKET - len).saturating_sub(nal_length_size)
        {
            return Err(Error::Limit);
        }
        visit(nal)?;
        len += nal_length_size + nal.len();
    }
    let mut out = Vec::new();
    out.try_reserve_exact(len).map_err(|_| Error::Limit)?;
    for nal in nals {
        out.extend_from_slice(&(nal.len() as u32).to_be_bytes()[4 - nal_length_size..]);
        out.extend_from_slice(nal);
    }
    Ok(out)
}

pub(crate) fn annex_b(
    packet: &[u8],
    size: usize,
    config: &[&[u8]],
    mut visit: impl FnMut(&[u8]) -> Result<()>,
) -> Result<Vec<u8>> {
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
    for &nal in config {
        append(nal)?;
    }
    scan(packet, size, |nal| {
        visit(nal)?;
        append(nal)
    })?;
    Ok(out)
}

/// Unescape a parameter set after its NAL header.
pub(crate) fn rbsp(nal: &[u8]) -> Result<Vec<u8>> {
    let mut rbsp = Vec::with_capacity(nal.len());
    let mut zeros = 0;
    for (i, &b) in nal.iter().enumerate() {
        if zeros == 2 && b == 3 {
            if !matches!(nal.get(i + 1), Some(0..=3)) {
                return Err(Error::Invalid("NAL emulation prevention"));
            }
            zeros = 0;
            continue;
        }
        rbsp.push(b);
        zeros = if b == 0 { zeros + 1 } else { 0 };
    }
    Ok(rbsp)
}

pub(crate) struct Bits<'a>(pub &'a [u8], pub usize);
impl Bits<'_> {
    pub(crate) fn read(&mut self, n: usize) -> Result<u32> {
        let mut value = 0;
        for _ in 0..n {
            let byte = self.0.get(self.1 / 8).ok_or(Error::Truncated)?;
            value = (value << 1) | u32::from((byte >> (7 - self.1 % 8)) & 1);
            self.1 += 1;
        }
        Ok(value)
    }

    pub(crate) fn ue(&mut self, max: u32) -> Result<u32> {
        let mut zeros = 0;
        while self.read(1)? == 0 {
            zeros += 1;
            if zeros > 29 {
                return Err(Error::Invalid("exponential Golomb code"));
            }
        }
        let value = (1 << zeros) - 1 + self.read(zeros)?;
        if value > max {
            return Err(Error::Invalid("SPS field"));
        }
        Ok(value)
    }

    pub(crate) fn crop(&mut self, coded: u32, unit: u32) -> Result<u32> {
        let a = self.ue(coded)?;
        let b = self.ue(coded)?;
        coded
            .checked_sub((a + b) * unit)
            .filter(|&visible| visible != 0)
            .ok_or(Error::Invalid("SPS cropping"))
    }
}
