// SPDX-License-Identifier: LGPL-3.0-or-later
use crate::boxes::{ItemError as Error, Reader, Result};

/// International Atomic Time clock as carried in a taic full box.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct TaiClockInfo {
    pub time_uncertainty: u64,
    pub clock_resolution: u32,
    pub clock_drift_rate: i32,
    pub clock_type: u8,
}

impl TaiClockInfo {
    pub(crate) fn parse(data: &[u8]) -> Result<Self> {
        let mut r = Reader(data);
        r.full(0, 0)?;
        let clock = Self {
            time_uncertainty: u64::from_be_bytes(r.take(8)?.try_into().unwrap()),
            clock_resolution: u32::from_be_bytes(r.fourcc()?),
            clock_drift_rate: i32::from_be_bytes(r.fourcc()?),
            clock_type: r.uint(1)? as u8 >> 6,
        };
        r.end()?;
        Ok(clock)
    }

    pub(crate) fn encode(self) -> Result<Vec<u8>> {
        if self.clock_type > 3 {
            return Err(Error::Invalid("TAI clock type"));
        }
        let mut v = vec![0; 4];
        v.extend(self.time_uncertainty.to_be_bytes());
        v.extend(self.clock_resolution.to_be_bytes());
        v.extend(self.clock_drift_rate.to_be_bytes());
        v.push(self.clock_type << 6);
        Ok(v)
    }
}

/// A TAI packet, independent of the presentation and decode timestamps.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct TaiTimestamp {
    pub tai_timestamp: u64,
    pub synchronization_state: bool,
    pub timestamp_generation_failure: bool,
    pub timestamp_is_modified: bool,
}

impl TaiTimestamp {
    /// Decode the nine-byte stai packet (also used after the itai header).
    pub fn from_packet(data: &[u8]) -> Result<Self> {
        let mut r = Reader(data);
        let tai_timestamp = u64::from_be_bytes(r.take(8)?.try_into().unwrap());
        let flags = r.uint(1)?;
        r.end()?;
        Ok(Self {
            tai_timestamp,
            synchronization_state: flags & 128 != 0,
            timestamp_generation_failure: flags & 64 != 0,
            timestamp_is_modified: flags & 32 != 0,
        })
    }
    pub fn to_packet(self) -> [u8; 9] {
        let mut out = [0; 9];
        out[..8].copy_from_slice(&self.tai_timestamp.to_be_bytes());
        out[8] = u8::from(self.synchronization_state) << 7
            | u8::from(self.timestamp_generation_failure) << 6
            | u8::from(self.timestamp_is_modified) << 5;
        out
    }
}

pub(crate) fn utf8(bytes: &[u8]) -> Result<&str> {
    if bytes.contains(&0) {
        return Err(Error::Invalid("embedded NUL"));
    }
    std::str::from_utf8(bytes).map_err(|_| Error::Invalid("annotation UTF-8"))
}

pub(crate) fn string<'a>(r: &mut Reader<'a>) -> Result<&'a str> {
    let n =
        r.0.iter()
            .position(|&b| b == 0)
            .ok_or(Error::Invalid("missing string terminator"))?;
    utf8(&r.take(n + 1)?[..n])
}

pub(crate) fn terminated(value: &str) -> Result<Vec<u8>> {
    utf8(value.as_bytes())?;
    let mut out = value.as_bytes().to_vec();
    out.push(0);
    Ok(out)
}
