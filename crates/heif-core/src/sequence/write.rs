// SPDX-License-Identifier: LGPL-3.0-or-later
//! Non-fragmented image sequences in decode order. Each access unit is
//! a chunk so a delayed encoder can drain independently of its companion.
mod annotations;
mod audio;
mod fragment;
mod mux;
use super::{
    Av1Entry, Error, HevcEntry, MAX_PACKET, MAX_SAMPLES, Nclx, Result, SampleEntry, SequencePlays,
};
use super::{SequenceEdit, SequenceReference};
use crate::writer::Writer;
pub use audio::{AudioDescription, AudioSample};
pub(super) use audio::{AudioPlan, rescale};
pub use mux::{MetadataSample, SequenceMuxer, VisualHandler};

/// One track’s stsd entries and one-based indices in physical sample order.
/// An empty index slice selects the sole entry for every sample.
#[derive(Clone, Copy)]
pub struct SequenceDescriptions<'a> {
    pub configs: &'a [SequenceConfig<'a>],
    pub indices: &'a [u32],
}

impl<'a> SequenceDescriptions<'a> {
    pub fn single(config: &'a SequenceConfig<'a>) -> Self {
        Self {
            configs: std::slice::from_ref(config),
            indices: &[],
        }
    }

    fn check(
        &self,
        chunks: &[Chunk],
        auxiliary: bool,
        canvas: (u16, u16),
        data: &[u8],
        in_band_avc: bool,
    ) -> Result<usize> {
        if !(1..=256).contains(&self.configs.len())
            || (self.indices.is_empty() && self.configs.len() != 1)
            || (!self.indices.is_empty() && self.indices.len() != chunks.len())
        {
            return Err(Error::Invalid("description table size"));
        }
        for (i, &n) in self.indices.iter().enumerate() {
            if !(1..=self.configs.len()).contains(&(n as usize))
                || (i > 0 && n != self.indices[i - 1] && !chunks[i].sync)
            {
                return Err(Error::Invalid("sample description index or switch"));
            }
        }
        let mut size = 0usize;
        for c in self.configs {
            size = size
                .checked_add(256 + c.check(auxiliary)?)
                .filter(|&n| n <= u32::MAX as usize)
                .ok_or(Error::Limit)?;
        }
        if self.configs.iter().any(|c| c.avc() || c.vvc()) {
            enum Entry<'a> {
                Avc(crate::AvcEntry<'a>),
                Vvc(crate::VvcEntry<'a>),
            }
            let mut entries = Vec::with_capacity(self.configs.len());
            for &config in self.configs {
                let (w, h) = config.dimensions().unwrap_or(canvas);
                let size = (w.into(), h.into());
                let entry = match config {
                    SequenceConfig::Avc(bytes) | SequenceConfig::AvcSized(bytes, ..) => {
                        let e = if in_band_avc {
                            crate::AvcEntry::parse_in_band(bytes)?
                        } else {
                            crate::AvcEntry::parse(bytes)?
                        };
                        e.check_dimensions(size)?;
                        Some(Entry::Avc(e))
                    }
                    SequenceConfig::Vvc(bytes) | SequenceConfig::VvcSized(bytes, ..) => {
                        let e = crate::VvcEntry::parse(bytes)?;
                        e.check_dimensions(size)?;
                        Some(Entry::Vvc(e))
                    }
                    _ => None,
                };
                entries.push(entry);
            }
            let mut end = 0;
            let mut field: Option<(usize, crate::avc::Picture, usize)> = None;
            for (i, chunk) in chunks.iter().enumerate() {
                let n = self.indices.get(i).copied().unwrap_or(1) as usize;
                if field.is_some_and(|(description, _, _)| description != n) {
                    return Err(Error::Invalid("AVC field description switch"));
                }
                if let Some(entry) = &entries[n - 1] {
                    let start = chunk.start as usize;
                    let packet = &data[start..start + chunk.len as usize];
                    let initial = i == 0 || self.indices.get(i - 1) != self.indices.get(i);
                    let sync = match entry {
                        Entry::Avc(e) => {
                            let picture = e.picture(packet)?;
                            let display = chunk.display as usize;
                            if let Some((_, first, rank)) = field.take() {
                                if !first.complementary(picture)
                                    || display.abs_diff(rank) != 1
                                    || chunk.sync
                                {
                                    return Err(Error::Invalid("AVC complementary field pair"));
                                }
                            } else if picture.field().is_some() {
                                field = Some((n, picture, display));
                            }
                            if chunk.sync && !picture.can_restart(initial) {
                                return Err(Error::Invalid("incomplete AVC sync sample"));
                            }
                            picture.is_idr()
                        }
                        Entry::Vvc(e) => e.is_irap(packet)?,
                    };
                    // As in checked_restart, the first IDR of each fresh AVC
                    // description can precede its own leading pictures. Never
                    // overlap a previous reorder group, even at a switch.
                    if sync
                        && (end > i
                            || (!initial
                                && matches!(entry, Entry::Avc(_))
                                && chunk.display as usize != i))
                    {
                        return Err(Error::Invalid(
                            "reordering across AVC/VVC random access point",
                        ));
                    }
                    if chunk.sync && !sync {
                        return Err(Error::Invalid("AVC/VVC sync sample"));
                    }
                }
                end = end.max(chunk.display as usize + 1);
            }
            if field.is_some() {
                return Err(Error::Invalid("missing AVC field"));
            }
        }
        if self.configs.iter().any(|c| c.uncompressed()) {
            let mut sizes = [None; 256];
            for (n, c) in self.configs.iter().enumerate() {
                if let SequenceConfig::Uncompressed(l) | SequenceConfig::UncompressedSized(l, ..) =
                    c
                {
                    let (w, h) = c.dimensions().unwrap_or(canvas);
                    sizes[n] = Some(l.packet_size(w.into(), h.into())?);
                }
            }
            for (i, chunk) in chunks.iter().enumerate() {
                let n = self.indices.get(i).copied().unwrap_or(1) as usize;
                if sizes[n - 1].is_some_and(|s| s != chunk.len as usize) {
                    return Err(Error::Invalid("uncv sample size"));
                }
            }
        }
        Ok(size)
    }
}

/// Edit list shared by all visual tracks, with an optional shortened last
/// pass (included in the finite play count). The media clock is unchanged.
#[derive(Clone, Debug)]
pub struct SequenceEditList {
    scale: u32,
    entries: Vec<SequenceEdit>,
    duration: u64,
    tail: Option<u64>,
}

impl SequenceEditList {
    /// Supply 1 to 1024 edits. The last pass length is in movie ticks.
    /// Media bounds are checked when the completed sample table is available.
    pub fn new(
        movie_timescale: u32,
        entries: &[SequenceEdit],
        last_pass: Option<u64>,
    ) -> Result<Self> {
        if movie_timescale == 0
            || !(1..=1024).contains(&entries.len())
            || entries.iter().all(|e| e.media_time.is_none())
        {
            return Err(Error::Invalid("edit list"));
        }
        let mut duration = 0u64;
        for e in entries {
            if e.duration == 0 || (e.signed_rate() < 0 && e.media_time == Some(0)) {
                return Err(Error::Invalid("edit duration or rate"));
            }
            duration = duration.checked_add(e.duration).ok_or(Error::Limit)?;
        }
        if last_pass.is_some_and(|n| n == 0 || n >= duration) {
            return Err(Error::Invalid("last pass duration"));
        }
        Ok(Self {
            scale: movie_timescale,
            entries: entries.to_vec(),
            duration,
            tail: last_pass,
        })
    }

