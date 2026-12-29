// SPDX-License-Identifier: LGPL-3.0-or-later
//! Bounded presentation windows for the pull decoder. The native bridge
//! cannot hide decoder output and retains its stricter one-to-one contract.
use crate::plan::LIMITS;
use heif_core::{HeicTrack, ItemError};
use std::ops::Range;

#[derive(Debug, PartialEq)]
pub(crate) struct Window {
    pub pass: u32,
    pub input: Range<usize>,
    pub display: Range<usize>,
}

/// Include pre-roll and later reference pictures for each selected edit.
/// Start at the decoder configuration boundary, which the caller checks
/// for an actual IRAP. Never trust an arbitrary sample's stss flag. A
/// reverse edit replays a bounded prefix per frame instead of caching a GOP.
pub(crate) fn windows(
    track: &HeicTrack<'_>,
    max_passes: u32,
    mut max_frames: usize,
) -> Result<Vec<Window>, ItemError> {
    if !(1..=LIMITS.max_sequence_frames).contains(&max_passes) {
        return Err(ItemError::Limit);
    }
    let mut result = Vec::new();
    let mut remaining = LIMITS.max_sequence_frames as usize;
    for pass in 0..max_passes {
        if track.pass_duration(pass.into()) == 0 {
            break;
        }
        let count = track.pass_frame_count(pass.into());
        max_frames = max_frames.checked_sub(count).ok_or(ItemError::Limit)?;
        append_pass(track, pass, count, &mut remaining, &mut result)?;
    }
    Ok(result)
}

fn append_pass(
    track: &HeicTrack<'_>,
    pass: u32,
    count: usize,
    remaining: &mut usize,
    result: &mut Vec<Window>,
) -> Result<(), ItemError> {
    let bad = ItemError::Invalid("HEVC edit range");
    let mut first = 0;
    while first < count {
        let frame = track.pass_frame_timing(pass.into(), first).ok_or(bad)?;
        let range = track.description_range(frame.sample_index).ok_or(bad)?;
        let input = range.start..range.end.min(frame.sample_end);
        if !input.contains(&frame.sample_index) {
            return Err(bad);
        }
        *remaining = remaining.checked_sub(input.len()).ok_or(ItemError::Limit)?;
        let mut next = first + 1;
        if !track.frame_is_reverse(first) {
            while next < count && !track.frame_ends_edit(next - 1) {
                let i = track
                    .pass_frame_timing(pass.into(), next)
                    .ok_or(bad)?
                    .sample_index;
                if !input.contains(&i) {
                    break;
                }
                next += 1;
            }
        }
        result.try_reserve(1).map_err(|_| ItemError::Limit)?;
        result.push(Window {
            pass,
            input,
            display: first..next,
        });
        first = next;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use heif_core::{
        Nclx, PrimaryItem, SequenceConfig, SequenceEdit, SequenceEditList, SequencePlays,
        SequenceWriter, SingleImage,
    };

    #[test]
    fn held_reverse_and_clipped_b_frames_include_dependencies() {
        let color = Nclx {
            primaries: 1,
            transfer: 13,
            matrix: 6,
            full_range: true,
        };
        let idr = [0, 0, 0, 3, 38, 1, 128];
        let p = [0, 0, 0, 3, 2, 1, 128];
        let image = SingleImage::Heic {
            config: [
                1, 1, 0x60, 0, 0, 0, 0x90, 0, 0, 0, 0, 0, 120, 240, 0, 252, 253, 248, 248, 0, 0,
                15, 3,
            ],
            parameters: [&[64, 1, 128], &[66, 1, 128], &[68, 1, 128]],
            nals: &[&idr[4..]],
            padded_size: (48, 36),
        }
        .mux(48, 36)
        .unwrap();
        let cfg = PrimaryItem::parse(&image).unwrap().hevc_config.unwrap();
        let mut writer =
            SequenceWriter::new(48, 36, 1000, SequencePlays::Finite(1), color).unwrap();
        writer.push_sample_at(&idr, 20, true, 0).unwrap();
        writer.push_sample_at(&p, 20, false, 2).unwrap();
        writer.push_sample_at(&p, 20, false, 1).unwrap();
        let edits = [
            SequenceEdit {
                duration: 5,
                media_time: None,
                rate: 65536,
            },
            SequenceEdit {
                duration: 10,
                media_time: Some(20),
                rate: 65536,
            },
            SequenceEdit {
                duration: 5,
                media_time: Some(0),
                rate: 0,
            },
            SequenceEdit::reverse(40, 60, 65536).unwrap(),
        ];
        writer.set_edits(SequenceEditList::new(1000, &edits, None).unwrap());
        let data = writer.finish(SequenceConfig::Heic(cfg), None).unwrap();
        let track = HeicTrack::parse(&data).unwrap();
        assert_eq!(
            windows(&track, 3, 4).unwrap(),
            [
                Window {
                    pass: 0,
                    input: 0..3,
                    display: 0..1
                },
                Window {
                    pass: 0,
                    input: 0..1,
                    display: 1..2
                },
                Window {
                    pass: 0,
                    input: 0..3,
                    display: 2..3
                },
                Window {
                    pass: 0,
                    input: 0..3,
                    display: 3..4
                }
            ]
        );
    }
}
