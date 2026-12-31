// SPDX-License-Identifier: LGPL-3.0-or-later
//! AV1/HEVC tracks. Native contexts own prediction state, Rust
//! owns all timing, layout checks, sample descriptions and BMFF output.
use super::{EncodeError, mux};
use crate::{EncodeMode, Format, PlanarImage};
use heif_core::{
    CttsVersion, ItemError, Nclx, SequenceConfig, SequenceCover, SequencePlays, SequenceWriter,
};
use heif_core::{SequenceDescriptions, VisualHandler};
use heif_pixels::{PixelError, SequenceContentKind, SequenceGop, SequenceProfile, prepare_planar};
use std::{
    borrow::Cow,
    ffi::c_void,
    ptr::{self, NonNull},
};

/// Encoding settings shared by all frames of a sequence.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SequenceEncodingOptions {
    /// Ticks per second for movie, picture and optional Alpha track.
    pub timescale: u32,
    /// Total presentations, including the first. Never duplicates pixels.
    pub plays: SequencePlays,
    pub color: EncodeMode,
    pub alpha: EncodeMode,
    /// Maximum keyframe spacing. Use 1 for independently coded frames.
    pub keyframe_interval: u32,
    /// Thread budget per encoder, from 1 through 64.
    pub threads: u32,
}

impl Default for SequenceEncodingOptions {
    fn default() -> Self {
        Self {
            timescale: 1000,
            plays: SequencePlays::Finite(1),
            color: EncodeMode::Lossy(80),
            alpha: EncodeMode::Lossless,
            keyframe_interval: 30,
            threads: 1,
        }
    }
}

impl SequenceEncodingOptions {
    /// libheif's default track clock. Use with `SequenceEncoder::with_profile`,
    /// which takes keyframe distances from the versioned profile instead.
    pub fn libheif_defaults() -> Self {
        Self {
            timescale: 90_000,
            ..Self::default()
        }
    }
}

/// HEVC prediction and timing options. Defaults to closed low-delay GOPs.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct HevcGopOptions {
    /// Maximum consecutive B pictures, 0..=16. Reserve two reference slots
    /// in the keyframe interval when enabling B pictures.
    pub b_frames: u8,
    /// Allow CRA pictures and leading RASL pictures after the first IDR.
    pub open_gop: bool,
    /// Let x265 use a middle B picture as a reference. Requires at least two B slots.
    pub b_pyramid: bool,
    /// Signed offsets by default. V0 shifts each reordered track and adds an edit.
    pub ctts_version: CttsVersion,
}

/// Encode one non-fragmented image sequence with optional Alpha and depth.
/// The first frame fixes dimensions, per-track format and color signaling.
/// Subsequent calls need only keep their input alive during `push_frame`.
/// A native coding error terminates this encoder. Layout errors can be fixed
/// and resubmitted. Call `finish` even for single-frame sequences.
///
/// HEVC requires sides of at least 16 and complete chroma groups. AV1 also
/// accepts odd dimensions. Use [Self::set_cover] for a separate primary item.
pub struct SequenceEncoder {
    options: SequenceEncodingOptions,
    picture_gop: HevcGopOptions,
    alpha_gop: HevcGopOptions,
    depth_gop: HevcGopOptions,
    profile: Option<SequenceProfile>,
    handler: VisualHandler,
    picture_encoder: EncoderSettings,
    auxiliary_encoder: EncoderSettings,
    target: Option<Format>,
    cover: Option<SequenceCover>,
    edits: Option<heif_core::SequenceEditList>,
    premultiplied: bool,
    state: Option<State>,
    failed: bool,
}

struct State {
    writer: SequenceWriter,
    picture: Track,
    alpha: Option<Track>,
    depth: Option<Track>,
    durations: Vec<u32>,
}

