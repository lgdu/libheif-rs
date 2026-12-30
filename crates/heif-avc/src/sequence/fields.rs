// SPDX-License-Identifier: LGPL-3.0-or-later
use super::*;

#[derive(Debug, Clone, Copy)]
pub(super) enum Slot {
    Frame,
    First(Field),
    Second(Field),
}
impl Slot {
    pub(super) fn field(self) -> Option<Field> {
        match self {
            Slot::Frame => None,
            Slot::First(f) | Slot::Second(f) => Some(f),
        }
    }
}

/// One byte per physical sample only on tracks with split fields. Complete
/// frames, including MBAFF and pairs in one packet, need no extra storage.
pub(super) struct Fields {
    slots: Vec<Slot>,
    delay: Vec<(usize, u8)>,
}
impl Fields {
    pub(super) fn inspect(t: &AvcTrack<'_>) -> Result<Self> {
        let samples = t.samples();
        let mut slots = Vec::new();
        let mut delay = Vec::new();
        let mut i = 0;
        while i < samples.len() {
            let entry = t.sample_entry(i).ok_or(Error::Invalid("field entry"))?;
            let end = t
                .description_range(i)
                .ok_or(Error::Invalid("field description"))?
                .end;
            if !entry.interlaced() {
                i = end;
                continue;
            }
            let start = i;
            while i < end {
                let picture = entry.picture(samples[i].bytes)?;
                let Some(first) = picture.field() else {
                    i += 1;
                    continue;
                };
                if i + 1 >= end {
                    return Err(Error::Invalid("missing AVC field"));
                }
                let second = entry.picture(samples[i + 1].bytes)?;
                let a = t.output_index(i).unwrap();
                let b = t.output_index(i + 1).unwrap();
                if !picture.complementary(second)
                    || a.abs_diff(b) != 1
                    || (picture.is_idr() && b < a)
                {
                    return Err(Error::Invalid("AVC complementary field pair"));
                }
                if slots.is_empty() {
                    slots
                        .try_reserve_exact(samples.len())
                        .map_err(|_| ItemError::Limit)?;
                    slots.resize(samples.len(), Slot::Frame);
                }
                slots[i] = Slot::First(first);
                slots[i + 1] = Slot::Second(second.field().unwrap());
                i += 2;
            }
            if t.has_composition_offsets() {
                let mut submitted = start;
                let mut pending = 0usize;
                let mut maximum = 0;
                // Count decoded surfaces needed before each output. A field
                // pair only counts once, even at a PAFF mode transition.
                for rank in start..end {
                    let index = t
                        .physical_index(rank)
                        .ok_or(Error::Invalid("AVC presentation rank"))?;
                    if !(start..end).contains(&index) {
                        return Err(Error::Invalid("AVC reordering across descriptions"));
                    }
                    if matches!(slots.get(index), Some(Slot::Second(_))) {
                        continue;
                    }
                    while submitted <= index {
                        if !matches!(slots.get(submitted), Some(Slot::Second(_))) {
                            pending += 1;
                        }
                        submitted += 1;
                    }
                    pending = pending
                        .checked_sub(1)
                        .ok_or(Error::Invalid("AVC reorder depth"))?;
                    maximum = maximum.max(pending);
                }
                if maximum > 0 {
                    delay.try_reserve(1).map_err(|_| ItemError::Limit)?;
                    delay.push((start, maximum.min(16) as u8));
                }
            }
        }
        Ok(Self { slots, delay })
    }
    pub(super) fn at(&self, index: usize) -> Slot {
        self.slots.get(index).copied().unwrap_or(Slot::Frame)
    }
    pub(super) fn delay(&self, start: usize) -> u8 {
        self.delay
            .binary_search_by_key(&start, |v| v.0)
            .map_or(0, |i| self.delay[i].1)
    }
    /// Extend pre-roll through the partner even if an edit hides it.
    pub(super) fn end(&self, end: usize) -> usize {
        end + usize::from(matches!(self.at(end), Slot::Second(_)))
    }
}
