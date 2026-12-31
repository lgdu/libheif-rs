// SPDX-License-Identifier: LGPL-3.0-or-later
use super::{Result, submit_sample};
use heif_core::HeicTrack;

/// A sync flag alone is insufficient. Validate the entire access unit
/// before choosing it as a restart. The decoder validates the actual output.
pub(crate) fn can_start(track: &HeicTrack<'_>, index: usize) -> Result<bool> {
    let sample = track
        .packet_data(index)
        .map_err(super::DecodeError::Container)?;
    let mut valid = false;
    submit_sample(
        &sample,
        track.sample_entry(index).unwrap().nal_length_size,
        false,
        |nal| {
            match nal[0] >> 1 {
                16..=21 => valid = true, // BLA, IDR or CRA
                1 if track.independent_group_start(index) => {
                    // Non-IRAP TRAIL_R is used for some HEIF burst anchors.
                    // Accept only a single base-layer I slice and a complete
                    // refs map that excludes dependencies on previous groups.
                    valid = track
                        .sample_entry(index)
                        .unwrap()
                        .is_intra_anchor(nal)
                        .map_err(super::header_error)?;
                }
                _ => {}
            }
            Ok(())
        },
    )?;
    Ok(valid)
}