    fn write(&self, out: &mut Writer, origin: u64, repeat: bool) -> Result<()> {
        Self::write_entries(out, &self.entries, origin, repeat)
    }

    fn write_entries(
        out: &mut Writer,
        entries: &[SequenceEdit],
        origin: u64,
        repeat: bool,
    ) -> Result<()> {
        let edts = out.start(b"edts");
        let elst = out.start(b"elst");
        let wide = entries.iter().any(|e| {
            e.duration >= u64::from(u32::MAX)
                || e.media_time
                    .is_some_and(|s| s.saturating_add(origin) > i32::MAX as u64)
        });
        words(
            out,
            &[
                (u32::from(wide) << 24) | u32::from(repeat),
                entries.len() as u32,
            ],
        );
        for e in entries {
            let start = match e.media_time {
                None => u64::MAX,
                Some(s) => s
                    .checked_add(origin)
                    .filter(|&s| s <= i64::MAX as u64)
                    .ok_or(Error::Limit)?,
            };
            ticks(out, e.duration, wide);
            ticks(out, start, wide);
            out.u32(e.rate);
        }
        out.end(elst);
        out.end(edts);
        Ok(())
    }
}

/// Composition offset format for reordered visual tracks.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CttsVersion {
    /// Unsigned offsets with a compensating media start in the edit list.
    V0,
    /// Signed offsets relative to the original decode clock.
    #[default]
    V1,
}

