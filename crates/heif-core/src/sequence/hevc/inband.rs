// SPDX-License-Identifier: LGPL-3.0-or-later
//! Resolve a self-contained hev1 parameter change without changing the
//! container's sample bytes, stsd table or description indices.
use super::{Error, HevcEntry, Result, SampleEntry};
use crate::sequence::{Description, SequenceSample};
use std::{borrow::Cow, collections::HashMap};

#[derive(Default)]
pub(super) struct Prefix<'a> {
    units: [&'a [u8]; 3],
    count: usize,
    closed: bool,
    aud: usize,
    length: usize,
    idr_pps: Option<u32>,
}

pub(super) struct Sets<'a> {
    units: [&'a [u8]; 3],
    size: (u32, u32),
    aud: usize,
    length: usize,
}

impl<'a> Prefix<'a> {
    pub(super) fn visit(&mut self, kind: u8, unit: &'a [u8], width: usize) -> Result<()> {
        if (32..=34).contains(&kind) {
            if self.closed || usize::from(kind - 32) != self.count || unit[1] != 1 {
                return Err(Error::Unsupported("incomplete or unordered hev1 update"));
            }
            if unit.len() > u16::MAX as usize {
                return Err(Error::Limit);
            }
            self.units[self.count] = unit;
            self.count += 1;
            self.length += width + unit.len();
        } else if !self.closed && kind == 35 && self.aud == 0 && self.count == 0 {
            self.aud = width + unit.len();
        } else {
            self.closed = true;
            if self.count == 3 && matches!(kind, 19 | 20) {
                let id = crate::HevcSps::idr_pps(unit)?;
                if self.idr_pps.replace(id).is_some_and(|prev| prev != id) {
                    return Err(Error::Invalid("different PPS in HEVC picture"));
                }
            }
        }
        Ok(())
    }

    pub(super) fn finish(self, kind: u8, config: &[u8]) -> Result<Option<Sets<'a>>> {
        if self.count == 0 {
            return Ok(None);
        }
        if self.count != 3 || !matches!(kind, 19 | 20) {
            return Err(Error::Unsupported(
                "hev1 change requires complete IDR parameters",
            ));
        }
        let sps = crate::HevcSps::replacement(
            self.units,
            self.idr_pps.ok_or(Error::Missing("HEVC IDR"))?,
            config,
        )?;
        Ok(Some(Sets {
            units: self.units,
            size: sps.visible,
            aud: self.aud,
            length: self.length,
        }))
    }
}

impl<'a> HevcEntry<'a> {
    pub(in crate::sequence) fn validate_inline_idr(
        &self,
        body: &[u8],
        size: (u32, u32),
    ) -> Result<()> {
        // Validate the would-be output using the same checks as the reader,
        // without allocating a second access unit or copying VCL data.
        let mut prefix = Prefix::default();
        for &nal in self.config_nals() {
            prefix.visit(nal[0] >> 1, nal, self.nal_length_size)?;
        }
        let (_, sets) = self.inspect(body, Some(prefix))?;
        if sets.ok_or(Error::Missing("active HEVC parameters"))?.size != size {
            return Err(Error::Invalid("hev1 switch dimensions"));
        }
        Ok(())
    }

    // (NAL type, whether an explicit prefix replaces the stsd parameter sets).
    // None means the sample still relies on the last configuration.
    pub(in crate::sequence) fn change(&self, packet: &[u8]) -> Result<(u8, Option<bool>)> {
        let (kind, sets) = self.access_unit(packet)?;
        Ok((kind, sets.map(|s| self.config_nals() != s.units)))
    }

