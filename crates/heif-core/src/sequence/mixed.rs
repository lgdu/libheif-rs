// SPDX-License-Identifier: LGPL-3.0-or-later
//! A codec-neutral timeline with typed, independently decodable runs.
use super::{
    Av1Entry, AvifTrack, Description, Error, HeicTrack, HevcEntry, Result, SampleEntry,
    SequenceMovie, SequencePlays, VisualTrack, edits::Presentation, tracks,
};

/// A JPEG 2000 visual sample entry. SIZ and COD are sample-local.
#[derive(Clone, Copy, Debug)]
pub struct Jpeg2000Entry<'a> {
    pub header: &'a [u8],
    components: u8,
}

impl<'a> SampleEntry<'a> for Jpeg2000Entry<'a> {
    fn parse_entry(kind: [u8; 4], boxes: &'a [u8]) -> Result<Self> {
        if &kind != b"j2ki" {
            return Err(Error::Unsupported("JPEG 2000 sample entry"));
        }
        let header = super::required(boxes, b"j2kH")?;
        Ok(Self {
            header,
            components: crate::jpeg2000::components(header)?,
        })
    }
    fn monochrome(&self) -> bool {
        self.components == 1
    }
}

pub type Jpeg2000Track<'a> = VisualTrack<'a, Jpeg2000Entry<'a>>;

impl<'a> Jpeg2000Track<'a> {
    pub fn parse(file: &'a [u8]) -> Result<Self> {
        tracks::select(&SequenceMovie::parse(file)?, None)
    }
    pub fn parse_track(file: &'a [u8], id: u32) -> Result<Self> {
        SequenceMovie::parse(file)?.jpeg2000_track(id)
    }
}

/// A Motion JPEG visual sample entry. The optional prefix is local to
/// this description. An empty slice denotes complete JPEG packets.
#[derive(Clone, Copy, Debug)]
pub struct JpegEntry<'a> {
    pub jpeg_config: &'a [u8],
}

impl<'a> SampleEntry<'a> for JpegEntry<'a> {
    fn parse_entry(kind: [u8; 4], boxes: &'a [u8]) -> Result<Self> {
        if &kind != b"mjpg" {
            return Err(Error::Unsupported("JPEG sample entry"));
        }
        let prefix = super::optional(boxes, b"jpgC")?;
        if prefix == Some(&[][..]) {
            return Err(Error::Invalid("empty jpgC"));
        }
        let jpeg_config = prefix.unwrap_or_default();
        if jpeg_config.len() > super::MAX_PACKET {
            return Err(Error::Limit);
        }
        Ok(Self { jpeg_config })
    }
    // No guaranteed monochrome declaration in an mjpg entry. Do not infer
    // an Alpha or depth track from the first sample.
    fn monochrome(&self) -> bool {
        false
    }
}

/// One enabled pict or vide track containing only mjpg descriptions.
pub type JpegTrack<'a> = VisualTrack<'a, JpegEntry<'a>>;

impl<'a> JpegTrack<'a> {
    pub fn parse(file: &'a [u8]) -> Result<Self> {
        tracks::select(&SequenceMovie::parse(file)?, None)
    }
    pub fn parse_track(file: &'a [u8], id: u32) -> Result<Self> {
        SequenceMovie::parse(file)?.jpeg_track(id)
    }
}