/// Decoder configuration record, excluding its enclosing box header.
#[derive(Clone, Copy)]
pub enum SequenceConfig<'a> {
    /// ISO 23001-17 components and layout of independent uncv samples.
    Uncompressed(&'a crate::uncompressed::Layout),
    UncompressedSized(&'a crate::uncompressed::Layout, u16, u16),
    /// JPEG 2000 j2kH payload. Each sample contains a complete codestream.
    Jpeg2000(&'a [u8]),
    Jpeg2000Sized(&'a [u8], u16, u16),
    /// JPEG header bytes stored in jpgC. Use &[] for complete JPEG packets.
    Jpeg(&'a [u8]),
    /// JPEG configuration with its own native dimensions.
    JpegSized(&'a [u8], u16, u16),
    /// AV1 low-overhead OBUs in each sample.
    Avif(&'a [u8]),
    /// vvcC FullBox payload, including version and flags.
    Vvc(&'a [u8]),
    VvcSized(&'a [u8], u16, u16),
    /// AVC configuration record. Each sample is one length-prefixed access unit.
    Avc(&'a [u8]),
    AvcSized(&'a [u8], u16, u16),
    /// Length-prefixed HEVC NALs. Parameter sets belong in this record.
    Heic(&'a [u8]),
    /// AV1 configuration with its own native dimensions.
    AvifSized(&'a [u8], u16, u16),
    /// HEVC configuration with its own native dimensions.
    HeicSized(&'a [u8], u16, u16),
}

impl SequenceConfig<'_> {
    /// Override the default track size for this description only.
    pub fn with_dimensions(self, width: u16, height: u16) -> Self {
        match self {
            Self::Uncompressed(c) | Self::UncompressedSized(c, ..) => {
                Self::UncompressedSized(c, width, height)
            }
            Self::Jpeg2000(c) | Self::Jpeg2000Sized(c, ..) => Self::Jpeg2000Sized(c, width, height),
            Self::Jpeg(c) | Self::JpegSized(c, ..) => Self::JpegSized(c, width, height),
            Self::Avif(c) | Self::AvifSized(c, ..) => Self::AvifSized(c, width, height),
            Self::Vvc(c) | Self::VvcSized(c, ..) => Self::VvcSized(c, width, height),
            Self::Avc(c) | Self::AvcSized(c, ..) => Self::AvcSized(c, width, height),
            Self::Heic(c) | Self::HeicSized(c, ..) => Self::HeicSized(c, width, height),
        }
    }
    fn uncompressed(self) -> bool {
        matches!(self, Self::Uncompressed(_) | Self::UncompressedSized(..))
    }
    fn j2k(self) -> bool {
        matches!(self, Self::Jpeg2000(_) | Self::Jpeg2000Sized(..))
    }
    fn jpeg(self) -> bool {
        matches!(self, Self::Jpeg(_) | Self::JpegSized(..))
    }
    fn vvc(self) -> bool {
        matches!(self, Self::Vvc(_) | Self::VvcSized(..))
    }
    fn avc(self) -> bool {
        matches!(self, Self::Avc(_) | Self::AvcSized(..))
    }
    fn av1(self) -> bool {
        matches!(self, Self::Avif(_) | Self::AvifSized(..))
    }
    fn dimensions(self) -> Option<(u16, u16)> {
        match self {
            Self::UncompressedSized(_, w, h)
            | Self::Jpeg2000Sized(_, w, h)
            | Self::JpegSized(_, w, h)
            | Self::AvifSized(_, w, h)
            | Self::VvcSized(_, w, h)
            | Self::AvcSized(_, w, h)
            | Self::HeicSized(_, w, h) => Some((w, h)),
            _ => None,
        }
    }

    fn brand(self) -> &'static [u8; 4] {
        match self {
            Self::Uncompressed(_) | Self::UncompressedSized(..) => b"msf1",
            Self::Jpeg2000(_) | Self::Jpeg2000Sized(..) => b"j2is",
            Self::Jpeg(_) | Self::JpegSized(..) => b"jpgs",
            Self::Avif(_) | Self::AvifSized(..) => b"avis",
            Self::Vvc(_) | Self::VvcSized(..) => b"vvis",
            Self::Avc(_) | Self::AvcSized(..) => b"avcs",
            Self::Heic(c) | Self::HeicSized(c, ..) => {
                match &crate::hevc_brand::Profile::read(c).image {
                    b"heic" => b"hevc",
                    b"heix" => b"hevx",
                    _ => b"msf1",
                }
            }
        }
    }

    fn check(self, auxiliary: bool) -> Result<usize> {
        let (kind, bytes) = match self {
            Self::Uncompressed(layout) | Self::UncompressedSized(layout, ..) => {
                if auxiliary && !layout.is_monochrome() {
                    return Err(Error::Invalid("non-monochrome auxiliary"));
                }
                return layout.check();
            }
            Self::Jpeg2000(data) | Self::Jpeg2000Sized(data, ..) => (b"j2kH", data),
            Self::Jpeg(data) | Self::JpegSized(data, ..) => (b"jpgC", data),
            Self::Avif(data) | Self::AvifSized(data, ..) => (b"av1C", data),
            Self::Vvc(data) | Self::VvcSized(data, ..) => (b"vvcC", data),
            Self::Avc(data) | Self::AvcSized(data, ..) => (b"avcC", data),
            Self::Heic(data) | Self::HeicSized(data, ..) => (b"hvcC", data),
        };
        if bytes.len() > MAX_PACKET {
            return Err(Error::Limit);
        }
        let mut config = Writer(Vec::new());
        config
            .0
            .try_reserve_exact(8 + bytes.len())
            .map_err(|_| Error::Limit)?;
        if !bytes.is_empty() || !self.jpeg() {
            config.leaf(kind, bytes);
        }
        let mono = match self {
            Self::Uncompressed(_) | Self::UncompressedSized(..) => unreachable!(),
            Self::Jpeg2000(_) | Self::Jpeg2000Sized(..) => {
                super::Jpeg2000Entry::parse_entry(*b"j2ki", &config.0)?.monochrome()
            }
            Self::Jpeg(_) | Self::JpegSized(..) => {
                super::JpegEntry::parse_entry(*b"mjpg", &config.0)?.monochrome()
            }
            Self::Avif(_) | Self::AvifSized(..) => {
                Av1Entry::parse_entry(*b"av01", &config.0)?.monochrome()
            }
            Self::Vvc(_) | Self::VvcSized(..) => {
                crate::VvcEntry::parse_entry(*b"vvc1", &config.0)?.monochrome()
            }
            Self::Avc(_) | Self::AvcSized(..) => {
                crate::AvcEntry::parse_entry(*b"avc1", &config.0)?.monochrome()
            }
            Self::Heic(_) | Self::HeicSized(..) => {
                HevcEntry::parse_entry(*b"hvc1", &config.0)?.monochrome()
            }
        };
        if auxiliary && !mono {
            return Err(Error::Invalid("non-monochrome auxiliary"));
        }
        Ok(bytes.len())
    }
}

#[derive(Clone, Copy)]
struct Chunk {
    start: u32,
    len: u32,
    display: u32,
    sync: bool,
}

/// Write a picture track and optional synchronized straight Alpha without
/// retaining uncompressed frames. Supply complete access units in decode order
/// per track. For reordered samples use [Self::push_sample_at] and [Self::push_alpha_at].
/// The caller is responsible for bitstream validity and random access flags.
pub struct SequenceWriter {
    out: Writer,
    mdat: usize,
    cover_av1: Option<bool>,
    width: u16,
    height: u16,
    scale: u32,
    plays: SequencePlays,
    edits: Option<SequenceEditList>,
    ctts: CttsVersion,
    color: Option<Nclx>,
    durations: Vec<u32>,
    non_output: Vec<usize>,
    picture: Vec<Chunk>,
    alpha: Vec<Chunk>,
    depth: Vec<Chunk>,
    premultiplied: bool,
    // Only the checked HEVC video exporter may insert parameters into IDRs.
    pub(super) in_band_hevc: bool,
    in_band_avc: bool,
}

impl SequenceWriter {
    /// Write primary AVC samples with the avc3 video sample entry. Supply
    /// a complete initial avcC record. Samples may replace its PPS IDs in
    /// stream order and repeat the SPS. A later sync sample must repeat all
    /// PPS definitions before its first slice to permit independent restart.
    pub fn set_avc_in_band(&mut self, enabled: bool) {
        self.in_band_avc = enabled;
    }

    /// Set a distinct movie clock, playback edits and optional partial last pass.
    pub fn set_edits(&mut self, edits: SequenceEditList) {
        self.edits = Some(edits);
    }

    /// By default movie and tracks share one clock. Finite counts include the first pass.
    pub fn new(
        width: u16,
        height: u16,
        timescale: u32,
        plays: SequencePlays,
        color: Nclx,
    ) -> Result<Self> {
        Self::with_optional_color(width, height, timescale, plays, Some(color))
    }

    /// Like [Self::new], preserving absent track color information during
    /// remuxing. Pass `None` to leave color signalling to the coded stream.
    pub fn with_optional_color(
        width: u16,
        height: u16,
        timescale: u32,
        plays: SequencePlays,
        color: Option<Nclx>,
    ) -> Result<Self> {
        if width == 0 || height == 0 || timescale == 0 || plays == SequencePlays::Finite(0) {
            return Err(Error::Invalid("sequence dimensions or clock"));
        }
        // The first packet may be needed to derive the brand. Reserve both
        // brand slots now so all offsets remain absolute through finish().
        let mut out = Writer(Vec::new());
        out.leaf(b"ftyp", b"    \0\0\0\0msf1isom    ");
        let mdat = out.start(b"mdat");
        Ok(Self {
            out,
            mdat,
            cover_av1: None,
            width,
            height,
            scale: timescale,
            plays,
            edits: None,
            ctts: CttsVersion::default(),
            color,
            durations: Vec::new(),
            non_output: Vec::new(),
            picture: Vec::new(),
            alpha: Vec::new(),
            depth: Vec::new(),
            premultiplied: false,
            in_band_hevc: false,
            in_band_avc: false,
        })
    }

    /// Select the offset format for both tracks. Applied at finish. A track
    /// without reordered samples omits `ctts` in either mode.
    pub fn set_ctts_version(&mut self, version: CttsVersion) {
        self.ctts = version;
    }

    /// Add a still or a same-codec collection before the first sample on any
    /// track. Accepts this crate’s coded, transparent or derived stills with
    /// the same codec. Its dimensions and bit depth can differ from the movie.
    pub fn set_cover(&mut self, file: &[u8]) -> Result<()> {
        self.set_prepared_cover(crate::SequenceCover::parse(file)?)
    }

    /// Attach a previously checked still without another data copy.
    pub fn set_prepared_cover(&mut self, cover: crate::SequenceCover) -> Result<()> {
        if self.cover_av1.is_some()
            || !self.picture.is_empty()
            || !self.alpha.is_empty()
            || !self.depth.is_empty()
        {
            return Err(Error::Invalid("cover must precede samples"));
        }
        self.out = Writer(cover.bytes);
        self.mdat = cover.mdat;
        self.cover_av1 = Some(cover.av1);
        Ok(())
    }

    /// Append one picture without reordering. Durations are positive media ticks.
    pub fn push_sample(&mut self, bytes: &[u8], duration: u32, sync: bool) -> Result<()> {
        self.push_sample_at(bytes, duration, sync, self.picture.len())
    }

    /// Append the next coded picture, specifying its zero-based display index
    /// and its own display duration. Indices on
    /// each track must form a permutation of 0..frame_count.
    pub fn push_sample_at(
        &mut self,
        bytes: &[u8],
        duration: u32,
        sync: bool,
        display: usize,
    ) -> Result<()> {
        if duration == 0 {
            return Err(Error::Invalid("zero sample duration"));
        }
        if display >= MAX_SAMPLES {
            return Err(Error::Limit);
        }
        if self.durations.get(display).is_some_and(|&v| v != 0) {
            return Err(Error::Invalid("duplicate display index"));
        }
        let needed = (display + 1).saturating_sub(self.durations.len());
        self.durations
            .try_reserve(needed)
            .map_err(|_| Error::Limit)?;
        append(&mut self.out, &mut self.picture, bytes, sync, display)?;
        if needed != 0 {
            self.durations.resize(display + 1, 0);
        }
        self.durations[display] = duration;
        Ok(())
    }

    /// Append an HEVC decode-only picture. It consumes one physical slot
    /// and decode time, but contributes neither a frame nor display time.
    /// Reserve that same slot in every auxiliary track and in display indices.
    /// Requires signed ctts v1 and at least one visible HEVC picture.
    pub fn push_non_output_sample(
        &mut self,
        bytes: &[u8],
        decode_duration: u32,
        sync: bool,
    ) -> Result<()> {
        let slot = self.picture.len();
        self.non_output.try_reserve(1).map_err(|_| Error::Limit)?;
        self.push_sample(bytes, decode_duration, sync)?;
        self.non_output.push(slot);
        Ok(())
    }

    /// Append coverage for the next picture in order. It inherits the picture's
    /// timing. Either track may arrive first, but their counts must agree.
    pub fn push_alpha(&mut self, bytes: &[u8], sync: bool) -> Result<()> {
        self.push_alpha_at(bytes, sync, self.alpha.len())
    }

    /// Append the next coded Alpha sample. Its display index selects the
    /// corresponding picture's display interval, independent of decode order.
    pub fn push_alpha_at(&mut self, bytes: &[u8], sync: bool, display: usize) -> Result<()> {
        append(&mut self.out, &mut self.alpha, bytes, sync, display)
    }

    /// Associate the picture with its Alpha track using a `prem` reference.
    /// Samples must already be premultiplied. No arithmetic is performed.
    pub fn set_premultiplied(&mut self, value: bool) {
        self.premultiplied = value;
    }

    /// Append an aligned monochrome depth sample in display order.
    pub fn push_depth(&mut self, bytes: &[u8], sync: bool) -> Result<()> {
        self.push_depth_at(bytes, sync, self.depth.len())
    }

    /// Append depth in decode order, using the picture's display time grid.
    pub fn push_depth_at(&mut self, bytes: &[u8], sync: bool, display: usize) -> Result<()> {
        append(&mut self.out, &mut self.depth, bytes, sync, display)
    }

    /// Finalize a single mdat and its movie index. The output is bounded by
    /// 32-bit chunk offsets. Long clocks use version 1 duration fields.
    pub fn finish(
        self,
        picture: SequenceConfig<'_>,
        alpha: Option<SequenceConfig<'_>>,
    ) -> Result<Vec<u8>> {
        self.finish_with_depth(picture, alpha, None)
    }

    /// Finish a movie with optional independent monochrome Alpha and depth tracks.
    pub fn finish_with_depth(
        self,
        picture: SequenceConfig<'_>,
        alpha: Option<SequenceConfig<'_>>,
        depth: Option<SequenceConfig<'_>>,
    ) -> Result<Vec<u8>> {
        self.finish_with_descriptions(
            SequenceDescriptions::single(&picture),
            alpha.as_ref().map(SequenceDescriptions::single),
            depth.as_ref().map(SequenceDescriptions::single),
        )
    }

    /// Finish with independent per-track sample descriptions. Switch only
    /// at independent samples without cross-boundary composition references.
    pub fn finish_with_descriptions(
        self,
        pictures: SequenceDescriptions<'_>,
        alpha: Option<SequenceDescriptions<'_>>,
        depth: Option<SequenceDescriptions<'_>>,
    ) -> Result<Vec<u8>> {
        self.finish_with_handler(VisualHandler::Picture, pictures, alpha, depth)
    }

    /// Finish a standalone picture or video track and its auxiliaries.
    pub fn finish_with_handler(
        self,
        handler: VisualHandler,
        pictures: SequenceDescriptions<'_>,
        alpha: Option<SequenceDescriptions<'_>>,
        depth: Option<SequenceDescriptions<'_>>,
    ) -> Result<Vec<u8>> {
        let mut mux = SequenceMuxer::new(self.edits.as_ref().map_or(self.scale, |e| e.scale))?;
        self.finish_into(&mut mux, handler, pictures, alpha, depth)?;
        mux.finish()
    }

    /// Append this group to a movie. Returns the main track ID. Alpha
    /// and depth, when present, receive the immediately following IDs.
    pub fn finish_into(
        mut self,
        mux: &mut SequenceMuxer,
        handler: VisualHandler,
        pictures: SequenceDescriptions<'_>,
        alpha: Option<SequenceDescriptions<'_>>,
        depth: Option<SequenceDescriptions<'_>>,
    ) -> Result<u32> {
        let id = mux.next(1 + usize::from(alpha.is_some()) + usize::from(depth.is_some()))?;
        if self.edits.as_ref().is_some_and(|e| e.scale != mux.scale) {
            return Err(Error::Invalid("edit list movie timescale"));
        }
        let picture = *pictures
            .configs
            .first()
            .ok_or(Error::Invalid("empty descriptions"))?;
        if self.picture.is_empty()
            || self.premultiplied && alpha.is_none()
            || depth.is_some() != !self.depth.is_empty()
            || (depth.is_some() && self.picture.len() != self.depth.len())
            || self.picture.len() != self.durations.len()
            || alpha.is_some() != !self.alpha.is_empty()
            || (alpha.is_some() && self.picture.len() != self.alpha.len())
        {
            return Err(Error::Invalid("sequence track counts"));
        }
        if self.cover_av1.is_some_and(|av1| {
            picture.uncompressed()
                || picture.jpeg()
                || picture.j2k()
                || picture.vvc()
                || picture.avc()
                || av1 != picture.av1()
        }) {
            return Err(Error::Invalid("cover codec"));
        }
        let av1 = picture.av1();
        if self.in_band_avc
            && (!matches!(handler, VisualHandler::Video)
                || !pictures.configs.iter().any(|c| c.avc()))
        {
            return Err(Error::Invalid("avc3 needs AVC video"));
        }
        let mut config_bytes = pictures.check(
            &self.picture,
            false,
            (self.width, self.height),
            &self.out.0,
            self.in_band_avc,
        )?;
        let mut custom = self.edits.is_some() || pictures.configs.len() > 1;
        for (table, chunks) in [(alpha, &self.alpha), (depth, &self.depth)] {
            if let Some(t) = table {
                custom |= t.configs.len() > 1;
                config_bytes = config_bytes
                    .checked_add(t.check(
                        chunks,
                        true,
                        (self.width, self.height),
                        &self.out.0,
                        false,
                    )?)
                    .ok_or(Error::Limit)?;
            }
        }
        let mut media: u64 = self.durations.iter().map(|&d| u64::from(d)).sum();
        for &i in &self.non_output {
            media -= u64::from(self.durations[i]);
        }
        if media == 0 {
            return Err(Error::Invalid("no visible pictures"));
        }
        let (pass, tail) = match self.edits.as_ref() {
            Some(e) => (e.duration, e.tail),
            None => (mux.movie_ticks(media, self.scale)?, None),
        };
        let length = match self.plays {
            SequencePlays::Finite(n) => pass
                .checked_mul(n - 1)
                .and_then(|d| d.checked_add(tail.unwrap_or(pass)))
                .filter(|&d| d != u64::MAX)
                .ok_or(Error::Limit)?,
            SequencePlays::Infinite if tail.is_none() => u64::MAX,
            _ => return Err(Error::Invalid("partial infinite loop")),
        };
        let tables = [Some(pictures), alpha, depth].into_iter().flatten();
        // INT_MIN applies only to the marked physical slots. Other runs
        // may switch to an unrelated codec at their own sync boundaries.
        for table in tables.clone() {
            for &slot in &self.non_output {
                let index = table.indices.get(slot).copied().unwrap_or(1) as usize - 1;
                let config = table.configs[index];
                if self.ctts != CttsVersion::V1
                    || config.av1()
                    || config.vvc()
                    || config.avc()
                    || config.jpeg()
                    || config.j2k()
                    || config.uncompressed()
                {
                    return Err(Error::Unsupported("non-output requires HEVC ctts v1"));
                }
            }
        }
        let configs = tables.flat_map(|t| t.configs);
        for c in configs.clone() {
            if let Some((w, h)) = c.dimensions() {
                if w == 0 || h == 0 || w > self.width || h > self.height {
                    return Err(Error::Invalid("sample dimensions"));
                }
                custom = true;
            }
        }
        let mixed = configs.clone().any(|c| {
            c.av1() != av1
                || c.vvc() != picture.vvc()
                || c.avc() != picture.avc()
                || c.jpeg() != picture.jpeg()
                || c.j2k() != picture.j2k()
        }) || mux.brand.is_some_and(|b| {
            &b == b"msf1"
                || (&b == b"avis") != av1
                || (&b == b"vvis") != picture.vvc()
                || (&b == b"avcs") != picture.avc()
                || (&b == b"jpgs") != picture.jpeg()
                || (&b == b"j2is") != picture.j2k()
        });
        let brand = if mixed || configs.clone().any(|c| c.brand() == b"msf1") {
            custom = true;
            *b"msf1"
        } else if configs.clone().any(|c| c.brand() == b"hevx") || mux.brand == Some(*b"hevx") {
            *b"hevx"
        } else {
            *picture.brand()
        };
        let bound = config_bytes
            .checked_add(
                4096 + 40 * (self.picture.len() + self.alpha.len() + self.depth.len())
                    + self.edits.as_ref().map_or(0, |e| 60 * e.entries.len()),
            )
            .ok_or(Error::Limit)?;
        let source = self.mdat + 8;
        let origin = mux.data.as_ref().map_or(source, |(out, _)| out.0.len());
        let payload = self.out.0.len() - source;
        if payload > u32::MAX as usize - origin || bound > u32::MAX as usize - origin - payload {
            return Err(Error::Limit);
        }
        if mux.data.is_some() {
            if self.cover_av1.is_some() {
                return Err(Error::Invalid("only the first track can supply a cover"));
            }
            for c in self
                .picture
                .iter_mut()
                .chain(&mut self.alpha)
                .chain(&mut self.depth)
            {
                c.start = (origin + (c.start as usize - source)) as u32;
            }
        }
        let info = Movie {
            in_band_hevc: self.in_band_hevc,
            in_band_avc: self.in_band_avc,
            width: self.width,
            height: self.height,
            scale: self.scale,
            media,
            length,
            pass,
            ctts: self.ctts,
            color: self.color,
            durations: &self.durations,
            non_output: &self.non_output,
            edits: self.edits.as_ref(),
            repeat: length != pass,
            handler,
            master: id,
        };
        let mut group = vec![info.track(
            id,
            pictures,
            &self.picture,
            Role::Picture(self.premultiplied),
        )?];
        if let Some(config) = alpha {
            group.push(info.track(id + 1, config, &self.alpha, Role::Alpha)?);
        }
        if let Some(config) = depth {
            group.push(info.track(id + group.len() as u32, config, &self.depth, Role::Depth)?);
        }
        // Commit after checking all tracks so a failed addition consumes no IDs.
        if let Some((out, _)) = &mut mux.data {
            out.0.try_reserve(payload).map_err(|_| Error::Limit)?;
            out.0.extend_from_slice(&self.out.0[source..]);
        } else {
            mux.data = Some((self.out, self.mdat));
        }
        mux.brand = Some(brand);
        mux.validate |= custom || id != 1;
        mux.tracks.extend(group);
        Ok(id)
    }
}

fn append(
    out: &mut Writer,
    chunks: &mut Vec<Chunk>,
    bytes: &[u8],
    sync: bool,
    display: usize,
) -> Result<()> {
    if bytes.is_empty() || (chunks.is_empty() && !sync) {
        return Err(Error::Invalid("sequence sample"));
    }
    if chunks.len() >= MAX_SAMPLES
        || display >= MAX_SAMPLES
        || bytes.len() > MAX_PACKET
        || bytes.len() > u32::MAX as usize - out.0.len()
    {
        return Err(Error::Limit);
    }
    chunks.try_reserve(1).map_err(|_| Error::Limit)?;
    out.0.try_reserve(bytes.len()).map_err(|_| Error::Limit)?;
    chunks.push(Chunk {
        start: out.0.len() as u32,
        len: bytes.len() as u32,
        display: display as u32,
        sync,
    });
    out.0.extend_from_slice(bytes);
    Ok(())
}

fn words(out: &mut Writer, values: &[u32]) {
    for &v in values {
        out.u32(v);
    }
}

fn matrix(out: &mut Writer) {
    words(out, &[65536, 0, 0, 0, 65536, 0, 0, 0, 1 << 30]);
}

fn ticks(out: &mut Writer, value: u64, wide: bool) {
    if wide {
        out.u32((value >> 32) as u32);
    }
    out.u32(value as u32);
}

// mvhd and mdhd have a timescale, tkhd has a track ID and reserved field.
// Never encode a finite duration using the all-ones indefinite sentinel.
fn clock(out: &mut Writer, track: Option<u32>, scale: u32, length: u64) {
    let wide = length >= u64::from(u32::MAX) && length != u64::MAX;
    out.u32((u32::from(wide) << 24) | if track.is_some() { 7 } else { 0 });
    ticks(out, 0, wide);
    ticks(out, 0, wide);
    if let Some(id) = track {
        words(out, &[id, 0]);
    } else {
        out.u32(scale);
    }
    ticks(out, length, wide);
}

struct Movie<'a> {
    in_band_hevc: bool,
    in_band_avc: bool,
    master: u32,
    handler: VisualHandler,
    pass: u64,
    width: u16,
    height: u16,
    scale: u32,
    media: u64,
    length: u64,
    ctts: CttsVersion,
    color: Option<Nclx>,
    durations: &'a [u32],
    non_output: &'a [usize],
    edits: Option<&'a SequenceEditList>,
    repeat: bool,
}

#[derive(Clone, Copy)]
enum Role {
    Picture(bool),
    Alpha,
    Depth,
}

impl Movie<'_> {
    fn track(
        &self,
        id: u32,
        table: SequenceDescriptions<'_>,
        chunks: &[Chunk],
        role: Role,
    ) -> Result<mux::Track> {
        let (start, offsets) =
            composition_offsets(self.durations, chunks, self.ctts, self.non_output)?;
        let mut header = mux::header(id, self.length, self.width, self.height);
        let out = &mut header;
        let repeat = self.repeat;
        if let Some(edits) = self.edits {
            edits.write(out, start, repeat)?;
        } else if repeat || start != 0 {
            let edts = out.start(b"edts");
            let elst = out.start(b"elst");
            // Segment duration is unsigned, media_time is signed.
            let wide = self.pass >= u64::from(u32::MAX) || start > i32::MAX as u64;
            words(out, &[(u32::from(wide) << 24) | u32::from(repeat), 1]);
            ticks(out, self.pass, wide);
            ticks(out, start, wide);
            out.u32(65536);
            out.end(elst);
            out.end(edts);
        }
        let refs = match role {
            Role::Picture(false) => vec![],
            Role::Picture(true) => vec![SequenceReference {
                kind: *b"prem",
                target: self.master + 1,
            }],
            _ => vec![SequenceReference {
                kind: *b"auxl",
                target: self.master,
            }],
        };
        let handler = match role {
            Role::Picture(_) if self.handler == VisualHandler::Video => b"vide",
            Role::Picture(_) => b"pict",
            _ => b"auxv",
        };
        let mut media = Writer(Vec::new());
        let out = &mut media;
        let close = mux::media_header(out, handler, self.scale, self.media);
        let stsd = out.start(b"stsd");
        words(out, &[0, table.configs.len() as u32]);
        for config in table.configs {
            self.description(out, *config, role);
        }
        out.end(stsd);
        timing_runs(out, b"stts", 0, self.durations);
        if !offsets.is_empty() {
            timing_runs(
                out,
                b"ctts",
                u32::from(self.ctts == CttsVersion::V1),
                &offsets,
            );
        }
        let stco = sample_tables(out, chunks, table.indices);
        for pos in close {
            out.end(pos);
        }
        Ok(mux::Track {
            close,
            stco,
            annotations: None,
            is_depth: matches!(role, Role::Depth),
            calibration_for: None,
            length: self.length,
            header,
            media,
            refs,
        })
    }

    fn description(&self, out: &mut Writer, config: SequenceConfig<'_>, role: Role) {
        let (kind, record, bytes) = match config {
            SequenceConfig::Uncompressed(_) | SequenceConfig::UncompressedSized(..) => {
                (b"uncv", b"uncC", &[][..])
            }
            SequenceConfig::Jpeg2000(c) | SequenceConfig::Jpeg2000Sized(c, ..) => {
                (b"j2ki", b"j2kH", c)
            }
            SequenceConfig::Jpeg(c) | SequenceConfig::JpegSized(c, ..) => (b"mjpg", b"jpgC", c),
            SequenceConfig::Avif(c) | SequenceConfig::AvifSized(c, ..) => (b"av01", b"av1C", c),
            SequenceConfig::Vvc(c) | SequenceConfig::VvcSized(c, ..) => (b"vvc1", b"vvcC", c),
            SequenceConfig::Avc(c) | SequenceConfig::AvcSized(c, ..) => (b"avc1", b"avcC", c),
            SequenceConfig::Heic(c) | SequenceConfig::HeicSized(c, ..) => (b"hvc1", b"hvcC", c),
        };
        let kind = if self.in_band_hevc && matches!(role, Role::Picture(_)) {
            b"hev1"
        } else if self.in_band_avc && config.avc() && matches!(role, Role::Picture(_)) {
            b"avc3"
        } else {
            kind
        };
        let entry = out.start(kind);
        words(out, &[0, 1, 0, 0, 0, 0]);
        let (width, height) = config.dimensions().unwrap_or((self.width, self.height));
        out.u16(width);
        out.u16(height);
        words(out, &[72 << 16, 72 << 16, 0]);
        out.u16(1);
        out.0.extend_from_slice(&[0; 32]);
        out.u16(24);
        out.u16(u16::MAX);
        if let SequenceConfig::Uncompressed(layout)
        | SequenceConfig::UncompressedSized(layout, ..) = config
        {
            layout.write_properties(out)
        } else if !config.jpeg() || !bytes.is_empty() {
            out.leaf(record, bytes);
        }
        if config.jpeg() || config.j2k() || config.uncompressed() {
            // CodingConstraintsBox v0. As in libheif's JPEG encoder, all
            // reference pictures intra, no intra prediction or references.
            out.leaf(b"ccst", &[0, 0, 0, 0, 0x80, 0, 0, 0]);
        }
        if matches!(role, Role::Depth) {
            out.leaf(
                b"auxi",
                b"\0\0\0\0urn:mpeg:mpegB:cicp:systems:auxiliary:depth\0",
            );
        } else if matches!(role, Role::Alpha) {
            out.leaf(
                b"auxi",
                b"\0\0\0\0urn:mpeg:mpegB:cicp:systems:auxiliary:alpha\0",
            );
        } else if let Some(color) = self.color {
            let colr = out.start(b"colr");
            out.0.extend_from_slice(b"nclx");
            out.u16(color.primaries);
            out.u16(color.transfer);
            out.u16(color.matrix);
            out.0.push(u8::from(color.full_range) << 7);
            out.end(colr);
        }
        out.end(entry);
    }
}

fn timing_runs(out: &mut Writer, kind: &[u8; 4], version: u32, values: &[u32]) {
    timing_by(out, kind, version, values, |v| *v);
}

fn timing_by<T>(
    out: &mut Writer,
    kind: &[u8; 4],
    version: u32,
    values: &[T],
    value: impl Fn(&T) -> u32,
) {
    let start = out.start(kind);
    words(out, &[version << 24, 0]);
    let mut runs = 0;
    for run in values.chunk_by(|a, b| value(a) == value(b)) {
        words(out, &[run.len() as u32, value(&run[0])]);
        runs += 1;
    }
    out.patch(start + 12, runs);
    out.end(start);
}

// Decode slots use the input time grid on each track. The encoder can
// return different permutations for colour and coverage, so derive the
// minimum unsigned shift independently and undo it with that track's elst.
fn composition_offsets(
    durations: &[u32],
    chunks: &[Chunk],
    version: CttsVersion,
    non_output: &[usize],
) -> Result<(u64, Vec<u32>)> {
    if non_output.is_empty()
        && chunks
            .iter()
            .enumerate()
            .all(|(i, c)| i == c.display as usize)
    {
        return Ok((0, Vec::new()));
    }
    let mut times = Vec::new();
    let mut offsets = Vec::new();
    times
        .try_reserve_exact(chunks.len())
        .map_err(|_| Error::Limit)?;
    offsets
        .try_reserve_exact(chunks.len())
        .map_err(|_| Error::Limit)?;
    // MAX_SAMPLES * u32::MAX fits in i64. Use -1 to mark consumed indices.
    let mut end = 0i64;
    let mut markers = non_output.iter().copied().peekable();
    let mut origin = 0;
    for (i, &duration) in durations.iter().enumerate() {
        if markers.next_if_eq(&i).is_some() {
            if chunks[i].display as usize != i {
                return Err(Error::Invalid("unaligned non-output slot"));
            }
            if end == 0 {
                origin += i64::from(duration);
            }
            times.push(-2);
        } else {
            times.push(end + origin);
            end += i64::from(duration);
        }
    }
    let invalid = Error::Invalid("display index permutation");
    let mut shift = 0;
    if version == CttsVersion::V0 {
        for (chunk, &dts) in chunks.iter().zip(&times) {
            let pts = times.get(chunk.display as usize).ok_or(invalid)?;
            shift = shift.max(dts - pts);
        }
    }
    let mut dts = 0i64;
    for (chunk, &duration) in chunks.iter().zip(durations) {
        let slot = times.get_mut(chunk.display as usize).ok_or(invalid)?;
        let pts = std::mem::replace(slot, -1);
        if pts == -2 {
            offsets.push(i32::MIN as u32);
            dts += i64::from(duration);
            continue;
        }
        if pts < 0 {
            return Err(invalid);
        }
        let delta = pts - dts + shift;
        offsets.push(match version {
            CttsVersion::V0 => u32::try_from(delta).map_err(|_| Error::Limit)?,
            CttsVersion::V1 => {
                // HEVC reserves INT_MIN for non-output pictures only in v1.
                let offset = i32::try_from(delta).map_err(|_| Error::Limit)?;
                if offset == i32::MIN {
                    return Err(Error::Limit);
                }
                offset as u32
            }
        });
        dts += i64::from(duration);
    }
    Ok(((shift + origin) as u64, offsets))
}

fn sample_tables(out: &mut Writer, chunks: &[Chunk], indices: &[u32]) -> usize {
    tables_by(out, chunks.iter().copied(), indices)
}

// The caller can synthesize chunk offsets as it walks borrowed packets.
// Avoid a second, full-duration vector of offsets and sync flags.
fn tables_by(
    out: &mut Writer,
    chunks: impl ExactSizeIterator<Item = Chunk> + Clone,
    indices: &[u32],
) -> usize {
    let n = chunks.len() as u32;
    let stsc = out.start(b"stsc");
    if indices.is_empty() {
        words(out, &[0, 1, 1, 1, 1]);
    } else {
        words(out, &[0, 0]);
        let mut runs = 0;
        for (i, &n) in indices.iter().enumerate() {
            if i == 0 || indices[i - 1] != n {
                words(out, &[i as u32 + 1, 1, n]);
                runs += 1;
            }
        }
        out.patch(stsc + 12, runs);
    }
    out.end(stsc);
    let stsz = out.start(b"stsz");
    words(out, &[0, 0, n]);
    for chunk in chunks.clone() {
        out.u32(chunk.len);
    }
    out.end(stsz);
    let stco = out.start(b"stco");
    words(out, &[0, n]);
    for chunk in chunks.clone() {
        out.u32(chunk.start);
    }
    out.end(stco);
    let count = chunks.clone().filter(|c| c.sync).count();
    if count != chunks.len() {
        let stss = out.start(b"stss");
        words(out, &[0, count as u32]);
        for (i, chunk) in chunks.enumerate() {
            if chunk.sync {
                out.u32(i as u32 + 1);
            }
        }
        out.end(stss);
    }
    stco
}
