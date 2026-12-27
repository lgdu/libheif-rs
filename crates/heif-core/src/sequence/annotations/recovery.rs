// SPDX-License-Identifier: LGPL-3.0-or-later
//! A recovery map covers physical samples in its own stbl or traf.
// Fragment-local sgpd indices start at 0x10001 (ISO/IEC 14496-12).
use super::{Error, Reader, Result, SequenceMovie, full, table_required};
use crate::sequence::{MAX_SAMPLES, SequenceTrack, table_optional};

pub(in crate::sequence) struct RecoveryGroup<'a> {
    pub kind: [u8; 4],
    pub description: Option<&'a [u8]>,
    pub runs: Option<&'a [u8]>,
    entries: &'a [u8],
}

impl<'a> RecoveryGroup<'a> {
    fn read(table: &'a [u8]) -> Result<Option<Self>> {
        let description = table_optional(table, b"sgpd")?;
        let runs = table_optional(table, b"sbgp")?;
        let mut entries = &[][..];
        let kind = if let Some(desc) = description {
            let mut d = Reader(desc);
            let (version, _) = d.full(1, 0)?;
            let kind = d.fourcc()?;
            if version == 1 && d.uint(4)? != 2 {
                return Err(Error::Unsupported("recovery description length"));
            }
            let n = d.uint(4)?;
            if n == 0 || n > MAX_SAMPLES || d.0.len() != n * 2 {
                return Err(Error::Invalid("recovery descriptions"));
            }
            entries = d.0;
            kind
        } else if let Some(map) = runs {
            full(map)?.fourcc()?
        } else {
            return Ok(None);
        };
        if !matches!(&kind, b"roll" | b"prol") {
            return Err(Error::Unsupported("sample group type"));
        }
        Ok(Some(Self {
            kind,
            description,
            runs,
            entries,
        }))
    }

    fn walk(
        &self,
        count: usize,
        // None denotes a flat table. A traf may use an empty movie sgpd.
        global: Option<&[u8]>,
        mut visit: impl FnMut(usize, usize, Option<i16>),
    ) -> Result<()> {
        let mut map = full(self.runs.ok_or(Error::Missing("recovery map"))?)?;
        if map.fourcc()? != self.kind {
            return Err(Error::Invalid("recovery type"));
        }
        let runs = map.uint(4)?;
        if runs > count || map.0.len() != runs * 8 {
            return Err(Error::Invalid("recovery runs"));
        }
        let mut pos = 0;
        for _ in 0..runs {
            let len = map.uint(4)?;
            let index = map.uint(4)?;
            if len == 0 || len > count - pos {
                return Err(Error::Invalid("recovery run length"));
            }
            let distance = if index == 0 {
                None
            } else {
                let (entries, index) = match global {
                    Some(_) if index >= 0x10000 => (self.entries, index - 0x10000),
                    Some(movie) => (movie, index),
                    None => (self.entries, index),
                };
                if index == 0 || index > entries.len() / 2 {
                    return Err(Error::Invalid("recovery index"));
                }
                Some(i16::from_be_bytes([
                    entries[index * 2 - 2],
                    entries[index * 2 - 1],
                ]))
            };
            visit(pos, len, distance);
            pos += len;
        }
        if pos != count {
            return Err(Error::Invalid("recovery coverage"));
        }
        Ok(())
    }

    pub fn flat(table: &'a [u8], count: usize) -> Result<Option<Self>> {
        let group = Self::read(table)?;
        if let Some(g) = &group {
            if g.description.is_none() || g.runs.is_none() {
                return Err(Error::Unsupported("incomplete audio recovery group"));
            }
            g.walk(count, None, |_, _, _| {})?;
        }
        Ok(group)
    }
}

type Distances = ([u8; 4], Vec<Option<i16>>);

impl SequenceTrack<'_> {
    pub(in crate::sequence) fn recovery(&self, count: usize) -> Result<Option<Distances>> {
        let global = RecoveryGroup::read(self.table)?;
        let descriptions = global.as_ref().map_or(&[][..], |g| g.entries);
        let mut kind = global.as_ref().map(|g| g.kind);
        let mut out = Vec::new();
        if let Some(g) = global.filter(|g| g.runs.is_some()) {
            if g.description.is_none() {
                return Err(Error::Invalid("missing movie recovery descriptions"));
            }
            let mut sizes = full(table_required(self.table, b"stsz")?)?;
            sizes.take(4)?;
            let prefix = sizes.uint(4)?;
            if prefix > count {
                return Err(Error::Invalid("initial recovery coverage"));
            }
            out.resize(count, None);
            g.walk(prefix, None, |p, n, d| out[p..p + n].fill(d))?;
        }
        for section in &self.side {
            let Some(g) = RecoveryGroup::read(section.table)? else {
                continue;
            };
            if kind.replace(g.kind).is_some_and(|k| k != g.kind) {
                return Err(Error::Unsupported("mixed recovery types"));
            }
            out.resize(count, None);
            let start = section.first;
            g.walk(section.count, Some(descriptions), |p, n, d| {
                out[start + p..start + p + n].fill(d);
            })?;
        }
        if out.is_empty() && kind.is_some() {
            return Err(Error::Invalid("missing recovery map"));
        }
        Ok(kind.map(|k| (k, out)))
    }
}

impl SequenceMovie<'_> {
    /// Resolve one roll or prol sample group in physical decode order.
    /// The FourCC identifies the recovery type. A missing group returns
    /// None. Within the vector, None means the sample has no group, while
    /// Some(0) preserves an explicitly signalled zero distance.
    pub fn recovery_distances(&self, id: u32) -> Result<Option<Distances>> {
        let track = self.track(id).ok_or(Error::Missing("track ID"))?;
        track.recovery(self.sample_iter(id)?.len())
    }
}
