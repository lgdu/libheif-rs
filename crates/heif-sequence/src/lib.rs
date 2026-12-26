// SPDX-License-Identifier: LGPL-3.0-or-later
//! Optional dual-codec player for self-contained HEIF tracks. Decode each
//! description with its native backend and return its native dimensions.
//! Playback and seeking share the same outer presentation clock.
use heif_core::{DecoderRun, ItemError, MixedTrack, SequencePlays};
use heif_pixels::PlanarImage;
use std::ops::Range;
mod playback;
pub use playback::RgbaFrame;

#[derive(Debug)]
pub enum DecodeError {
    Invalid(&'static str),
    Container(ItemError),
    Pixels(heif_pixels::PixelError),
    Av1(heif_avif::DecodeError),
    Hevc(heif_heic::DecodeError),
}
impl std::fmt::Display for DecodeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Invalid(s) => f.write_str(s),
            Self::Container(e) => e.fmt(f),
            Self::Pixels(e) => e.fmt(f),
            Self::Av1(e) => e.fmt(f),
            Self::Hevc(e) => e.fmt(f),
        }
    }
}
impl std::error::Error for DecodeError {}
type Result<T> = std::result::Result<T, DecodeError>;

/// Decode a region using the referenced mask's codec, including a grid,
/// identity or grey overlay whose codec differs from the primary image.
pub fn decode_region_mask(data: &[u8], region: &heif_core::Region) -> Result<heif_core::MaskImage> {
    let index = heif_core::ImageIndex::parse(data).map_err(DecodeError::Container)?;
    if let heif_core::Region::ReferencedMask { item_id, .. } = region {
        match &index.mask_codec(*item_id).map_err(DecodeError::Container)? {
            b"av01" => {
                return heif_avif::decode_region_mask(data, region).map_err(DecodeError::Av1);
            }
            b"hvc1" => {
                return heif_heic::decode_region_mask(data, region).map_err(DecodeError::Hevc);
            }
            _ => (),
        }
    }
    index.region_mask(region).map_err(DecodeError::Container)
}

/// Native planes and edited timing. PTS is cumulative across passes.
#[derive(Debug)]
pub struct SequenceFrame {
    pub play_index: u32,
    pub index: usize,
    pub sample_index: usize,
    pub pts: u64,
    pub duration: u32,
    pub image: PlanarImage,
    pub premultiplied: bool,
    pub alpha: Option<PlanarImage>,
    pub depth: Option<PlanarImage>,
}

/// Per-codec preferences used for every run, including Alpha and depth.
#[derive(Default, Debug, Clone, Copy, PartialEq, Eq)]
pub struct DecoderBackends {
    pub av1: heif_core::DecoderBackend,
    pub hevc: heif_core::DecoderBackend,
}

enum Backend<'a> {
    Av1(Box<heif_avif::SequenceCursor<'a>>),
    Hevc(Box<heif_heic::SequenceCursor<'a>>),
}

#[derive(Default)]
struct Stream<'a> {
    range: Range<usize>,
    backend: Option<Backend<'a>>,
    next: usize,
}

impl<'a> Stream<'a> {
    fn image(
        &mut self,
        t: &MixedTrack<'a>,
        sample: usize,
        threads: u32,
        selection: DecoderBackends,
    ) -> Result<PlanarImage> {
        if self.backend.is_none() || !self.range.contains(&sample) {
            // Do not retain old reference surfaces while opening the next codec.
            self.backend = None;
            self.range = t
                .description_range(sample)
                .ok_or(DecodeError::Invalid("sample index"))?;
            self.next = 0;
            self.backend = Some(
                match t.decoder_run(sample).map_err(DecodeError::Container)? {
                    DecoderRun::Av1(track) => Backend::Av1(Box::new(
                        heif_avif::SequenceDecoder::from_track_with_backend(
                            track,
                            heif_avif::SequenceOptions {
                                threads,
                                ..Default::default()
                            },
                            selection.av1,
                        )
                        .map_err(DecodeError::Av1)?
                        .into_cursor(),
                    )),
                    DecoderRun::Hevc(track) => Backend::Hevc(Box::new(
                        heif_heic::SequenceDecoder::from_track_with_backend(
                            track,
                            threads,
                            1,
                            selection.hevc,
                        )
                        .map_err(DecodeError::Hevc)?
                        .into_cursor(),
                    )),
                },
            );
        }
        let rank = t
            .run_frame_index(sample)
            .ok_or(DecodeError::Invalid("output index"))?;
        let local = rank as u64;
        let missing = DecodeError::Invalid("incomplete decoder run");
        let result = match self.backend.as_mut().unwrap() {
            Backend::Av1(ctx) => {
                let f = if rank == self.next {
                    ctx.next().ok_or(missing)?
                } else {
                    ctx.seek_frame(local)
                }
                .map_err(DecodeError::Av1)?;
                (f.sample_index, f.image)
            }
            Backend::Hevc(ctx) => {
                let f = if rank == self.next {
                    ctx.next().ok_or(missing)?
                } else {
                    ctx.seek_frame(local)
                }
                .map_err(DecodeError::Hevc)?;
                (f.sample_index, f.image)
            }
        };
        if result.0 + self.range.start != sample {
            return Err(DecodeError::Invalid("unexpected output sample"));
        }
        self.next = rank + 1;
        Ok(result.1)
    }
}

