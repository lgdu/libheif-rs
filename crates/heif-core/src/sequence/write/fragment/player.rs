// SPDX-License-Identifier: LGPL-3.0-or-later
//! Opt-in compatibility with players that shift signed trun offsets.
//! Walk the already validated index once. There is no second sample array.
use super::super::{SequenceEdit, SequenceEditList};
use super::{
    Boxes, Error, Header, Headers, Result, SequenceMovie, SequenceSamples, SequenceTrack, Writer,
    headers,
};
use crate::sequence::edits;

#[derive(Clone, Copy, Default)]
pub(super) struct Timing {
    unsigned: bool,
    pub(super) shift: u32,
    origin: i64,
}

fn offset(h: &Header) -> i64 {
    match h.composition {
        None => 0,
        Some((0, n)) => i64::from(n),
        Some((_, n)) => i64::from(n as i32),
    }
}

impl Timing {
    pub(super) fn plan(t: &SequenceTrack<'_>, samples: &SequenceSamples<'_>) -> Result<Self> {
        if !matches!(&t.handler, b"vide" | b"pict" | b"auxv") {
            return Ok(Self::default());
        }
        // Monotone table and fragment iterators have no composition fields.
        let Some(index) = samples.indexed() else {
            return Ok(Self::default());
        };
        let (mut lo, mut hi, mut origin) = (0, 0, i64::MAX);
        let mut unsigned = false;
        let mut input = headers(t)?;
        for s in index {
            let h = input.next().ok_or(Error::Missing("fragment header"))?;
            if let Some((1, v)) = h.composition {
                if v as i32 == i32::MIN {
                    return Err(Error::Unsupported("unsigned non-output marker"));
                }
                unsigned = true;
            }
            let delta = offset(&h);
            lo = lo.min(delta);
            hi = hi.max(delta);
            origin = origin.min(
                i64::try_from(s.dts)
                    .map_err(|_| Error::Limit)?
                    .checked_add(delta)
                    .ok_or(Error::Limit)?,
            );
        }
        if input.next().is_some() {
            return Err(Error::Invalid("fragment header count"));
        }
        if hi - lo > i64::from(u32::MAX) {
            return Err(Error::Limit);
        }
        Ok(Self {
            unsigned,
            shift: (-lo) as u32,
            origin,
        })
    }

    pub(super) fn apply(self, input: Headers<'_>) -> Headers<'_> {
        if !self.unsigned {
            return input;
        }
        // The preflight above also bounded unchanged v0 runs and runs
        // without an offset. A previously implicit zero needs the shift too.
        let iter: Box<dyn Iterator<Item = Header> + '_> = Box::new(input.map(move |mut h| {
            if self.shift != 0 || h.composition.is_some() {
                h.composition = Some((0, (offset(&h) + i64::from(self.shift)) as u32));
            }
            h
        }));
        iter.peekable()
    }

    pub(super) fn edits(
        self,
        w: &mut Writer,
        movie: &SequenceMovie<'_>,
        index: usize,
        data: Option<&[u8]>,
    ) -> Result<()> {
        let t = &movie.tracks()[index];
        let origin = self
            .origin
            .checked_add(i64::from(self.shift))
            .and_then(|n| u64::try_from(n).ok())
            .ok_or(Error::Limit)?;
        if let Some(edts) = data {
            for b in Boxes::new(edts) {
                if !matches!(&b?.kind, b"elst" | b"free") {
                    return Err(Error::Unsupported("fragment edit extension"));
                }
            }
            let (mut list, _, repeat, open) =
                edits::read_list(edts, self.origin, t, t.open_edit.then_some(movie.timescale))?;
            if open {
                list.last_mut()
                    .ok_or(Error::Invalid("edit count"))?
                    .duration = 0;
            }
            SequenceEditList::write_entries(w, &list, origin, repeat != 0)
        } else {
            // Without an edit the original presentation starts at the
            // earliest composition time. Don't silently stretch the track.
            let length = t.track_duration;
            if length == 0
                || length == u64::MAX
                || (u128::from(t.duration) * u128::from(movie.timescale))
                    .abs_diff(u128::from(length) * u128::from(t.timescale))
                    >= u128::from(t.timescale)
            {
                return Err(Error::Invalid("track duration"));
            }
            let edit = SequenceEdit {
                duration: length,
                media_time: Some(0),
                rate: 65536,
            };
            SequenceEditList::write_entries(w, &[edit], origin, false)
        }
    }
}