    /// Split off a validated parameter prefix. The optional access unit
    /// delimiter and the remaining NAL units keep their original lengths.
    /// For ordinary hvc1 samples the first returned byte slice is empty.
    pub fn sample_parts<'s>(&self, packet: &'s [u8]) -> Result<(&'s [u8], &'s [u8])> {
        if self.in_band {
            if let Some(sets) = self.access_unit(packet)?.1 {
                if self.config_nals() != sets.units {
                    return Err(Error::Invalid("inactive HEVC parameters"));
                }
                return Ok((&packet[..sets.aud], &packet[sets.aud + sets.length..]));
            }
        }
        Ok((&[], packet))
    }

    /// Effective, self-contained hvcC for the current run. Pair this with
    /// [Self::sample_parts] when writing hvc1. The original stsd is unmodified.
    pub fn decoder_configuration(&self) -> Result<Cow<'a, [u8]>> {
        if !self.in_band {
            return Ok(Cow::Borrowed(self.hevc_config));
        }
        if self.nals.is_empty() {
            return Err(Error::Missing("hev1 parameters"));
        }
        let mut record = self.hevc_config[..23].to_vec();
        record[22] = 0;
        for kind in [32, 33, 34, 39, 40] {
            let nals = self.nals.iter().filter(|u| u[0] >> 1 == kind);
            let count = nals.clone().count();
            if count == 0 {
                continue;
            }
            record[22] += 1;
            record.push(kind | 0x80);
            record.extend_from_slice(&(count as u16).to_be_bytes());
            for nal in nals {
                if kind == 33 {
                    let sps = crate::HevcSps::parse(&nal[2..], record[16] & 3, record[17] & 7)?;
                    record[1..13].copy_from_slice(&sps.profile);
                }
                record
                    .try_reserve(nal.len() + 2)
                    .map_err(|_| Error::Limit)?;
                record.extend_from_slice(&(nal.len() as u16).to_be_bytes());
                record.extend_from_slice(nal);
            }
        }
        Ok(Cow::Owned(record))
    }

    pub(in crate::sequence) fn allows_updates(&self) -> bool {
        self.in_band
    }
}

// At most 256 different effective descriptions. Keys borrow the input;
// alternating between sets does not allocate a new copy on every IDR.
#[derive(Default)]
pub(in crate::sequence) struct Runs<'a> {
    physical: Option<usize>,
    active: usize,
    known: HashMap<(usize, [&'a [u8]; 3]), usize>,
}

impl<'a> Runs<'a> {
    pub(in crate::sequence) fn select<E: SampleEntry<'a>>(
        &mut self,
        descriptions: &mut Vec<Description<'a, E>>,
        sample: &SequenceSample<'a>,
        canvas: (u32, u32),
    ) -> Result<usize> {
        let index = sample.description_index as usize - 1;
        if self.physical.replace(index) != Some(index) {
            self.active = index;
        }
        let base = &descriptions[index];
        let Some(original) = base.entry.hevc().filter(|e| e.in_band) else {
            return Ok(index);
        };
        let Some(sets) = original.access_unit(sample.bytes)?.1 else {
            if self.active == index && original.nals.is_empty() {
                return Err(Error::Missing("initial hev1 parameters"));
            }
            return Ok(self.active);
        };
        if !sample.is_sync || sets.size.0 > canvas.0 || sets.size.1 > canvas.1 {
            return Err(Error::Invalid("non-sync or oversized hev1 update"));
        }
        if original.config_nals() == sets.units {
            self.active = index;
        } else if let Some(&cached) = self.known.get(&(index, sets.units)) {
            self.active = cached;
        } else {
            if descriptions.len() >= 256 {
                return Err(Error::Limit);
            }
            if original.config_nals().iter().any(|u| u[0] >> 1 > 34) {
                return Err(Error::Unsupported("hev1 change with configuration SEI"));
            }
            let entry = E::from_hevc(HevcEntry {
                hevc_config: original.hevc_config,
                nal_length_size: original.nal_length_size,
                nals: sets.units.to_vec(),
                independent: Vec::new(),
                in_band: true,
            })?;
            self.active = descriptions.len();
            self.known.insert((index, sets.units), self.active);
            descriptions.push(Description {
                entry,
                width: sets.size.0,
                height: sets.size.1,
                ..*base
            });
        }
        Ok(self.active)
    }
}
