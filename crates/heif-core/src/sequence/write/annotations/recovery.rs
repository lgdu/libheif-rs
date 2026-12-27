// SPDX-License-Identifier: LGPL-3.0-or-later
//! Keep flat recovery groups borrowed. When copying a fragmented track
//! into a flat movie, renumber distances and merge runs across boundaries.
use super::{Error, Result, Writer};
use crate::sequence::{SequenceTrack, annotations::RecoveryGroup};
use std::{borrow::Cow, collections::BTreeMap};

pub(in crate::sequence::write) struct Recovery<'a> {
    pub descriptions: Cow<'a, [u8]>,
    pub runs: Cow<'a, [u8]>,
}

impl<'a> Recovery<'a> {
    pub fn copy(t: &SequenceTrack<'a>, count: usize, fragmented: bool) -> Result<Option<Self>> {
        if !fragmented {
            return RecoveryGroup::flat(t.table, count)?
                .map(|g| {
                    Ok(Self {
                        descriptions: Cow::Borrowed(
                            g.description.ok_or(Error::Missing("recovery sgpd"))?,
                        ),
                        runs: Cow::Borrowed(g.runs.ok_or(Error::Missing("recovery sbgp"))?),
                    })
                })
                .transpose();
        }
        let Some((kind, distances)) = t.recovery(count)? else {
            return Ok(None);
        };
        let mut desc = Writer(Vec::new());
        desc.u32(1 << 24);
        desc.0.extend(kind);
        desc.u32(2);
        desc.u32(0);
        let mut map = Writer(Vec::new());
        map.u32(0);
        map.0.extend(kind);
        map.u32(0);
        let mut ids = BTreeMap::new();
        for run in distances.chunk_by(|a, b| a == b) {
            let index = if let Some(distance) = run[0] {
                let next = ids.len() as u32 + 1;
                *ids.entry(distance).or_insert_with(|| {
                    desc.0.extend(distance.to_be_bytes());
                    next
                })
            } else {
                0
            };
            map.u32(run.len() as u32);
            map.u32(index);
        }
        if ids.is_empty() {
            return Ok(None);
        }
        desc.patch(12, ids.len());
        map.patch(8, (map.0.len() - 12) / 8);
        Ok(Some(Self {
            descriptions: Cow::Owned(desc.0),
            runs: Cow::Owned(map.0),
        }))
    }
}