impl SequenceEncoder {
    /// Validate the settings before opening either codec.
    pub fn new(options: SequenceEncodingOptions) -> Result<Self, EncodeError> {
        use EncodeError::Invalid;
        if options.timescale == 0 || options.plays == SequencePlays::Finite(0) {
            return Err(Invalid("sequence clock or plays"));
        }
        if !(1..=64).contains(&options.threads) {
            return Err(Invalid("thread count"));
        }
        if !(1..=1_000_000).contains(&options.keyframe_interval) {
            return Err(Invalid("keyframe interval"));
        }
        if [options.color, options.alpha]
            .iter()
            .any(|m| matches!(m, EncodeMode::Lossy(101..)))
        {
            return Err(Invalid("quality"));
        }
        Ok(Self {
            options,
            picture_gop: HevcGopOptions::default(),
            alpha_gop: HevcGopOptions::default(),
            depth_gop: HevcGopOptions::default(),
            profile: None,
            handler: VisualHandler::Picture,
            picture_encoder: EncoderSettings::default(),
            auxiliary_encoder: EncoderSettings::default(),
            target: None,
            cover: None,
            edits: None,
            premultiplied: false,
            state: None,
            failed: false,
        })
    }

    /// Select independent encoders for the main picture and auxiliary tracks.
    /// Set this before the first frame. Pre-encoded covers are unaffected.
    /// The default pair is libaom for AVIF and x265 for HEIC.
    pub fn set_backends(
        &mut self,
        picture: EncoderChoice,
        auxiliary: EncoderChoice,
    ) -> Result<(), EncodeError> {
        if self.state.is_some() || self.failed {
            return Err(EncodeError::Invalid("encoder change after first frame"));
        }
        picture.check(self.options.threads)?;
        auxiliary.check(self.options.threads)?;
        self.picture_encoder = picture.into();
        self.auxiliary_encoder = auxiliary.into();
        Ok(())
    }

    /// Set rav1e or SVT options for the picture track before the first frame.
    /// The plugin owns picture quality, thread count and output chroma. The
    /// auxiliary encoder is unchanged. A later `set_backends` resets this.
    #[cfg(heif_av1)]
    pub fn set_picture_parameters(
        &mut self,
        parameters: crate::Av1EncoderParameters,
    ) -> Result<(), EncodeError> {
        if self.state.is_some() || self.failed {
            return Err(EncodeError::Invalid("encoder change after first frame"));
        }
        self.picture_encoder = parameters.into();
        Ok(())
    }

    /// Set the inclusive libaom quantizer ranges for color and Alpha.
    /// Bounds must be in 0..=63. Call after selecting the backends, before
    /// submitting any frames. A lossless mode always uses zero quantizers.
    #[cfg(heif_av1)]
    pub fn set_aom_quantizers(
        &mut self,
        color: (u32, u32),
        alpha: (u32, u32),
    ) -> Result<(), EncodeError> {
        if self.state.is_some() || self.failed {
            return Err(EncodeError::Invalid("encoder change after first frame"));
        }
        if [color, alpha]
            .iter()
            .any(|&(min, max)| min > max || max > 63)
            || self.picture_encoder.choice.backend != EncoderBackend::Aom
            || self.auxiliary_encoder.choice.backend != EncoderBackend::Aom
        {
            return Err(EncodeError::Invalid("libaom quantizers"));
        }
        self.picture_encoder.quantizers = Some(color);
        self.auxiliary_encoder.quantizers = Some(alpha);
        Ok(())
    }

    /// Apply libheif's versioned sequence options. `None` selects its defaults.
    /// The profile supersedes `options.keyframe_interval`. Zero distances
    /// use the libheif plugin defaults (including all-intra high-depth
    /// HEVC when max is zero). Select the handler before encoding so automatic
    /// content tuning is known for all tracks, including Alpha.
    pub fn with_profile(
        mut options: SequenceEncodingOptions,
        handler: VisualHandler,
        profile: Option<&SequenceProfile>,
    ) -> Result<Self, EncodeError> {
        let p = SequenceProfile::resolve(profile, handler);
        let (min, max) = (p.keyframe_distance_min, p.keyframe_distance_max);
        if max > 1_000_000
            || min > 1_000_000
            || (max != 0 && min > max)
            || p.color_conversion_options.version != 1
        {
            return Err(EncodeError::Invalid("sequence profile"));
        }
        let interval = if p.gop_structure == SequenceGop::IntraOnly {
            1
        } else {
            max
        };
        options.keyframe_interval = interval.max(1);
        let mut e = Self::new(options)?;
        e.options.keyframe_interval = interval;
        if !cfg!(heif_av1)
            && p.gop_structure == SequenceGop::Unrestricted
            && (interval == 0 || interval >= 3)
        {
            e.picture_gop.b_frames = 1;
            e.alpha_gop = e.picture_gop;
            e.depth_gop = e.picture_gop;
        }
        e.handler = handler;
        e.profile = Some(p);
        Ok(e)
    }