/// Uncompressed visual sample description. Each description owns its layout.
#[derive(Clone, Debug)]
pub struct UncompressedEntry {
    pub layout: crate::uncompressed::Layout,
}
impl<'a> SampleEntry<'a> for UncompressedEntry {
    fn parse_entry(kind: [u8; 4], boxes: &'a [u8]) -> Result<Self> {
        if &kind != b"uncv" {
            return Err(Error::Unsupported("uncompressed sample entry"));
        }
        for name in [b"cmpC", b"icef", b"splz", b"sbpm", b"snuc", b"cloc"] {
            if super::optional(boxes, name)?.is_some() {
                return Err(Error::Unsupported("extended uncv layout"));
            }
        }
        let layout = crate::uncompressed::Layout::parse_properties(
            super::optional(boxes, b"cmpd")?,
            super::required(boxes, b"uncC")?,
            super::optional(boxes, b"cpat")?,
        )?;
        Ok(Self { layout })
    }
    fn monochrome(&self) -> bool {
        self.layout.is_monochrome()
    }
}
pub type UncompressedTrack<'a> = VisualTrack<'a, UncompressedEntry>;
impl<'a> UncompressedTrack<'a> {
    pub fn parse(file: &'a [u8]) -> Result<Self> {
        tracks::select(&SequenceMovie::parse(file)?, None)
    }
    pub fn parse_track(file: &'a [u8], id: u32) -> Result<Self> {
        SequenceMovie::parse(file)?.uncompressed_track(id)
    }
    /// Decode a physical sample. Edits are resolved separately by frame_timing.
    pub fn decode_sample(&self, index: usize) -> Result<crate::uncompressed::Image> {
        let entry = self
            .sample_entry(index)
            .ok_or(Error::Invalid("uncv sample"))?;
        let (w, h) = self
            .sample_dimensions(index)
            .ok_or(Error::Invalid("uncv dimensions"))?;
        let edge = if h % 2 != 0
            && entry.layout.sampling == crate::uncompressed::Sampling::Yuv420
            && self.samples[index].bytes.len() < entry.layout.packet_size(w, h)?
        {
            crate::uncompressed::ChromaEdge::FloorRows
        } else {
            crate::uncompressed::ChromaEdge::Complete
        };
        self.decode_sample_with_edges(index, edge)
    }
    pub fn decode_sample_with_edges(
        &self,
        index: usize,
        edge: crate::uncompressed::ChromaEdge,
    ) -> Result<crate::uncompressed::Image> {
        let entry = self
            .sample_entry(index)
            .ok_or(Error::Invalid("uncv sample"))?;
        let (w, h) = self
            .sample_dimensions(index)
            .ok_or(Error::Invalid("uncv dimensions"))?;
        let mut frame = entry
            .layout
            .decode_with_edges(w, h, self.samples[index].bytes, edge)?;
        frame.color = self.sample_color(index);
        Ok(frame)
    }
    pub fn decode_frame(&self, pass: u64, index: usize) -> Result<crate::uncompressed::Image> {
        let f = self
            .pass_frame_timing(pass, index)
            .ok_or(Error::Invalid("uncv frame"))?;
        self.decode_sample(f.sample_index)
    }
}

