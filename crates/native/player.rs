// SPDX-License-Identifier: LGPL-3.0-or-later
use crate::{
    DecodeError, EncodeError, EncodeMode, SequenceDecoder, SequenceEncoder, SequenceEncodingOptions,
};
use heif_core::{
    MixedTrack, SequenceConfig, SequenceDescriptions, SequenceMuxer, SequencePlays,
    SequenceTrackKind, SequenceWriter, VisualEntry, VisualHandler,
};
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
    /// includes the first pass. Requires a contiguous presentation. Size
    /// changes start independent encoders and sample descriptions, retaining
    /// the native pixel dimensions and a common color declaration.
    /// Empty time is never replaced by a still. No cover,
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
        let options = SequenceEncodingOptions {
            timescale,
            threads,
            color: EncodeMode::Lossless,
            alpha: EncodeMode::Lossless,
            keyframe_interval: 1,
            plays: SequencePlays::Finite(1),
        };
        let premultiplied = t.is_premultiplied();
        let canvas = (t.width, t.height);
        let open = || {
            let mut encoder = Self::new(options).map_err(Encode)?;
            encoder.set_premultiplied(premultiplied).map_err(Encode)?;
            Ok::<_, PlayerTranscodeError>(encoder)
        };
        let mut encoder = open()?;
        let mut count = 0;
        let mut size = None;
        let mut runs = Runs::default();
        for frame in decoder {
            let f = frame.map_err(Decode)?;
            let dimensions = (f.image.width, f.image.height);
            if size
                .replace(dimensions)
                .is_some_and(|old| old != dimensions)
            {
                runs.append(&encoder.finish().map_err(Encode)?, canvas)?;
                encoder = open()?;
            }
            encoder
                .push_frame(&f.image, f.alpha.as_ref(), f.duration)
                .map_err(Encode)?;
            count += 1;
        }
        if count != frames {
            return Err(Encode(EncodeError::Invalid("incomplete player cut")));
        }
        let mut movie = SequenceMuxer::new(timescale).map_err(Container)?;
        if runs.writer.is_none() {
            encoder.finish_into(&mut movie, handler).map_err(Encode)?;
        } else {
            runs.append(&encoder.finish().map_err(Encode)?, canvas)?;
            runs.finish(&mut movie, handler)?;
        }
        movie.finish().map_err(Container)
    }
}

// Complete one resolution at a time. Only the compressed output and
// reusable sample descriptions survive a switch, never decoded frames.
#[derive(Default)]
struct Runs {
    writer: Option<SequenceWriter>,
    color: Option<heif_core::Nclx>,
    configs: Vec<Config>,
    indices: Vec<u32>,
}

#[derive(PartialEq)]
struct Config {
    width: u16,
    height: u16,
    picture: Vec<u8>,
    alpha: Option<Vec<u8>>,
}