    /// The concrete profile sent to this encoder, after applying version defaults.
    pub fn profile(&self) -> Option<SequenceProfile> {
        self.profile
    }

    /// Choose a planar output format before the first frame. The source
    /// and target bit depths must match. Applies to the main track only.
    pub fn set_output_format(&mut self, format: Format) -> Result<(), EncodeError> {
        if self.state.is_some() || self.profile.is_none() {
            return Err(EncodeError::Invalid("set format before profiled frames"));
        }
        self.target = Some(format);
        Ok(())
    }

    /// Enable up to 16 consecutive B pictures in closed HEVC GOPs. The
    /// interval must fit both surrounding references. Zero selects the
    /// default low-delay mode. Input remains in presentation order.
    #[cfg(not(heif_av1))]
    pub fn with_b_frames(options: SequenceEncodingOptions, count: u8) -> Result<Self, EncodeError> {
        Self::with_gop(
            options,
            HevcGopOptions {
                b_frames: count,
                ..Default::default()
            },
        )
    }

    /// Encode in display order with optional open GOPs, hierarchical B pictures
    /// and unsigned composition timing. The first picture is always an IDR.
    ///
    /// For libheif 1.23.7 playback, use flat B pictures and V1 for loops.
    /// Its libde265 plugin can drop queued pictures with a B pyramid, and
    /// the reader plays nonzero-start edits only once.
    #[cfg(not(heif_av1))]
    pub fn with_gop(
        options: SequenceEncodingOptions,
        gop: HevcGopOptions,
    ) -> Result<Self, EncodeError> {
        Self::with_track_gops(options, gop, gop, gop)
    }

    /// Configure the prediction structure independently for each HEVC track.
    /// Input remains in presentation order with a common clock, keyframe
    /// interval and composition offset version. An unused track's options
    /// are checked too. Each encoder is drained separately at the end.
    #[cfg(not(heif_av1))]
    pub fn with_track_gops(
        options: SequenceEncodingOptions,
        picture: HevcGopOptions,
        alpha: HevcGopOptions,
        depth: HevcGopOptions,
    ) -> Result<Self, EncodeError> {
        let mut encoder = Self::new(options)?;
        for gop in [picture, alpha, depth] {
            if gop.ctts_version != picture.ctts_version {
                return Err(EncodeError::Invalid("mixed composition offset versions"));
            }
            let count = gop.b_frames;
            if count > 16 || (count != 0 && u32::from(count) + 2 > options.keyframe_interval) {
                return Err(EncodeError::Invalid("B-frame count or keyframe interval"));
            }
            if gop.b_pyramid && count < 2 {
                return Err(EncodeError::Invalid(
                    "B pyramid needs at least two B frames",
                ));
            }
            if gop.open_gop && options.keyframe_interval == 1 {
                return Err(EncodeError::Invalid(
                    "open GOP needs an inter-frame interval",
                ));
            }
        }
        encoder.picture_gop = picture;
        encoder.alpha_gop = alpha;
        encoder.depth_gop = depth;
        Ok(encoder)
    }

    /// Encode a separate opaque primary image before the first animation frame.
    /// The still uses the planar encoder's color and size rules, its own
    /// quality and dimensions, and no duration or sample number.
    pub fn set_cover(&mut self, image: &PlanarImage, mode: EncodeMode) -> Result<(), EncodeError> {
        if self.state.is_some() || self.cover.is_some() {
            return Err(EncodeError::Invalid("cover must precede frames"));
        }
        self.set_encoded_cover(&super::encode_planar_with_threads(
            image,
            mode,
            self.options.threads,
        )?)
    }

