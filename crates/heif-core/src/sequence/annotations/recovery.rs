// SPDX-License-Identifier: LGPL-3.0-or-later
//! A recovery map covers physical samples in its own stbl or traf.
// Fragment-local sgpd indices start at 0x10001 (ISO/IEC 14496-12).
use super::{Error, Reader, Result, SequenceMovie, full, table_required};
use crate::sequence::{Boxes, MAX_SAMPLES, SequenceTrack};
use std::{collections::BTreeMap, ops::Range};

pub(in crate::sequence) struct RecoveryGroup<'a> {
    pub kind: [u8; 4],
    pub description: Option<&'a [u8]>,
    pub runs: Option<&'a [u8]>,
    entries: &'a [u8],
}

impl<'a> RecoveryGroup<'a> {
    // sgpd and sbgp are unique per grouping type, not per track. A
    // fragment can bind one map to a local sgpd and another to the movie.
    fn read(table: &'a [u8]) -> Result<BTreeMap<[u8; 4], Self>> {
        let mut groups = BTreeMap::new();
        for b in Boxes::new(table) {
            let b = b?;
            let desc = match &b.kind {
                b"sgpd" => true,
                b"sbgp" => false,
                _ => continue,
            };
            let mut d = Reader(b.payload);
            let (version, _) = d.full(u8::from(desc), 0)?;
            let kind = d.fourcc()?;
            if !matches!(&kind, b"roll" | b"prol") {
                return Err(Error::Unsupported("sample group type"));
            }
            let group = groups.entry(kind).or_insert(Self {
                kind,
                description: None,
                runs: None,
                entries: &[],
            });
            if desc {
                if group.description.replace(b.payload).is_some() {
                    return Err(Error::Invalid("duplicate recovery descriptions"));
                }
                if version == 1 && d.uint(4)? != 2 {
                    return Err(Error::Unsupported("recovery description length"));
                }
                let n = d.uint(4)?;
                if n == 0 || n > MAX_SAMPLES || d.0.len() != n * 2 {
                    return Err(Error::Invalid("recovery descriptions"));
                }
                group.entries = d.0;
            } else if group.runs.replace(b.payload).is_some() {
                return Err(Error::Invalid("duplicate recovery map"));
            }
        }
        Ok(groups)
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

    pub fn flat(table: &'a [u8], count: usize) -> Result<Vec<Self>> {
        let groups = Self::read(table)?;
        for g in groups.values() {
            if g.description.is_none() || g.runs.is_none() {
                return Err(Error::Unsupported("incomplete audio recovery group"));
            }
            g.walk(count, None, |_, _, _| {})?;
        }
        Ok(groups.into_values().collect())
    }
}

type Distances = ([u8; 4], Vec<Option<i16>>);

impl SequenceTrack<'_> {
    pub(in crate::sequence) fn recovery(&self, count: usize) -> Result<Vec<Distances>> {
        let global = RecoveryGroup::read(self.table)?;
        let mut out = BTreeMap::new();
        for (&kind, g) in global.iter().filter(|(_, g)| g.runs.is_some()) {
            if g.description.is_none() {
                return Err(Error::Invalid("missing movie recovery descriptions"));
            }
            let mut sizes = full(table_required(self.table, b"stsz")?)?;
            sizes.take(4)?;
            let prefix = sizes.uint(4)?;
            if prefix > count {
                return Err(Error::Invalid("initial recovery coverage"));
            }
            let values = out.entry(kind).or_insert_with(|| vec![None; count]);
            g.walk(prefix, None, |p, n, d| values[p..p + n].fill(d))?;
        }
        for section in &self.side {
            let start = section.first;
            for (kind, g) in RecoveryGroup::read(section.table)? {
                let descriptions = global.get(&kind).map_or(&[][..], |g| g.entries);
                let values = out.entry(kind).or_insert_with(|| vec![None; count]);
                g.walk(section.count, Some(descriptions), |p, n, d| {
                    values[start + p..start + p + n].fill(d);
                })?;
            }
        }
        if global.keys().any(|kind| !out.contains_key(kind)) {
            return Err(Error::Invalid("missing recovery map"));
        }
        Ok(out.into_iter().collect())
    }
}

impl SequenceMovie<'_> {
    /// Resolve all roll and prol groups in physical decode order. An entry
    /// of None means ungrouped, distinct from an explicit zero distance.
    /// Group types are returned in FourCC order.
    pub fn recovery_groups(&self, id: u32) -> Result<Vec<Distances>> {
        let track = self.track(id).ok_or(Error::Missing("track ID"))?;
        track.recovery(self.sample_iter(id)?.len())
    }

    /// Resolve one recovery group. Use [Self::recovery_groups] if roll
    /// and prol coexist. Never silently discard either type.
    pub fn recovery_distances(&self, id: u32) -> Result<Option<Distances>> {
        let mut groups = self.recovery_groups(id)?;
        if groups.len() > 1 {
            return Err(Error::Unsupported("multiple recovery groups"));
        }
        Ok(groups.pop())
    }

    /// Physical audio packets to feed and discard before `target` when
    /// restarting a decoder. A missing group yields None, not a guarantee
    /// of zero preroll. Both recovery types must be satisfied. This range
    /// can cross fragment boundaries. Edits and codec-specific priming
    /// still apply to the decoded audio.
    pub fn audio_preroll(&self, id: u32, target: usize) -> Result<Option<Range<usize>>> {
        let track = self.track(id).ok_or(Error::Missing("audio track"))?;
        if &track.handler != b"soun" {
            return Err(Error::Invalid("not an audio track"));
        }
        self.recovery_preroll(track, target)
    }

    /// Earlier physical metadata records to feed before the requested sample.
    /// Preserve missing versus explicit zero recovery, even across fragments.
    pub fn metadata_preroll(&self, id: u32, target: usize) -> Result<Option<Range<usize>>> {
        let track = self.track(id).ok_or(Error::Missing("track ID"))?;
        if &track.handler != b"meta" {
            return Err(Error::Invalid("not a metadata track"));
        }
        self.recovery_preroll(track, target)
    }

    fn recovery_preroll(
        &self,
        track: &SequenceTrack<'_>,
        target: usize,
    ) -> Result<Option<Range<usize>>> {
        let mut packets = self.sample_iter(track.id)?;
        if target >= packets.len() {
            return Err(Error::Invalid("packet index"));
        }
        let mut back = None;
        for (_, group) in track.recovery(packets.len())? {
            if let Some(distance) = group[target] {
                if distance > 0 {
                    return Err(Error::Unsupported("forward recovery"));
                }
                back = Some(back.unwrap_or(0).max(usize::from(distance.unsigned_abs())));
            }
        }
        let Some(back) = back else { return Ok(None) };
        let start = target
            .checked_sub(back)
            .ok_or(Error::Unsupported("insufficient preroll"))?;
        let first = packets.nth(start).ok_or(Error::Missing("preroll packet"))?;
        if !first.is_sync
            || packets
                .take(back)
                .any(|s| s.description_index != first.description_index)
        {
            return Err(Error::Unsupported("dependent preroll"));
        }
        Ok(Some(start..target))
    }
}