/// An iterator with absolute frame and timestamp seeks. A successful seek
/// returns the requested frame and leaves the iterator at its successor.
pub struct SequenceDecoder<'a> {
    track: MixedTrack<'a>,
    color: Stream<'a>,
    alpha: Stream<'a>,
    depth: Stream<'a>,
    threads: u32,
    selection: DecoderBackends,
    passes: u32,
    pass: u32,
    next: usize,
}

impl<'a> SequenceDecoder<'a> {
    pub fn new(file: &'a [u8]) -> Result<Self> {
        Self::open(
            MixedTrack::parse(file).map_err(DecodeError::Container)?,
            1,
            1,
            DecoderBackends::default(),
        )
    }

    /// ID zero chooses the first enabled main track.
    pub fn with_track(file: &'a [u8], id: u32, threads: u32, max_plays: u32) -> Result<Self> {
        Self::with_backends(file, id, threads, max_plays, DecoderBackends::default())
    }

    /// Select backends independently for AV1 and HEVC, preserving each choice
    /// across changes of dimensions, description, track and presentation pass.
    pub fn with_backends(
        file: &'a [u8],
        id: u32,
        threads: u32,
        max_plays: u32,
        selection: DecoderBackends,
    ) -> Result<Self> {
        Self::open(
            MixedTrack::parse_track(file, id).map_err(DecodeError::Container)?,
            threads,
            max_plays,
            selection,
        )
    }

    fn open(
        track: MixedTrack<'a>,
        threads: u32,
        max_plays: u32,
        selection: DecoderBackends,
    ) -> Result<Self> {
        if !(1..=64).contains(&threads) || max_plays == 0 {
            return Err(DecodeError::Invalid("threads or playback limit"));
        }
        heif_avif::decoder_info(selection.av1).map_err(DecodeError::Av1)?;
        heif_heic::decoder_info(selection.hevc).map_err(DecodeError::Hevc)?;
        let passes = match track.plays {
            SequencePlays::Infinite => max_plays,
            SequencePlays::Finite(n) => n.min(max_plays.into()) as u32,
        };
        let last = u64::from(passes - 1);
        track
            .presentation_duration()
            .checked_mul(last)
            .and_then(|n| n.checked_add(track.pass_duration(last)))
            .ok_or(DecodeError::Container(ItemError::Limit))?;
        Ok(Self {
            track,
            color: Stream::default(),
            alpha: Stream::default(),
            depth: Stream::default(),
            threads,
            selection,
            passes,
            pass: 0,
            next: 0,
        })
    }

    pub fn track(&self) -> &MixedTrack<'a> {
        &self.track
    }

    pub fn timescale(&self) -> u32 {
        self.track.presentation_timescale()
    }

    pub fn seek_frame(&mut self, number: u64) -> Result<SequenceFrame> {
        let n = self.track.frame_count() as u64;
        self.read(number / n, (number % n) as usize)
    }

    pub fn seek_timestamp(&mut self, pts: u64) -> Result<SequenceFrame> {
        let n = self.track.presentation_duration();
        let i = self
            .track
            .pass_frame_at_pts(pts / n, pts % n)
            .ok_or(DecodeError::Invalid("sequence timestamp"))?;
        self.read(pts / n, i)
    }

    fn read(&mut self, pass: u64, index: usize) -> Result<SequenceFrame> {
        if pass >= self.passes.into() {
            return Err(DecodeError::Invalid("playback pass"));
        }
        let t = &self.track;
        let f = t
            .pass_frame_timing(pass, index)
            .ok_or(DecodeError::Invalid("frame number"))?;
        // A decoding error poisons all partial state, but a subsequent
        // explicit seek may open a fresh run.
        if self.pass == self.passes {
            self.color = Stream::default();
            self.alpha = Stream::default();
            self.depth = Stream::default();
        }
        self.pass = self.passes;
        let image = self
            .color
            .image(t, f.sample_index, self.threads, self.selection)?;
        let aux = |ctx: &mut Stream<'a>, a: &MixedTrack<'a>| {
            let i = a
                .pass_frame_timing(pass, index)
                .ok_or(DecodeError::Invalid("auxiliary frame"))?
                .sample_index;
            ctx.image(a, i, 1, self.selection)
        };
        let alpha = t
            .alpha_track()
            .map(|a| aux(&mut self.alpha, a))
            .transpose()?;
        let depth = t
            .depth_track()
            .map(|a| aux(&mut self.depth, a))
            .transpose()?;
        let play_index = pass as u32;
        if index + 1 == t.pass_frame_count(pass) {
            self.pass = play_index + 1;
            self.next = 0;
        } else {
            self.pass = play_index;
            self.next = index + 1;
        }
        Ok(SequenceFrame {
            play_index,
            index,
            sample_index: f.sample_index,
            pts: pass * t.presentation_duration() + f.pts,
            duration: f.duration,
            image,
            alpha,
            depth,
            premultiplied: t.is_premultiplied(),
        })
    }
}

impl Iterator for SequenceDecoder<'_> {
    type Item = Result<SequenceFrame>;
    fn next(&mut self) -> Option<Self::Item> {
        if self.pass >= self.passes || self.next >= self.track.pass_frame_count(self.pass.into()) {
            return None;
        }
        Some(self.read(self.pass.into(), self.next))
    }
}