    /// Set the movie clock and edit list before submitting the first frame.
    /// The encoder's timescale still describes the physical media.
    pub fn set_edits(&mut self, edits: heif_core::SequenceEditList) -> Result<(), EncodeError> {
        if self.state.is_some() {
            return Err(EncodeError::Invalid("edits must precede frames"));
        }
        self.edits = Some(edits);
        Ok(())
    }

    /// Encode an independent transparent still. Its Alpha association is
    /// independent of the movie. Input pixels are stored as supplied.
    pub fn set_cover_with_alpha(
        &mut self,
        image: &crate::AlphaImage,
        mode: EncodeMode,
    ) -> Result<(), EncodeError> {
        if self.state.is_some() || self.cover.is_some() {
            return Err(EncodeError::Invalid("cover must precede frames"));
        }
        self.set_encoded_cover(&crate::encode_planar_with_alpha_depth(
            &image.color,
            &image.alpha,
            image.alpha_bit_depth,
            crate::AlphaOptions {
                color: mode,
                alpha: self.options.alpha,
                premultiplied: image.premultiplied,
                threads: Some(self.options.threads),
            },
        )?)
    }

    /// Attach a same-codec image collection or a single still, including grid, identity
    /// and overlay graphs. This preserves the compressed data and item links.
    pub fn set_encoded_cover(&mut self, file: &[u8]) -> Result<(), EncodeError> {
        if self.state.is_some() || self.cover.is_some() {
            return Err(EncodeError::Invalid("cover must precede frames"));
        }
        let cover = SequenceCover::parse(file).map_err(container)?;
        if cover.is_avif() != cfg!(heif_av1) {
            return Err(EncodeError::Invalid("cover codec"));
        }
        self.cover = Some(cover);
        Ok(())
    }

    /// Signal already premultiplied color. Requires Alpha on every frame.
    /// Call before encoding the first frame. Does not alter sample values.
    pub fn set_premultiplied(&mut self, value: bool) -> Result<(), EncodeError> {
        if self.state.is_some() {
            return Err(EncodeError::Invalid("association must precede frames"));
        }
        self.premultiplied = value;
        Ok(())
    }

    /// Submit tightly packed native planes in display order. Duration must
    /// be at least one tick. Alpha is optional I400 at its own fixed depth.
    /// A color profile or explicit encoder parameters can request chroma
    /// conversion. No premultiplication or implicit rescaling is applied.
    pub fn push_frame(
        &mut self,
        image: &PlanarImage,
        alpha: Option<&PlanarImage>,
        duration: u32,
    ) -> Result<(), EncodeError> {
        self.push_frame_with_depth(image, alpha, None, duration)
    }

    fn convert_picture(&self, image: &PlanarImage) -> Result<Option<PlanarImage>, EncodeError> {
        #[cfg(heif_av1)]
        if let Some(p) = self.picture_encoder.parameters {
            return p.convert(image, self.profile.unwrap_or_default(), self.target);
        }
        let Some(profile) = self.profile else {
            return Ok(None);
        };
        profile
            .convert(image, self.target.unwrap_or(image.format))
            .map_err(|err| match err {
                PixelError::Limit => EncodeError::Limit,
                _ => EncodeError::Invalid("sequence color conversion"),
            })
    }