/// One visual description in a track that may switch codecs.
#[derive(Debug)]
pub enum VisualEntry<'a> {
    Av1(Av1Entry<'a>),
    Vvc(crate::VvcEntry<'a>),
    Avc(crate::AvcEntry<'a>),
    Hevc(HevcEntry<'a>),
    Jpeg2000(Jpeg2000Entry<'a>),
    Jpeg(JpegEntry<'a>),
    Uncompressed(UncompressedEntry),
}

impl<'a> SampleEntry<'a> for VisualEntry<'a> {
    fn parse_entry(kind: [u8; 4], boxes: &'a [u8]) -> Result<Self> {
        match &kind {
            b"uncv" => UncompressedEntry::parse_entry(kind, boxes).map(Self::Uncompressed),
            b"j2ki" => Jpeg2000Entry::parse_entry(kind, boxes).map(Self::Jpeg2000),
            b"mjpg" => JpegEntry::parse_entry(kind, boxes).map(Self::Jpeg),
            b"av01" => Av1Entry::parse_entry(kind, boxes).map(Self::Av1),
            b"vvc1" => crate::VvcEntry::parse_entry(kind, boxes).map(Self::Vvc),
            b"avc1" | b"avc3" => crate::AvcEntry::parse_entry(kind, boxes).map(Self::Avc),
            b"hvc1" | b"hev1" => HevcEntry::parse_entry(kind, boxes).map(Self::Hevc),
            _ => Err(Error::Unsupported("visual sample description")),
        }
    }
    fn parse_plugin_entry(kind: [u8; 4], boxes: &'a [u8]) -> Result<Self> {
        if &kind == b"hvc1" {
            HevcEntry::parse_plugin_entry(kind, boxes).map(Self::Hevc)
        } else {
            Self::parse_entry(kind, boxes)
        }
    }

    fn avc(&self) -> Option<&crate::AvcEntry<'a>> {
        match self {
            Self::Avc(e) => Some(e),
            _ => None,
        }
    }

    fn hevc(&self) -> Option<&HevcEntry<'a>> {
        if let Self::Hevc(e) = self {
            Some(e)
        } else {
            None
        }
    }

    fn from_hevc(entry: HevcEntry<'a>) -> Result<Self> {
        Ok(Self::Hevc(entry))
    }

    fn check_dimensions(&self, size: (u32, u32)) -> Result<()> {
        match self {
            Self::Avc(e) => e.check_dimensions(size),
            Self::Vvc(e) => e.check_dimensions(size),
            _ => Ok(()),
        }
    }
    fn monochrome(&self) -> bool {
        match self {
            Self::Vvc(e) => e.monochrome(),
            Self::Avc(e) => e.monochrome(),
            Self::Av1(e) => e.monochrome(),
            Self::Hevc(e) => e.monochrome(),
            Self::Uncompressed(e) => e.monochrome(),
            Self::Jpeg2000(e) => e.monochrome(),
            Self::Jpeg(e) => e.monochrome(),
        }
    }
    fn av1_420(&self) -> bool {
        matches!(self, Self::Av1(e) if e.av1_420())
    }
}

/// A visual timeline which may switch between AV1, HEVC, AVC, VVC, uncompressed video, JPEG 2000 and Motion JPEG at sync samples.
pub type MixedTrack<'a> = VisualTrack<'a, VisualEntry<'a>>;

/// Local, unedited media index for a single contiguous sample description.
/// The packets still borrow the input file. No associated tracks are included.
pub enum DecoderRun<'a> {
    Av1(AvifTrack<'a>),
    Vvc(super::VvcTrack<'a>),
    Avc(super::AvcTrack<'a>),
    Hevc(HeicTrack<'a>),
    Jpeg2000(Jpeg2000Track<'a>),
    Jpeg(JpegTrack<'a>),
    Uncompressed(UncompressedTrack<'a>),
}

impl<'a> MixedTrack<'a> {
    /// Require a unique enabled main track.
    pub fn parse(file: &'a [u8]) -> Result<Self> {
        tracks::select(&SequenceMovie::parse(file)?, None)
    }

    /// Zero selects the first enabled main track.
    pub fn parse_track(file: &'a [u8], id: u32) -> Result<Self> {
        tracks::select(&SequenceMovie::parse(file)?, Some(id))
    }

    /// Build only the selected run, in its own media clock. The caller applies
    /// the outer edits once and maps each synchronized track independently.
    pub fn decoder_run(&self, index: usize) -> Result<DecoderRun<'a>> {
        let entry = self
            .sample_entry(index)
            .ok_or(Error::Invalid("sample index"))?;
        match entry {
            VisualEntry::Av1(e) => self
                .window(
                    index,
                    Av1Entry {
                        av1_config: e.av1_config,
                    },
                )
                .map(DecoderRun::Av1),
            VisualEntry::Uncompressed(e) => {
                self.window(index, e.clone()).map(DecoderRun::Uncompressed)
            }
            VisualEntry::Jpeg2000(e) => self.window(index, *e).map(DecoderRun::Jpeg2000),
            VisualEntry::Jpeg(e) => self.window(index, *e).map(DecoderRun::Jpeg),
            VisualEntry::Vvc(e) => self.window(index, e.clone()).map(DecoderRun::Vvc),
            VisualEntry::Avc(e) => self.window(index, e.clone()).map(DecoderRun::Avc),
            VisualEntry::Hevc(e) => self.window(index, e.clone()).map(DecoderRun::Hevc),
        }
    }

    fn window<E>(&self, index: usize, entry: E) -> Result<VisualTrack<'a, E>> {
        let range = self
            .description_range(index)
            .ok_or(Error::Invalid("sample index"))?;
        let reader = self
            .reader
            .as_ref()
            .map(|(r, base)| (r.clone(), base + range.start));
        // The common single-description case already has exactly the
        // decoder's sample numbers and zero-based clock. Keep one immutable
        // index even while a decoder retains the outer presentation.
        let (samples, composition, duration) =
            if range == (0..self.samples.len()) && self.samples[0].description_index == 1 {
                (
                    self.samples.clone(),
                    self.composition.clone(),
                    self.duration,
                )
            } else {
                let composition = self.composition.window(range.clone())?;
                let mut samples = Vec::new();
                samples
                    .try_reserve_exact(range.len())
                    .map_err(|_| Error::Limit)?;
                samples.extend_from_slice(&self.samples[range.clone()]);
                let dts = samples[0].dts;
                let pts = samples[composition.physical(composition.slot(0))].pts;
                let mut duration = 0;
                for s in &mut samples {
                    s.dts -= dts;
                    if s.duration != 0 {
                        s.pts -= pts;
                    }
                    s.description_index = 1;
                    duration += u64::from(s.duration);
                }
                (
                    std::sync::Arc::new(samples),
                    std::sync::Arc::new(composition),
                    duration,
                )
            };
        let presentation = Presentation::plain(self.timescale, duration, &samples, &composition)?;
        let d = &self.descriptions[self
            .config_index(index)
            .ok_or(Error::Invalid("sample index"))?];
        Ok(VisualTrack {
            id: self.id,
            handler: self.handler,
            kind: self.kind,
            width: d.width,
            height: d.height,
            plays: SequencePlays::Finite(1),
            movie_timescale: self.timescale,
            movie_duration: duration,
            timescale: self.timescale,
            track_duration: duration,
            duration,
            color: d.color,
            descriptions: vec![Description {
                properties: d.properties,
                pixel_aspect_ratio: d.pixel_aspect_ratio,
                entry,
                width: d.width,
                height: d.height,
                color: d.color,
                aux_type: d.aux_type,
            }],
            stsd_count: 1,
            initial: 0,
            switches: Vec::new(),
            presentation,
            composition,
            samples,
            alpha: None,
            depth: None,
            premultiplied: self.premultiplied,
            thumbnail: None,
            audio_ids: Vec::new(),
            source_file: self.source_file,
            reader,
        })
    }
}
