// SPDX-License-Identifier: LGPL-3.0-or-later
use crate::{
    DecodeError, EncodeError, EncodeMode, SequenceDecoder, SequenceEncoder, SequenceEncodingOptions,
};
use heif_core::{SequenceMuxer, SequencePlays, SequenceTrackKind, VisualHandler};
use std::fmt;

/// An error while materializing a player cut as independent native pictures.
#[derive(Debug)]
pub enum PlayerTranscodeError {
    Container(heif_core::ItemError),
    Decode(DecodeError),
    Encode(EncodeError),
}

impl fmt::Display for PlayerTranscodeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Container(e) => write!(f, "player container: {e}"),
            Self::Decode(e) => write!(f, "player input: {e}"),
            Self::Encode(e) => write!(f, "player output: {e}"),
        }
    }
}

impl std::error::Error for PlayerTranscodeError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(match self {
            Self::Container(e) => e,
            Self::Decode(e) => e,
            Self::Encode(e) => e,
        })
    }
}

impl SequenceEncoder {
    /// Decode a selected animation and losslessly encode just its displayed
    /// frames, including native Alpha and the original premultiplication flag.
    /// Each output frame is independent. Use when players display hidden
    /// preroll. This can be much larger than remuxing compressed packets.
    ///
    /// Track ID 0 selects the first main track. The positive playback cap
    /// includes the first pass. Requires contiguous presentation and a fixed
    /// encodable layout. Empty time is never replaced by a still. No cover,
    /// metadata or other visual groups are copied. Audio and depth are rejected.
    pub fn export_lossless_for_player(
        file: &[u8],
        track_id: u32,
        handler: VisualHandler,
        threads: u32,
        max_plays: u32,
    ) -> Result<Vec<u8>, PlayerTranscodeError> {
        use PlayerTranscodeError::{Container, Decode, Encode};
        let decoder =
            SequenceDecoder::with_track(file, track_id, threads, max_plays).map_err(Decode)?;
        let t = decoder.track();
        if t.kind != SequenceTrackKind::Picture
            || t.depth_track().is_some()
            || !t.audio_track_ids().is_empty()
        {
            return Err(Encode(EncodeError::Invalid(
                "player export requires picture and optional Alpha",
            )));
        }
        let passes = match t.plays {
            SequencePlays::Finite(n) => n.min(u64::from(max_plays)),
            SequencePlays::Infinite => u64::from(max_plays),
        };
        let last = passes - 1;
        let frames = last * t.frame_count() as u64 + t.pass_frame_count(last) as u64;
        if frames > 1_000_000 {
            return Err(Encode(EncodeError::Limit));
        }
        // Only the last pass can be shorter. Check both shapes before
        // initializing an encoder, including leading and trailing gaps.
        for pass in [0, last] {
            let mut end = 0;
            for i in 0..t.pass_frame_count(pass) {
                let frame = t
                    .pass_frame_timing(pass, i)
                    .ok_or(Encode(EncodeError::Invalid("player frame")))?;
                if frame.pts != end {
                    return Err(Encode(EncodeError::Invalid("player export contains a gap")));
                }
                end += u64::from(frame.duration);
            }
            if end != t.pass_duration(pass) {
                return Err(Encode(EncodeError::Invalid("player export contains a gap")));
            }
        }
        let timescale = decoder.timescale();
        let mut encoder = Self::new(SequenceEncodingOptions {
            timescale,
            threads,
            color: EncodeMode::Lossless,
            alpha: EncodeMode::Lossless,
            keyframe_interval: 1,
            plays: SequencePlays::Finite(1),
        })
        .map_err(Encode)?;
        encoder
            .set_premultiplied(t.is_premultiplied())
            .map_err(Encode)?;
        let mut count = 0;
        for frame in decoder {
            let f = frame.map_err(Decode)?;
            encoder
                .push_frame(&f.image, f.alpha.as_ref(), f.duration)
                .map_err(Encode)?;
            count += 1;
        }
        if count != frames {
            return Err(Encode(EncodeError::Invalid("incomplete player cut")));
        }
        let mut movie = SequenceMuxer::new(timescale).map_err(Container)?;
        encoder.finish_into(&mut movie, handler).map_err(Encode)?;
        movie.finish().map_err(Container)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Format, PlanarImage};
    use heif_core::{SequenceEdit, SequenceEditList};

    fn source(gap: bool) -> Vec<u8> {
        let mut enc = SequenceEncoder::new(SequenceEncodingOptions {
            color: EncodeMode::Lossless,
            plays: SequencePlays::Finite(2),
            ..Default::default()
        })
        .unwrap();
        let mut cuts = vec![SequenceEdit {
            duration: 12,
            media_time: Some(5),
            rate: 65536,
        }];
        if gap {
            cuts.push(SequenceEdit {
                duration: 7,
                media_time: None,
                rate: 65536,
            });
        }
        enc.set_edits(SequenceEditList::new(1000, &cuts, None).unwrap())
            .unwrap();
        enc.set_premultiplied(true).unwrap();
        for (i, dt) in [5, 9, 10].into_iter().enumerate() {
            let plane = |format, bytes| PlanarImage {
                format,
                bytes,
                width: 64,
                height: 64,
                source_color: heif_pixels::ENCODE_COLOR,
            };
            let picture = plane(Format::I420, vec![64 + i as u8; 6144]);
            let alpha = plane(Format::I400, vec![128 + i as u8; 4096]);
            enc.push_frame(&picture, Some(&alpha), dt).unwrap();
        }
        enc.finish().unwrap()
    }

    #[test]
    fn lossless_cut_removes_hidden_input_and_retains_native_alpha() {
        let bytes = source(false);
        let target =
            SequenceEncoder::export_lossless_for_player(&bytes, 1, VisualHandler::Picture, 1, 2)
                .unwrap();
        let reader = SequenceDecoder::new(&target).unwrap();
        let track = reader.track();
        assert_eq!(track.samples().len(), 4);
        assert!(track.samples().iter().all(|s| s.is_sync));
        assert!(
            track
                .alpha_track()
                .unwrap()
                .samples()
                .iter()
                .all(|s| s.is_sync)
        );
        assert!(track.is_premultiplied());
        assert_eq!(track.plays, SequencePlays::Finite(1));
        let frames = reader.collect::<Result<Vec<_>, _>>().unwrap();
        assert_eq!(frames.len(), 4);
        for (i, f) in frames.iter().enumerate() {
            assert_eq!((f.pts, f.duration), [(0, 9), (9, 3), (12, 9), (21, 3)][i]);
            assert!(f.image.bytes.iter().all(|&x| x == 65 + (i % 2) as u8));
            assert!(
                f.alpha
                    .as_ref()
                    .unwrap()
                    .bytes
                    .iter()
                    .all(|&x| x == 129 + (i % 2) as u8)
            );
        }
    }

    #[test]
    fn lossless_cut_rejects_even_trailing_empty_time() {
        assert!(matches!(
            SequenceEncoder::export_lossless_for_player(
                &source(true),
                1,
                VisualHandler::Video,
                1,
                2
            ),
            Err(PlayerTranscodeError::Encode(EncodeError::Invalid(
                "player export contains a gap"
            )))
        ));
    }
}