    /// Supply an independent, lossless I400 depth plane at the image size.
    /// Its bit depth may differ from color and Alpha. Each plane's layout
    /// and presence remain fixed for the entire sequence.
    pub fn push_frame_with_depth(
        &mut self,
        image: &PlanarImage,
        alpha: Option<&PlanarImage>,
        depth: Option<&PlanarImage>,
        duration: u32,
    ) -> Result<(), EncodeError> {
        use EncodeError::Invalid;
        if self.failed {
            return Err(EncodeError::Codec);
        }
        let alpha = alpha.filter(|_| self.profile.is_none_or(|p| p.save_alpha_channel));
        if self.premultiplied && alpha.is_none() {
            return Err(Invalid("premultiplied sequence needs Alpha"));
        }
        if duration == 0 {
            return Err(Invalid("frame duration"));
        }
        let converted = self.convert_picture(image)?;
        let image = converted.as_ref().unwrap_or(image);
        let layout = Layout::new(image, false)?;
        let coverage = alpha.map(|a| Layout::new(a, true)).transpose()?;
        let depth_layout = depth.map(|a| Layout::new(a, true)).transpose()?;
        if depth_layout.is_some_and(|a| (a.width, a.height) != (layout.width, layout.height)) {
            return Err(Invalid("depth dimensions"));
        }
        if coverage.is_some_and(|a| (a.width, a.height) != (layout.width, layout.height)) {
            return Err(Invalid("Alpha dimensions"));
        }
        #[cfg(not(heif_av1))]
        if self.auxiliary_encoder.choice.backend == EncoderBackend::Kvazaar
            && usize::from(coverage.is_some())
                + usize::from(depth_layout.is_some())
                + usize::from(self.picture_encoder.choice.backend == EncoderBackend::Kvazaar)
                > 1
        {
            return Err(Invalid("Kvazaar permits one active encoder"));
        }
        if let Some(s) = &self.state {
            if s.picture.layout != layout
                || s.alpha.as_ref().map(|a| a.layout) != coverage
                || s.depth.as_ref().map(|a| a.layout) != depth_layout
            {
                return Err(Invalid("sequence layout change"));
            }
            if s.durations.len() >= 1_000_000 {
                return Err(EncodeError::Limit);
            }
        }
        // Validate all buffers before any encoder can advance.
        let pixels = prepare(image)?;
        let mask = alpha.map(prepare).transpose()?;
        let distances = depth.map(prepare).transpose()?;
        if self.state.is_none() {
            let mut writer = SequenceWriter::new(
                layout.width as u16,
                layout.height as u16,
                self.options.timescale,
                self.options.plays,
                layout.color,
            )
            .map_err(container)?;
            writer.set_ctts_version(self.picture_gop.ctts_version);
            writer.set_premultiplied(self.premultiplied);
            let track = |layout, role| {
                let (choice, gop) = match role {
                    Role::Picture => (self.picture_encoder, self.picture_gop),
                    Role::Alpha => (self.auxiliary_encoder, self.alpha_gop),
                    Role::Depth => (self.auxiliary_encoder, self.depth_gop),
                };
                Track::new(
                    layout,
                    self.options,
                    role,
                    duration,
                    gop,
                    self.profile,
                    choice,
                )
            };
            let picture = track(layout, Role::Picture)?;
            let alpha = coverage.map(|a| track(a, Role::Alpha)).transpose()?;
            let depth = depth_layout.map(|a| track(a, Role::Depth)).transpose()?;
            if let Some(edits) = self.edits.take() {
                writer.set_edits(edits)
            }
            if let Some(cover) = self.cover.take() {
                writer.set_prepared_cover(cover).map_err(container)?;
            }
            self.state = Some(State {
                writer,
                picture,
                alpha,
                depth,
                durations: Vec::new(),
            });
        }
        let state = self.state.as_mut().unwrap();
        state
            .durations
            .try_reserve(1)
            .map_err(|_| EncodeError::Limit)?;
        state.durations.push(duration);
        self.failed = true;
        state
            .picture
            .send(Some(&pixels), &state.durations, &mut state.writer)?;
        if let (Some(track), Some(bytes)) = (&mut state.alpha, mask) {
            track.send(Some(&bytes), &state.durations, &mut state.writer)?;
        }
        if let (Some(track), Some(bytes)) = (&mut state.depth, distances) {
            track.send(Some(&bytes), &state.durations, &mut state.writer)?;
        }
        self.failed = false;
        Ok(())
    }