impl Runs {
    fn append(&mut self, bytes: &[u8], canvas: (u32, u32)) -> Result<(), PlayerTranscodeError> {
        use PlayerTranscodeError::{Container, Encode};
        let t = MixedTrack::parse(bytes).map_err(Container)?;
        let dim = |v| u16::try_from(v).map_err(|_| Encode(EncodeError::Limit));
        let record = |tr: &MixedTrack<'_>| {
            Ok(match tr.sample_entry(0).unwrap() {
                VisualEntry::Av1(e) => e.av1_config.to_vec(),
                VisualEntry::Hevc(e) => e.hevc_config.to_vec(),
                VisualEntry::Avc(_)
                | VisualEntry::Vvc(_)
                | VisualEntry::Jpeg2000(_)
                | VisualEntry::Jpeg(_)
                | VisualEntry::Uncompressed(_) => {
                    return Err(Encode(EncodeError::Invalid("unexpected transcode output")));
                }
            })
        };
        let config = Config {
            width: dim(t.width)?,
            height: dim(t.height)?,
            picture: record(&t)?,
            alpha: t.alpha_track().map(record).transpose()?,
        };
        let writer = match &mut self.writer {
            Some(w) => {
                if self.color != t.color
                    || self.configs[0].alpha.is_some() != config.alpha.is_some()
                {
                    return Err(Encode(EncodeError::Invalid(
                        "changing player color or Alpha",
                    )));
                }
                w
            }
            None => {
                let mut w = SequenceWriter::with_optional_color(
                    dim(canvas.0)?,
                    dim(canvas.1)?,
                    t.timescale,
                    SequencePlays::Finite(1),
                    t.color,
                )
                .map_err(Container)?;
                w.set_premultiplied(t.is_premultiplied());
                self.color = t.color;
                self.writer.insert(w)
            }
        };
        let index = match self.configs.iter().position(|c| *c == config) {
            Some(i) => i + 1,
            None if self.configs.len() >= 256 => return Err(Encode(EncodeError::Limit)),
            None => {
                self.configs.push(config);
                self.configs.len()
            }
        };
        for (i, s) in t.samples().iter().enumerate() {
            writer
                .push_sample(s.bytes, s.duration, s.is_sync)
                .map_err(Container)?;
            if let Some(alpha) = t.alpha_track() {
                let a = alpha.samples()[i];
                writer.push_alpha(a.bytes, a.is_sync).map_err(Container)?;
            }
            self.indices.push(index as u32);
        }
        Ok(())
    }

    fn finish(
        self,
        movie: &mut SequenceMuxer,
        handler: VisualHandler,
    ) -> Result<(), PlayerTranscodeError> {
        let mut color = Vec::new();
        let mut alpha = Vec::new();
        for c in &self.configs {
            let sized = |data| {
                if cfg!(heif_av1) {
                    SequenceConfig::AvifSized(data, c.width, c.height)
                } else {
                    SequenceConfig::HeicSized(data, c.width, c.height)
                }
            };
            color.push(sized(&c.picture));
            if let Some(a) = &c.alpha {
                alpha.push(sized(a));
            }
        }
        let desc = |configs| SequenceDescriptions {
            configs,
            indices: &self.indices,
        };
        self.writer
            .unwrap()
            .finish_into(
                movie,
                handler,
                desc(&color),
                (!alpha.is_empty()).then(|| desc(&alpha)),
                None,
            )
            .map_err(PlayerTranscodeError::Container)?;
        Ok(())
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
    fn resized_player_output_keeps_native_premultiplied_alpha() {
        let mut input = Runs::default();
        for (i, width) in [64, 96, 64].into_iter().enumerate() {
            let mut encoder = SequenceEncoder::new(SequenceEncodingOptions {
                color: EncodeMode::Lossless,
                alpha: EncodeMode::Lossless,
                timescale: 1000,
                keyframe_interval: 1,
                ..Default::default()
            })
            .unwrap();
            encoder.set_premultiplied(true).unwrap();
            let image = |format, n, value| PlanarImage {
                width,
                height: 64,
                format,
                bytes: vec![value; width as usize * n],
                source_color: heif_pixels::ENCODE_COLOR,
            };
            encoder
                .push_frame(
                    &image(Format::I420, 96, 64 + i as u8),
                    Some(&image(Format::I400, 64, 128 + i as u8)),
                    i as u32 + 10,
                )
                .unwrap();
            input.append(&encoder.finish().unwrap(), (96, 64)).unwrap();
        }
        let mut movie = SequenceMuxer::new(1000).unwrap();
        input.finish(&mut movie, VisualHandler::Picture).unwrap();
        let out = SequenceEncoder::export_lossless_for_player(
            &movie.finish().unwrap(),
            0,
            VisualHandler::Video,
            1,
            1,
        )
        .unwrap();
        let mut decoded = SequenceDecoder::new(&out).unwrap();
        // x265 can signal a different nominal frame rate for 10 and 12
        // ticks. Only byte-identical configurations may share a description.
        let t = decoded.track();
        assert!((2..=3).contains(&t.description_count()));
        assert!(
            t.samples()
                .windows(2)
                .all(|s| s[0].description_index != s[1].description_index)
        );
        assert_eq!(
            t.alpha_track().unwrap().description_count(),
            t.description_count()
        );
        assert!(decoded.track().is_premultiplied());
        for (i, width) in [64, 96, 64].into_iter().enumerate() {
            let f = decoded.next().unwrap().unwrap();
            assert_eq!((f.image.width, f.duration), (width, 10 + i as u32));
            assert!(f.image.bytes.iter().all(|&b| b == 64 + i as u8));
            let a = f.alpha.unwrap();
            assert_eq!(a.width, width);
            assert!(a.bytes.iter().all(|&b| b == 128 + i as u8));
        }
        assert!(decoded.next().is_none());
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
