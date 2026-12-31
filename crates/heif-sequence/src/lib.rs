// SPDX-License-Identifier: LGPL-3.0-or-later
//! Multi-codec player for self-contained HEIF tracks. Decode each
//! description with its native backend and return its native dimensions.
//! Playback and seeking share the same outer presentation clock.
use heif_core::{DecoderRun, ItemError, MixedTrack, SequencePlays};
use heif_pixels::PlanarImage;
use std::ops::Range;
mod playback;
mod uncompressed;
pub use playback::RgbaFrame;

#[derive(Debug)]
pub enum DecodeError {
    Invalid(&'static str),
    Container(ItemError),
    Pixels(heif_pixels::PixelError),
    #[cfg(feature = "jpeg")]
    Jpeg(heif_jpeg::Error),
    JpegDisabled,
    #[cfg(feature = "avc")]
    Avc(heif_avc::Error),
    AvcDisabled,
    #[cfg(feature = "vvc")]
    Vvc(heif_vvc::Error),
    VvcDisabled,
    #[cfg(feature = "j2k")]
    Jpeg2000(heif_j2k::Error),
    Jpeg2000Disabled,
    Av1(heif_avif::DecodeError),
    Hevc(heif_heic::DecodeError),
}
impl std::fmt::Display for DecodeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Invalid(s) => f.write_str(s),
            Self::Container(e) => e.fmt(f),
            Self::Pixels(e) => e.fmt(f),
            #[cfg(feature = "jpeg")]
            Self::Jpeg(e) => e.fmt(f),
            #[cfg(feature = "j2k")]
            Self::Jpeg2000(e) => e.fmt(f),
            Self::Jpeg2000Disabled => f.write_str("JPEG 2000 requires the j2k feature"),
            #[cfg(feature = "avc")]
            Self::Avc(e) => e.fmt(f),
            Self::AvcDisabled => f.write_str("AVC requires the avc feature"),
            #[cfg(feature = "vvc")]
            Self::Vvc(e) => e.fmt(f),
            Self::VvcDisabled => f.write_str("VVC requires the vvc feature"),
            Self::JpegDisabled => f.write_str("Motion JPEG requires the jpeg feature"),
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

impl DecoderBackends {
    fn resolve(self) -> Result<Self> {
        Ok(Self {
            av1: heif_avif::decoder_info(self.av1)
                .map_err(DecodeError::Av1)?
                .backend,
            hevc: heif_heic::decoder_info(self.hevc)
                .map_err(DecodeError::Hevc)?
                .backend,
        })
    }
}

#[derive(Clone, Copy)]
struct Selection {
    video: DecoderBackends,
    #[cfg(feature = "avc")]
    avc: heif_core::DecoderBackend,
    #[cfg(feature = "vvc")]
    vvc: heif_core::DecoderBackend,
    #[cfg(feature = "jpeg")]
    jpeg: heif_core::DecoderBackend,
    #[cfg(feature = "j2k")]
    j2k: heif_core::DecoderBackend,
}

enum Backend<'a> {
    #[cfg(feature = "j2k")]
    Jpeg2000(Box<heif_core::Jpeg2000Track<'a>>),
    Uncompressed(Box<heif_core::UncompressedTrack<'a>>),
    #[cfg(feature = "jpeg")]
    Jpeg(Box<heif_core::JpegTrack<'a>>),
    #[cfg(feature = "avc")]
    Avc(Box<heif_avc::SequenceDecoder<'a>>),
    #[cfg(feature = "vvc")]
    Vvc(Box<heif_vvc::SequenceDecoder<'a>>),
    Av1(Box<heif_avif::SequenceCursor<'a>>),
    Hevc(Box<heif_heic::SequenceCursor<'a>>),
}

#[derive(Default)]
struct Stream<'a> {
    range: Range<usize>,
    backend: Option<Backend<'a>>,
    next: usize,
    #[cfg(any(feature = "jpeg", feature = "j2k"))]
    budget: heif_core::SequenceDecodeBudget,
}

impl<'a> Stream<'a> {
    fn image(
        &mut self,
        t: &MixedTrack<'a>,
        sample: usize,
        threads: u32,
        selection: Selection,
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
                    #[cfg(feature = "jpeg")]
                    DecoderRun::Jpeg(track) => Backend::Jpeg(Box::new(track)),
                    #[cfg(not(feature = "jpeg"))]
                    DecoderRun::Jpeg(_) => return Err(DecodeError::JpegDisabled),
                    #[cfg(feature = "j2k")]
                    DecoderRun::Jpeg2000(track) => Backend::Jpeg2000(Box::new(track)),
                    #[cfg(not(feature = "j2k"))]
                    DecoderRun::Jpeg2000(_) => return Err(DecodeError::Jpeg2000Disabled),
                    DecoderRun::Uncompressed(track) => Backend::Uncompressed(Box::new(track)),
                    #[cfg(feature = "avc")]
                    DecoderRun::Avc(track) => Backend::Avc(Box::new(
                        heif_avc::SequenceDecoder::from_track_with_backend(
                            track,
                            threads,
                            1,
                            selection.avc,
                        )
                        .map_err(DecodeError::Avc)?,
                    )),
                    #[cfg(not(feature = "avc"))]
                    DecoderRun::Avc(_) => return Err(DecodeError::AvcDisabled),
                    #[cfg(feature = "vvc")]
                    DecoderRun::Vvc(track) => Backend::Vvc(Box::new(
                        heif_vvc::SequenceDecoder::from_track_with_backend(
                            track,
                            threads,
                            1,
                            selection.vvc,
                        )
                        .map_err(DecodeError::Vvc)?,
                    )),
                    #[cfg(not(feature = "vvc"))]
                    DecoderRun::Vvc(_) => return Err(DecodeError::VvcDisabled),
                    DecoderRun::Av1(track) => Backend::Av1(Box::new(
                        heif_avif::SequenceDecoder::from_track_with_backend(
                            track,
                            heif_avif::SequenceOptions {
                                threads,
                                ..Default::default()
                            },
                            selection.video.av1,
                        )
                        .map_err(DecodeError::Av1)?
                        .into_cursor(),
                    )),
                    DecoderRun::Hevc(track) => Backend::Hevc(Box::new(
                        heif_heic::SequenceDecoder::from_track_with_backend(
                            track,
                            threads,
                            1,
                            selection.video.hevc,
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
            #[cfg(feature = "jpeg")]
            Backend::Jpeg(track) => {
                use heif_core::SequenceCodec::Jpeg;
                // Every JPEG sample is independent. Index by physical sample
                // even when edits have changed the presentation order.
                let n = sample - self.range.start;
                self.budget.submit(Jpeg).map_err(DecodeError::Container)?;
                let image = heif_jpeg::decode_sample(track, n, selection.jpeg)
                    .map_err(DecodeError::Jpeg)?;
                self.budget.received(Jpeg);
                (n, image)
            }
            #[cfg(feature = "j2k")]
            Backend::Jpeg2000(track) => {
                use heif_core::SequenceCodec::Jpeg2000;
                let n = sample - self.range.start;
                self.budget
                    .submit(Jpeg2000)
                    .map_err(DecodeError::Container)?;
                let image = heif_j2k::decode_sample(track, n, selection.j2k)
                    .map_err(DecodeError::Jpeg2000)?;
                self.budget.received(Jpeg2000);
                (n, image)
            }
            Backend::Uncompressed(track) => {
                let n = sample - self.range.start;
                let img = track.decode_sample(n).map_err(DecodeError::Container)?;
                (n, uncompressed::planar(img)?)
            }
            #[cfg(feature = "avc")]
            Backend::Avc(ctx) => {
                let f = if rank == self.next {
                    ctx.next().ok_or(missing)?
                } else {
                    ctx.seek_frame(local)
                }
                .map_err(DecodeError::Avc)?;
                (f.sample_index, f.image)
            }
            #[cfg(feature = "vvc")]
            Backend::Vvc(ctx) => {
                let f = if rank == self.next {
                    ctx.next().ok_or(missing)?
                } else {
                    ctx.seek_frame(local)
                }
                .map_err(DecodeError::Vvc)?;
                (f.sample_index, f.image)
            }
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
    selection: Selection,
    passes: u32,
    pass: u32,
    next: usize,
    failed: Option<(u32, usize)>,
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

    /// Decode the complete unedited media timeline once, including any
    /// associated auxiliary images, in composition order.
    pub fn media_once(file: &'a [u8], id: u32, threads: u32) -> Result<Self> {
        let track = heif_core::SequenceMovie::parse(file)
            .and_then(|movie| movie.media_track(id))
            .map_err(DecodeError::Container)?;
        Self::open(track, threads, 1, DecoderBackends::default())
    }

    /// Preserve elementary-stream color signals until the C client's
    /// warning and range-correction policy is known.
    #[doc(hidden)]
    pub fn media_for_libheif(file: &'a [u8], id: u32, threads: u32) -> Result<Self> {
        let track = heif_core::SequenceMovie::parse_for_libheif(file)
            .and_then(|movie| movie.media_track(id))
            .map_err(DecodeError::Container)?;
        Self::indexed_for_libheif(track, threads)
    }

    /// C callback readers supply indexed packets on demand.
    #[doc(hidden)]
    pub fn indexed_for_libheif(mut track: MixedTrack<'a>, threads: u32) -> Result<Self> {
        track.defer_color();
        Self::open(track, threads, 1, DecoderBackends::default())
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

    /// Decode a complete, independently startable group from a bounded
    /// fragment window. PTS and sample indices are local to this group.
    /// The returned base is in media ticks. Add it to the track's signed
    /// composition_time to recover timestamps before edit lists.
    pub fn from_window(
        window: &'a heif_core::FragmentWindow,
        id: u32,
        threads: u32,
        selection: DecoderBackends,
    ) -> Result<(u64, Self)> {
        let (base, track) = window.visual_group(id).map_err(DecodeError::Container)?;
        Ok((base, Self::open(track, threads, 1, selection)?))
    }

    /// Enter a complete fragment group at a signed, absolute media PTS
    /// before edits. The first iterator result is the picture covering the
    /// requested tick. Earlier packets, including cross-fragment references
    /// and auxiliary images, are decoded only as required. Add the returned
    /// origin to local output PTS to recover the original media clock.
    pub fn from_window_at(
        window: &'a heif_core::FragmentWindow,
        id: u32,
        pts: i64,
        threads: u32,
        selection: DecoderBackends,
    ) -> Result<(i64, Self)> {
        let (start, track) = window
            .timed_visual_group(id)
            .map_err(DecodeError::Container)?;
        let next = u64::try_from(i128::from(pts) - i128::from(start))
            .ok()
            .and_then(|tick| track.frame_at_pts(tick))
            .ok_or(DecodeError::Invalid("timestamp outside fragment group"))?;
        let mut decoder = Self::open(track, threads, 1, selection)?;
        decoder.next = next;
        Ok((start, decoder))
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
        let selection = selection.resolve()?;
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
            selection: Selection {
                video: selection,
                #[cfg(feature = "avc")]
                avc: heif_core::DecoderBackend::Auto,
                #[cfg(feature = "vvc")]
                vvc: heif_core::DecoderBackend::Auto,
                #[cfg(feature = "jpeg")]
                jpeg: heif_core::DecoderBackend::Auto,
                #[cfg(feature = "j2k")]
                j2k: heif_core::DecoderBackend::Auto,
            },
            passes,
            pass: 0,
            next: 0,
            failed: None,
        })
    }

    /// The effective AV1 and HEVC choices with Auto resolved.
    pub fn video_backends(&self) -> DecoderBackends {
        self.selection.video
    }

    /// Change AV1 and HEVC choices together without advancing playback.
    /// Both are validated before releasing any active cursor. Only changed
    /// codecs reopen, from their own sync point, on the next output.
    pub fn set_video_backends(&mut self, choices: DecoderBackends) -> Result<()> {
        let video = choices.resolve()?;
        let previous = self.selection.video;
        for stream in [&mut self.color, &mut self.alpha, &mut self.depth] {
            let reset = match &stream.backend {
                Some(Backend::Av1(_)) => previous.av1 != video.av1,
                Some(Backend::Hevc(_)) => previous.hevc != video.hevc,
                _ => false,
            };
            if reset {
                *stream = Stream::default();
            }
        }
        self.selection.video = video;
        Ok(())
    }

    /// Retry a failed decode at its original pass and presentation index.
    /// A failure stops iteration. Change the backend explicitly if desired,
    /// then retry once with fresh color, Alpha and depth cursors. A failed
    /// retry leaves the same frame pending. Success or a successful seek
    /// clears the pending frame. No retry or codec substitution is implicit.
    pub fn retry_frame(&mut self) -> Result<SequenceFrame> {
        let (pass, index) = self.failed.ok_or(DecodeError::Invalid("no failed frame"))?;
        self.read(pass.into(), index)
    }

    /// Select the AVC decoder. A change discards only active AVC state.
    /// The next output starts from the appropriate sync sample.
    #[cfg(feature = "avc")]
    pub fn set_avc_backend(&mut self, backend: heif_core::DecoderBackend) -> Result<()> {
        let resolved = heif_avc::decoder_info(backend)
            .map_err(DecodeError::Avc)?
            .backend;
        if resolved != self.selection.avc {
            for stream in [&mut self.color, &mut self.alpha, &mut self.depth] {
                if matches!(stream.backend, Some(Backend::Avc(_))) {
                    *stream = Stream::default();
                }
            }
            self.selection.avc = resolved;
        }
        Ok(())
    }

    /// Select the VVC decoder. A change discards only active VVC state.
    /// The next output starts from the appropriate sync sample.
    #[cfg(feature = "vvc")]
    pub fn set_vvc_backend(&mut self, backend: heif_core::DecoderBackend) -> Result<()> {
        let resolved = heif_vvc::decoder_info(backend)
            .map_err(DecodeError::Vvc)?
            .backend;
        if resolved != self.selection.vvc {
            for stream in [&mut self.color, &mut self.alpha, &mut self.depth] {
                if matches!(stream.backend, Some(Backend::Vvc(_))) {
                    *stream = Stream::default();
                }
            }
            self.selection.vvc = resolved;
        }
        Ok(())
    }

    /// Set the decoder for subsequent mjpg samples, independently of AV1
    /// and HEVC. The selection survives seeks, repetitions and codec changes.
    #[cfg(feature = "jpeg")]
    pub fn set_jpeg_backend(&mut self, backend: heif_core::DecoderBackend) -> Result<()> {
        self.selection.jpeg = heif_jpeg::decoder_info(backend)
            .map_err(DecodeError::Jpeg)?
            .backend;
        Ok(())
    }

    /// Select the JPEG 2000 decoder for subsequent samples, including HTJ2K.
    #[cfg(feature = "j2k")]
    pub fn set_j2k_backend(&mut self, backend: heif_core::DecoderBackend) -> Result<()> {
        self.selection.j2k = heif_j2k::decoder_info(backend)
            .map_err(DecodeError::Jpeg2000)?
            .backend;
        Ok(())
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
        self.failed = Some((pass as u32, index));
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
        self.failed = None;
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

#[cfg(test)]
mod recovery;