    /// Drain every track, verify one display sample per input and finish
    /// the movie. An empty encoder cannot produce a valid sequence.
    pub fn finish(self) -> Result<Vec<u8>, EncodeError> {
        let handler = self.handler;
        let state = self.drain_tracks()?;
        state
            .writer
            .finish_with_handler(
                handler,
                SequenceDescriptions::single(&state.picture.config()),
                state
                    .alpha
                    .as_ref()
                    .map(Track::config)
                    .as_ref()
                    .map(SequenceDescriptions::single),
                state
                    .depth
                    .as_ref()
                    .map(Track::config)
                    .as_ref()
                    .map(SequenceDescriptions::single),
            )
            .map_err(container)
    }

    /// Drain this group into a multi-track movie and return its main ID.
    /// Submit optional metadata and references before finishing the muxer.
    pub fn finish_into(
        self,
        movie: &mut heif_core::SequenceMuxer,
        handler: heif_core::VisualHandler,
    ) -> Result<u32, EncodeError> {
        if self.profile.is_some() && self.handler != handler {
            return Err(EncodeError::Invalid("profile handler change"));
        }
        let s = self.drain_tracks()?;
        s.writer
            .finish_into(
                movie,
                handler,
                SequenceDescriptions::single(&s.picture.config()),
                s.alpha
                    .as_ref()
                    .map(Track::config)
                    .as_ref()
                    .map(SequenceDescriptions::single),
                s.depth
                    .as_ref()
                    .map(Track::config)
                    .as_ref()
                    .map(SequenceDescriptions::single),
            )
            .map_err(container)
    }

    fn drain_tracks(self) -> Result<State, EncodeError> {
        if self.failed {
            return Err(EncodeError::Codec);
        }
        let mut state = self.state.ok_or(EncodeError::Invalid("empty sequence"))?;
        state.picture.drain(&state.durations, &mut state.writer)?;
        if let Some(a) = &mut state.alpha {
            a.drain(&state.durations, &mut state.writer)?;
        }
        if let Some(d) = &mut state.depth {
            d.drain(&state.durations, &mut state.writer)?;
        }
        Ok(state)
    }
}

fn container(e: ItemError) -> EncodeError {
    if e == ItemError::Limit {
        EncodeError::Limit
    } else {
        EncodeError::Packet
    }
}

fn prepare(image: &PlanarImage) -> Result<Cow<'_, [u8]>, EncodeError> {
    prepare_planar(
        &image.bytes,
        image.width,
        image.height,
        image.format,
        image.width,
        image.height,
    )
    .map_err(|e| {
        if matches!(e, PixelError::Limit) {
            EncodeError::Limit
        } else {
            EncodeError::Invalid("planar samples")
        }
    })
}

#[derive(PartialEq, Eq, Clone, Copy)]
struct Layout {
    width: u32,
    height: u32,
    format: Format,
    color: Nclx,
}

impl Layout {
    fn new(image: &PlanarImage, alpha: bool) -> Result<Self, EncodeError> {
        use EncodeError::Invalid;
        let (width, height, format) = (image.width, image.height, image.format);
        if width == 0 || height == 0 {
            return Err(Invalid("dimensions"));
        }
        if width > 65535 || height > 65535 || width * height > crate::MAX_PIXELS {
            return Err(EncodeError::Limit);
        }
        #[cfg(not(heif_av1))]
        if width < 16
            || height < 16
            || width as usize % format.chroma_divisor() != 0
            || height as usize % format.chroma_divisor_y() != 0
        {
            return Err(Invalid("HEVC sequence dimensions"));
        }
        let mut color = image.source_color;
        if alpha {
            if format.plane_count() != 1 {
                return Err(Invalid("Alpha format"));
            }
            color = Nclx {
                primaries: 2,
                transfer: 2,
                matrix: 2,
                ..color
            };
        }
        if !matches!(color.primaries, 1 | 2 | 4..=12 | 22)
            || !matches!(color.transfer, 1 | 2 | 4..=18)
            || !matches!(color.matrix, 0..=2 | 4..=14)
            || (color.matrix == 0 && format.chroma_id() != 3)
        {
            return Err(Invalid("sequence color description"));
        }
        Ok(Self {
            width,
            height,
            format,
            color,
        })
    }
}

