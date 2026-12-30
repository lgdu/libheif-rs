// SPDX-License-Identifier: LGPL-3.0-or-later
//! Find common visual restart points without rounding media times to movie ticks.
use super::{Error, MAX_FRAGMENTS, Result, SequenceMovie, SequenceSamples, SequenceTrack};
use crate::sequence::{SequenceSample, VisualEntry, descriptions, export::PlayerEntry};

pub(super) struct Plan {
    pub timescale: u32,
    pub cuts: Vec<u64>,
}

// A track with hidden pictures may have a decode clock longer than mdhd.
fn decode_end(track: &SequenceTrack<'_>, samples: &SequenceSamples<'_>) -> u64 {
    samples
        .indexed()
        .and_then(|a| a.last())
        .map_or(track.duration, |s| s.dts + u64::from(s.decode_duration))
}

pub(super) fn plan(
    movie: &SequenceMovie<'_>,
    samples: &[SequenceSamples<'_>],
    duration: u64,
    joint: bool,
) -> Result<Plan> {
    let visual = movie
        .tracks()
        .iter()
        .zip(samples)
        .filter(|(t, _)| matches!(&t.handler, b"vide" | b"pict" | b"auxv"));
    // Cut on the longest track's clock. A shorter visual track ceases to
    // constrain the intersection after its last packet.
    let (primary, input) = visual
        .clone()
        .max_by(|(a, x), (b, y)| {
            (u128::from(decode_end(a, x)) * u128::from(b.timescale))
                .cmp(&(u128::from(decode_end(b, y)) * u128::from(a.timescale)))
        })
        .ok_or(Error::Missing("visual fragment track"))?;
    let timescale = primary.timescale;
    let mut cuts = Vec::new();
    cuts.try_reserve_exact(input.len())
        .map_err(|_| Error::Limit)?;
    visit(primary, input, |dts| {
        if dts != 0 {
            cuts.push(dts);
        }
    })?;
    for (t, samples) in visual.filter(|(t, _)| t.id != primary.id) {
        // Compact the sorted list in place. Do not clone sample indices,
        // and validate all description switches even after the last cut.
        let (mut src, mut dst) = (0, 0);
        let scaled = |dts: u64| u128::from(dts) * u128::from(t.timescale);
        visit(t, samples, |dts| {
            let time = u128::from(dts) * u128::from(timescale);
            while src < cuts.len() && scaled(cuts[src]) < time {
                src += 1;
            }
            if src < cuts.len() && scaled(cuts[src]) == time {
                cuts[dst] = cuts[src];
                src += 1;
                dst += 1;
            }
        })?;
        let end = u128::from(decode_end(t, samples)) * u128::from(timescale);
        while src < cuts.len() && scaled(cuts[src]) < end {
            src += 1;
        }
        let keep = dst + cuts.len() - src;
        cuts.copy_within(src.., dst);
        cuts.truncate(keep);
    }

    if joint {
        for (t, samples) in movie
            .tracks()
            .iter()
            .zip(samples)
            .filter(|(t, _)| &t.handler == b"soun")
        {
            let entries = movie.audio_descriptions(t.id)?;
            let groups = t.recovery(samples.len())?;
            let input: Box<dyn Iterator<Item = SequenceSample<'_>> + '_> =
                if let Some(index) = samples.indexed() {
                    Box::new(index.iter().copied())
                } else {
                    Box::new(samples.replay().ok_or(Error::Missing("audio cursor"))?)
                };
            let mut audio = input.zip(super::headers(t)?).enumerate().peekable();
            let scaled = |n: u64| u128::from(n) * u128::from(timescale);
            cuts.retain(|&cut| {
                let time = u128::from(cut) * u128::from(t.timescale);
                while audio.peek().is_some_and(|(_, (s, _))| scaled(s.dts) < time) {
                    audio.next();
                }
                let Some(&(i, (s, ref h))) = audio.peek() else {
                    return time >= scaled(t.duration);
                };
                if scaled(s.dts) != time || !s.is_sync || h.flags.unwrap_or(0) & 0x0500_0000 != 0 {
                    return false;
                }
                let kind = entries[s.description_index as usize - 1].kind;
                let mut safe = matches!(&kind, b"sowt" | b"twos");
                for (_, distances) in &groups {
                    match distances[i] {
                        Some(0) => safe = true,
                        Some(_) => return false,
                        None => (),
                    }
                }
                safe
            });
        }
    }

    // Measure from the previous actual cut, not a nominal window start.
    let target = u128::from(duration) * u128::from(timescale);
    let mut last = 0;
    cuts.retain(|&dts| {
        let take = u128::from(dts - last) * u128::from(movie.timescale) >= target;
        if take {
            last = dts;
        }
        take
    });
    if cuts.len() >= MAX_FRAGMENTS {
        return Err(Error::Limit);
    }
    Ok(Plan { timescale, cuts })
}

fn visit(
    t: &SequenceTrack<'_>,
    samples: &SequenceSamples<'_>,
    accept: impl FnMut(u64),
) -> Result<()> {
    let dependencies = super::headers(t)?.map(|h| (h.flags.unwrap_or(0) >> 20) as u8);
    if let Some(index) = samples.indexed() {
        visit_samples(t, index.iter().copied(), index, dependencies, accept)
    } else {
        let input = samples.replay().ok_or(Error::Missing("sample cursor"))?;
        visit_samples(t, input, &[], dependencies, accept)
    }
}

impl SequenceTrack<'_> {
    // The window only retains live truns. Never use the initialization
    // segment's optional flat prefix as the source of their flags.
    pub(in crate::sequence) fn check_fragment_starts(
        &self,
        samples: &[SequenceSample<'_>],
    ) -> Result<()> {
        let dependencies = self
            .fragment_headers()
            .map(|(flags, _)| (flags >> 20) as u8);
        visit_samples(self, samples.iter().copied(), samples, dependencies, |_| {})
    }
}

// One ordering flag per indexed sample. Simple tracks only
// replay their table cursor. Hidden samples cannot serve as entry points.
fn visit_samples<'a>(
    t: &SequenceTrack<'_>,
    input: impl Iterator<Item = SequenceSample<'a>>,
    index: &[SequenceSample<'_>],
    dependencies: impl Iterator<Item = u8>,
    mut accept: impl FnMut(u64),
) -> Result<()> {
    let entries = descriptions::<VisualEntry<'_>>(t, false)?;
    let mut leading = Vec::new();
    leading
        .try_reserve_exact(index.len())
        .map_err(|_| Error::Limit)?;
    let mut earliest = u64::MAX;
    for s in index.iter().rev() {
        leading.push(s.pts >= earliest);
        if s.duration != 0 {
            earliest = earliest.min(s.pts);
        }
    }
    let mut dependencies = dependencies.peekable();
    // Delay HEVC cut decisions until we have checked the whole IRAP
    // group. Even an input with flattened composition offsets can carry
    // RADL/RASL access units after its nominal random-access picture.
    let mut pending = None;
    let mut previous = 0;
    let mut changed = false;
    let mut display_end = 0;
    let mut visible_ticks = 0;
    for sample in input {
        // Exclude both future pictures needing the previous fragment and
        // earlier pictures still waiting in the decoder's reorder queue.
        let ordered =
            !leading.pop().unwrap_or(false) && sample.duration != 0 && sample.pts >= display_end;
        display_end = display_end.max(sample.pts + u64::from(sample.duration));
        let entry = &entries
            .get(sample.description_index.wrapping_sub(1) as usize)
            .ok_or(Error::Missing("sample description"))?
            .entry;
        // sdtp: depends_on=1 contradicts random access. is_leading=1
        // or 3 on this or the next picture rules out a clean cut.
        let dep = dependencies
            .next()
            .ok_or(Error::Missing("sample dependency"))?;
        let independent = dep & 0x50 == 0 && dependencies.peek().is_none_or(|d| d & 0x40 == 0);
        let required = sample.description_index != previous;
        let mut candidate = ordered && independent && sample.is_sync;
        if required {
            changed = false;
        }
        // A detached group derives its last display duration from the
        // sum of visible decode deltas. At a VFR clock mismatch retain
        // the next picture in this group, including a legal description
        // switch. Decode-only HEVC samples never extend this clock.
        let boundary = sample.pts == visible_ticks;
        if sample.duration != 0 {
            visible_ticks += u64::from(sample.decode_duration);
        }
        let kind = if let VisualEntry::Hevc(e) = entry {
            let (nal, update) = e.change(sample.bytes)?;
            if let Some(replacement) = update {
                if !sample.is_sync {
                    return Err(Error::Invalid("non-sync hev1 parameters"));
                }
                changed = replacement;
            } else if changed {
                // Splitting here would restart from the obsolete stsd SPS.
                candidate = false;
            }
            Some(nal)
        } else {
            None
        };
        if required || matches!(kind, Some(16..=21)) {
            if let Some((dts, _, true)) = pending.take() {
                accept(dts);
            }
        } else if (matches!(kind, Some(6..=9)) || dep & 0x40 != 0)
            && matches!(pending.take(), Some((_, true, _)))
        {
            return Err(Error::Unsupported(
                "leading pictures at visual fragment start",
            ));
        }
        if candidate && matches!(kind, Some(19..=21)) {
            pending = Some((sample.dts, required, boundary));
        } else if candidate && restart(entry, sample)? {
            if boundary {
                accept(sample.dts);
            }
        } else if required {
            return Err(Error::Unsupported("dependent visual fragment start"));
        }
        previous = sample.description_index;
    }
    if let Some((dts, _, true)) = pending {
        accept(dts);
    }
    Ok(())
}

fn restart(entry: &VisualEntry<'_>, sample: SequenceSample<'_>) -> Result<bool> {
    let packet = sample.bytes;
    match entry {
        // A tile continuation or show_existing_frame is never a restart,
        // even if the writer marked every sample as sync.
        VisualEntry::Av1(e) => Ok(e.restart(packet)),
        VisualEntry::Hevc(_) => Ok(false), // checked across samples above
        VisualEntry::Avc(e) => Ok(e.picture(packet)?.can_restart(sample.dts == 0)),
        VisualEntry::Vvc(e) => e.is_idr(packet),
        VisualEntry::Jpeg(_) | VisualEntry::Jpeg2000(_) | VisualEntry::Uncompressed(_) => Ok(true),
    }
}
