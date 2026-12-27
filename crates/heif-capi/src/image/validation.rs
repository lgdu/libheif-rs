// SPDX-License-Identifier: LGPL-3.0-or-later
//! Validation at the boundary between writable C storage and typed pixels.
//! Logical precision, physical storage size and channel count are distinct.
use super::{INTERLEAVED, Image, RGB, writable::subsampled};
use crate::{Error, Failure, error};

pub(super) fn sample_bytes(depth: i32) -> usize {
    match depth {
        1..=128 => (depth as usize).div_ceil(8).next_power_of_two(),
        _ => 0,
    }
}

/// Fill a contiguous channel or visible row, including all packed components.
pub(crate) fn fill_channel(data: Option<&mut [u8]>, depth: i32, value: u64) -> Result<(), Error> {
    let data = data.ok_or(crate::ffi::BAD)?;
    let unit = sample_bytes(depth);
    if !(1..=8).contains(&unit) || data.len() % unit != 0 {
        return Err(crate::ffi::BAD);
    }
    if unit == 1 {
        data.fill(value as u8);
        return Ok(());
    }
    let bytes = value.to_ne_bytes();
    let first = if cfg!(target_endian = "little") {
        0
    } else {
        8 - unit
    };
    for word in data.chunks_exact_mut(unit) {
        word.copy_from_slice(&bytes[first..first + unit]);
    }
    Ok(())
}

impl Image {
    /// Unknown custom components can accompany one canonical visual plane
    /// set. Looking up only the first plane of each kind misses duplicates.
    pub(crate) fn check_plane_layout(&self) -> Result<(), Error> {
        let required: &[i32] = match (self.colorspace, self.chroma) {
            (0, 1..=3) => &[0, 1, 2],
            (RGB, 3) => &[3, 4, 5],
            (RGB, 10..=15) => &[INTERLEAVED],
            (0 | 2, 0) => &[0],
            (4, 0) => &[11],
            _ => return Err(error(5, 2006, c"Image has no defined plane layout")),
        };
        let invalid = error(5, 2006, c"Invalid plane layout for this image format");
        let mut seen = [false; 12];
        let channels = self.channels.iter().map(|c| c.plane.channel);
        let extra = self.components.extra.iter().map(|c| c.info.channel);
        for ch in channels.chain(extra).filter(|&ch| ch != 65535) {
            let alpha = ch == 6 && self.chroma < 10 && self.colorspace != 4;
            if !alpha && !required.contains(&ch) {
                return Err(match ch {
                    12 => error(5, 2006, c"Unexpected depth plane"),
                    1 => error(5, 2006, c"Unexpected Cb plane"),
                    _ => invalid,
                });
            }
            if std::mem::replace(&mut seen[ch as usize], true) {
                return Err(match ch {
                    3 => error(5, 2006, c"Image has more than one R plane"),
                    6 => error(5, 2006, c"Image has more than one alpha plane"),
                    _ => error(5, 2006, c"Duplicate colour plane"),
                });
            }
            let (_, _, _, w, h) = self.plane(ch).ok_or(invalid)?;
            if (w, h) != subsampled(self.chroma, ch, self.width, self.height) {
                return Err(invalid);
            }
        }
        if let Some(&ch) = required.iter().find(|&&ch| !seen[ch as usize]) {
            return Err(match ch {
                5 => error(5, 2006, c"Image has no B plane"),
                2 => error(5, 2006, c"Image has no Cr plane"),
                _ => error(5, 2006, c"Image is missing a required plane"),
            });
        }
        Ok(())
    }

    pub(crate) fn check_conversion_layout(&self) -> Result<(), Error> {
        self.check_plane_layout()
            .map_err(|_| error(4, 3001, c"Unsupported image plane layout"))
    }

    pub(crate) fn check_encoding_layout(&self) -> Result<(), Error> {
        if self.colorspace >= 3 {
            return Err(Failure::Conversion.into());
        }
        self.check_plane_layout()?;
        self.check_sample_value_ranges()
    }

    pub(super) fn check_sample_value_ranges(&self) -> Result<(), Error> {
        for channel in &self.channels {
            let p = &channel.plane;
            check_samples(
                &p.pixels[channel.offset..],
                channel.stride as usize,
                p.width,
                p.height,
                p.range,
                p.channel,
                self.chroma,
            )?;
        }
        for e in self.components.extra.iter().filter(|e| e.info.format == 0) {
            let i = e.info;
            check_samples(
                e.bytes(),
                e.stride,
                i.width,
                i.height,
                i.bits,
                i.channel,
                self.chroma,
            )?;
        }
        Ok(())
    }
}

fn check_samples(
    data: &[u8],
    stride: usize,
    w: u32,
    h: u32,
    bits: i32,
    channel: i32,
    chroma: i32,
) -> Result<(), Error> {
    let unit = sample_bytes(bits);
    if unit == 0 || unit * 8 == bits as usize {
        return Ok(());
    }
    let count = match (channel, chroma) {
        (10, 10 | 12 | 14) => 3,
        (10, 11 | 13 | 15) => 4,
        _ => 1,
    };
    let row_bytes = (w as usize)
        .checked_mul(count * unit)
        .ok_or(Failure::Limit)?;
    let big = match (channel, chroma) {
        (10, 12 | 13) => true,
        (10, 14 | 15) => false,
        _ => cfg!(target_endian = "big"),
    };
    if stride < row_bytes || stride == 0 {
        return Err(Failure::Invalid.into());
    }
    for y in 0..h as usize {
        let start = y.checked_mul(stride).ok_or(Failure::Limit)?;
        let row = data
            .get(start..)
            .and_then(|s| s.get(..row_bytes))
            .ok_or(Failure::Invalid)?;
        for v in row.chunks_exact(unit) {
            let high = if big { v[0] } else { v[unit - 1] };
            let valid = if unit <= 2 {
                high >> (bits % 8) == 0
            } else {
                let mut bytes = [0; 16];
                let n = if big {
                    bytes[16 - unit..].copy_from_slice(v);
                    u128::from_be_bytes(bytes)
                } else {
                    bytes[..unit].copy_from_slice(v);
                    u128::from_le_bytes(bytes)
                };
                n >> bits == 0
            };
            if !valid {
                return Err(error(
                    5,
                    2006,
                    match channel {
                        2 => c"Cr sample exceeds its bit depth",
                        6 => c"alpha sample exceeds its bit depth",
                        _ => c"Plane contains sample values that exceed its bit depth",
                    },
                ));
            }
        }
    }
    Ok(())
}