// C mirrors are in sequence.h. No Rust callbacks or input pointers survive
// submission. Each successful new has exactly one owner and one matching close.
#[repr(C)]
struct Config {
    width: u32,
    height: u32,
    depth: u32,
    chroma: u32,
    lossless: u32,
    quality: u32,
    threads: u32,
    keyint: u32,
    primaries: u32,
    transfer: u32,
    matrix: u32,
    full_range: u32,
    timescale: u32,
    first_duration: u32,
    b_frames: u32,
    open_gop: u32,
    b_pyramid: u32,
    keyint_min: u32,
    content: u32,
    alpha: u32,
    gop: u32,
    min_q: u32,
    max_q: u32,
}

#[repr(C)]
struct Packet {
    data: *const u8,
    size: usize,
    index: i64,
    sync: u32,
}

impl Packet {
    const EMPTY: Self = Self {
        data: ptr::null(),
        size: 0,
        index: -1,
        sync: 0,
    };
}
unsafe extern "C" {
    #[cfg_attr(heif_av1, link_name = "heif_rs_aom_sequence_new")]
    #[cfg_attr(not(heif_av1), link_name = "heif_rs_x265_sequence_new")]
    fn open(config: &Config, headers: &mut Packet) -> *mut c_void;
    #[cfg_attr(heif_av1, link_name = "heif_rs_aom_sequence_push")]
    #[cfg_attr(not(heif_av1), link_name = "heif_rs_x265_sequence_push")]
    fn push(ctx: *mut c_void, pixels: *const u8, len: usize, index: i64, out: &mut Packet) -> i32;
    #[cfg_attr(heif_av1, link_name = "heif_rs_aom_sequence_close")]
    #[cfg_attr(not(heif_av1), link_name = "heif_rs_x265_sequence_close")]
    fn close(ctx: *mut c_void);
}

#[path = "encoder_choice.rs"]
mod encoder_choice;
use encoder_choice::{Encoder, EncoderSettings};
pub use encoder_choice::{
    EncoderBackend, EncoderChoice, encode_planar_with_alpha_backends, encode_planar_with_backend,
};

impl Encoder {
    /// # Safety
    /// Packet must come from this encoder's most recent call.
    unsafe fn bytes(&self, packet: &Packet) -> Result<&[u8], EncodeError> {
        if packet.data.is_null() || packet.size == 0 || packet.size > 256 << 20 {
            return Err(EncodeError::Packet);
        }
        // SAFETY: the codec guarantees contiguous, initialized storage until
        // the next mutable operation on the encoder, or its destruction.
        Ok(unsafe { std::slice::from_raw_parts(packet.data, packet.size) })
    }
}

#[derive(Clone, Copy)]
enum Role {
    Picture,
    Alpha,
    Depth,
}

struct Track {
    encoder: Encoder,
    layout: Layout,
    role: Role,
    reorder: bool,
    config: Vec<u8>,
    received: usize,
}

