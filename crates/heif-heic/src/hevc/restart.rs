// SPDX-License-Identifier: LGPL-3.0-or-later
use super::{Bits, Invalid, Result, submit_sample};
use heif_core::HeicTrack;

/// A sync flag alone is insufficient. Validate the entire access unit
/// before choosing it as a restart. The decoder validates the actual output.
pub(crate) fn can_start(track: &HeicTrack<'_>, index: usize) -> Result<bool> {
    let sample = &track.samples()[index];
    let mut valid = false;
    submit_sample(
        sample.bytes,
        track.sample_entry(index).unwrap().nal_length_size,
        false,
        |nal| {
            match nal[0] >> 1 {
                16..=21 => valid = true, // BLA, IDR or CRA
                1 if track.independent_group_start(index) => {
                    // Non-IRAP TRAIL_R is used for some HEIF burst anchors.
                    // Accept only a single base-layer I slice and a complete
                    // refs map that excludes dependencies on previous groups.
                    valid = nal[1] == 1 && nal[2] & 0x80 != 0 && intra_slice(track, index, nal)?;
                }
                _ => {}
            }
            Ok(())
        },
    )?;
    Ok(valid)
}

fn intra_slice(track: &HeicTrack<'_>, index: usize, nal: &[u8]) -> Result<bool> {
    let mut slice = Bits {
        src: &nal[2..],
        ..Bits::default()
    };
    slice.read(1)?; // first_slice_segment_in_pic_flag, no IRAP-only flag
    let id = slice.ue()?;
    if id > 63 {
        return Err(Invalid("slice PPS id"));
    }
    let mut flags = None;
    for pps in track
        .sample_entry(index)
        .unwrap()
        .config_nals()
        .iter()
        .filter(|p| p[0] >> 1 == 34)
    {
        let mut bits = Bits {
            src: &pps[2..],
            ..Bits::default()
        };
        if bits.ue()? != id {
            continue;
        }
        if flags.is_some() || bits.ue()? > 15 {
            return Err(Invalid("ambiguous restart PPS"));
        }
        bits.read(1)?; // dependent_slice_segments_enabled_flag
        let output = bits.read(1)? != 0;
        flags = Some((output, bits.read(3)?));
    }
    let (output, extra) = flags.ok_or(Invalid("missing restart PPS"))?;
    slice.read(extra)?;
    Ok(slice.ue()? == 2 && (!output || slice.read(1)? == 1))
}
