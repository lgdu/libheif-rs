// SPDX-License-Identifier: LGPL-3.0-or-later
//! Find common visual restart points without rounding media times to movie ticks.
use super::{Error, MAX_FRAGMENTS, Result, SequenceMovie, SequenceSamples, SequenceTrack};
use crate::sequence::{
    SequenceSample, VisualEntry, descriptions, export::PlayerEntry, table_required,
};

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

// One ordering flag per indexed sample. Simple tracks only
// replay their table cursor. Hidden samples cannot serve as entry points.
fn visit(
    t: &SequenceTrack<'_>,
    samples: &SequenceSamples<'_>,
    mut accept: impl FnMut(u64),
) -> Result<()> {
    let entries =
        descriptions::<VisualEntry<'_>>(table_required(t.table, b"stsd")?, t.width, t.height)?;
    let mut leading = Vec::new();
    let input: Box<dyn Iterator<Item = SequenceSample<'_>> + '_> =
        if let Some(index) = samples.indexed() {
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
            Box::new(index.iter().copied())
        } else {
            Box::new(samples.replay().ok_or(Error::Missing("sample cursor"))?)
        };
    let mut dependencies = super::dependencies(t, samples.len())?
        .iter()
        .copied()
        .peekable();
    let mut input = input.peekable();
    let mut previous = 0;
    let mut display_end = 0;
    while let Some(sample) = input.next() {
        // Exclude both future pictures needing the previous fragment and
        // earlier pictures still waiting in the decoder's reorder queue.
        let ordered =
            !leading.pop().unwrap_or(false) && sample.duration != 0 && sample.pts >= display_end;
        display_end = display_end.max(sample.pts + u64::from(sample.duration));
        let entry = &entries[sample.description_index as usize - 1].entry;
        // sdtp: depends_on=1 contradicts random access. is_leading=1
        // or 3 on this or the next picture rules out a clean cut.
        let dep = dependencies.next().unwrap_or(0);
        let independent = dep & 0x50 == 0 && dependencies.peek().is_none_or(|d| d & 0x40 == 0);
        if ordered && independent && sample.is_sync && restart(entry, sample, input.peek())? {
            accept(sample.dts);
        } else if sample.description_index != previous {
            return Err(Error::Unsupported("dependent visual fragment start"));
        }
        previous = sample.description_index;
    }
    Ok(())
}

fn restart(
    entry: &VisualEntry<'_>,
    sample: SequenceSample<'_>,
    next: Option<&SequenceSample<'_>>,
) -> Result<bool> {
    let packet = sample.bytes;
    match entry {
        // A tile continuation or show_existing_frame is never a restart,
        // even if the writer marked every sample as sync.
        VisualEntry::Av1(e) => Ok(e.restart(packet)),
        VisualEntry::Hevc(e) => {
            if !matches!(e.picture_nal_type(packet)?, 19 | 20) {
                return Ok(false);
            }
            // Do not trust a missing or flattened ctts to exclude leading
            // RADL/RASL pictures. CRA/BLA are conservatively skipped too.
            if let Some(s) = next.filter(|s| s.description_index == sample.description_index) {
                if matches!(e.picture_nal_type(s.bytes)?, 6..=9) {
                    return Ok(false);
                }
            }
            Ok(true)
        }
        VisualEntry::Avc(e) => e.is_idr(packet),
        VisualEntry::Vvc(e) => e.is_idr(packet),
        VisualEntry::Jpeg(_) | VisualEntry::Jpeg2000(_) | VisualEntry::Uncompressed(_) => Ok(true),
    }
}