impl Track {
    fn new(
        layout: Layout,
        o: SequenceEncodingOptions,
        role: Role,
        first_duration: u32,
        gop: HevcGopOptions,
        profile: Option<SequenceProfile>,
        choice: EncoderSettings,
    ) -> Result<Self, EncodeError> {
        #[cfg(heif_av1)]
        let o = if let Some(p) = choice.parameters {
            SequenceEncodingOptions {
                color: EncodeMode::Lossy(p.quality()),
                threads: p.threads(),
                ..o
            }
        } else {
            o
        };
        let mode = match role {
            Role::Picture => o.color,
            Role::Alpha => o.alpha,
            Role::Depth => EncodeMode::Lossless,
        };
        let color = layout.color;
        let depth = layout.format.bit_depth();
        // libheif 1.23.7 encoder_x265.cc applies main10-intra/main12-intra
        // before nonzero distance overrides. Reuse our hvc1-safe forced IDR
        // path for the default, independently for each auxiliary bit depth.
        let keyint =
            if !cfg!(heif_av1) && profile.is_some() && depth > 8 && o.keyframe_interval == 0 {
                1
            } else {
                o.keyframe_interval
            };
        let b_frames = if keyint == 1 { 0 } else { gop.b_frames };
        let (min_q, max_q) = choice.quantizers.unwrap_or((0, 63));
        let c = Config {
            width: layout.width,
            height: layout.height,
            depth: depth.into(),
            chroma: layout.format.chroma_id().into(),
            lossless: u32::from(mode == EncodeMode::Lossless),
            quality: match mode {
                EncodeMode::Lossy(q) => q.into(),
                EncodeMode::Lossless => 100,
            },
            threads: o.threads,
            keyint,
            primaries: color.primaries.into(),
            transfer: color.transfer.into(),
            matrix: color.matrix.into(),
            full_range: color.full_range.into(),
            timescale: o.timescale,
            first_duration,
            b_frames: b_frames.into(),
            open_gop: gop.open_gop.into(),
            b_pyramid: gop.b_pyramid.into(),
            keyint_min: profile.map_or(0, |p| {
                if keyint == 1 {
                    0
                } else {
                    p.keyframe_distance_min
                }
            }),
            content: profile.map_or(SequenceContentKind::Auto, |p| p.content_kind) as u32,
            alpha: u32::from(matches!(role, Role::Alpha)),
            gop: profile.map_or(3, |p| p.gop_structure as u32),
            min_q,
            max_q,
        };
        let mut headers = Packet::EMPTY;
        let encoder = Encoder::start(&c, choice, false, &mut headers)?;
        #[cfg(heif_av1)]
        let config = Vec::new();
        #[cfg(not(heif_av1))]
        let config = mux::sequence_config(
            // SAFETY: no encoder call since open returned these parameter sets.
            unsafe { encoder.bytes(&headers)? },
            (layout.width, layout.height),
            layout.format,
        )?;
        Ok(Self {
            encoder,
            layout,
            role,
            reorder: b_frames != 0,
            config,
            received: 0,
        })
    }

    fn send(
        &mut self,
        input: Option<&[u8]>,
        durations: &[u32],
        writer: &mut SequenceWriter,
    ) -> Result<bool, EncodeError> {
        let Some(packet) = self.encoder.step(input, durations.len() - 1)? else {
            return Ok(false);
        };
        let display = usize::try_from(packet.index).map_err(|_| EncodeError::Packet)?;
        if !self.reorder && display != self.received {
            return Err(EncodeError::Packet);
        }
        let duration = *durations.get(display).ok_or(EncodeError::Packet)?;
        // SAFETY: this is the initialized output of the immediately preceding
        // push. The writer copies it before we call into the codec again.
        let bytes = unsafe { self.encoder.bytes(&packet)? };
        #[cfg(heif_av1)]
        if self.received == 0 {
            self.config = if self.encoder.backend == EncoderBackend::Aom {
                mux::sequence_config(bytes, self.layout.format)?
            } else {
                encoder_choice::av1_config(
                    bytes,
                    self.layout.width,
                    self.layout.height,
                    self.layout.format,
                )?
                .to_vec()
            };
        }
        match self.role {
            Role::Picture => writer.push_sample_at(bytes, duration, packet.sync != 0, display),
            Role::Alpha => writer.push_alpha_at(bytes, packet.sync != 0, display),
            Role::Depth => writer.push_depth_at(bytes, packet.sync != 0, display),
        }
        .map_err(container)?;
        self.received += 1;
        Ok(true)
    }

    fn drain(&mut self, durations: &[u32], writer: &mut SequenceWriter) -> Result<(), EncodeError> {
        while self.send(None, durations, writer)? {}
        if self.received != durations.len() {
            return Err(EncodeError::Packet);
        }
        Ok(())
    }

    fn config(&self) -> SequenceConfig<'_> {
        #[cfg(heif_av1)]
        return SequenceConfig::Avif(&self.config);
        #[cfg(not(heif_av1))]
        return SequenceConfig::Heic(&self.config);
    }
}

#[cfg(test)]
#[path = "sequence_encode_tests.rs"]
mod tests;
