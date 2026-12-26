// SPDX-License-Identifier: LGPL-3.0-or-later
//! A codec-neutral timeline with typed, independently decodable runs.
use super::{
    Av1Entry, AvifTrack, Description, Error, HeicTrack, HevcEntry, Result, SampleEntry,
    SequenceMovie, SequencePlays, VisualTrack, edits::Presentation, tracks,
};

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

/// One visual description in a track that may switch codecs.
#[derive(Debug)]
pub enum VisualEntry<'a> {
    Av1(Av1Entry<'a>),
    Hevc(HevcEntry<'a>),
    Jpeg(JpegEntry<'a>),
}

impl<'a> SampleEntry<'a> for VisualEntry<'a> {
    fn parse_entry(kind: [u8; 4], boxes: &'a [u8]) -> Result<Self> {
        match &kind {
            b"mjpg" => JpegEntry::parse_entry(kind, boxes).map(Self::Jpeg),
            b"av01" => Av1Entry::parse_entry(kind, boxes).map(Self::Av1),
            b"hvc1" => HevcEntry::parse_entry(kind, boxes).map(Self::Hevc),
            _ => Err(Error::Unsupported("visual sample description")),
        }
    }
    fn monochrome(&self) -> bool {
        match self {
            Self::Av1(e) => e.monochrome(),
            Self::Hevc(e) => e.monochrome(),
            Self::Jpeg(e) => e.monochrome(),
        }
    }
}

/// A visual timeline which may switch between AV1, HEVC and Motion JPEG at sync samples.
pub type MixedTrack<'a> = VisualTrack<'a, VisualEntry<'a>>;

/// Local, unedited media index for a single contiguous sample description.
/// The packets still borrow the input file. No associated tracks are included.
pub enum DecoderRun<'a> {
    Av1(AvifTrack<'a>),
    Hevc(HeicTrack<'a>),
    Jpeg(JpegTrack<'a>),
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
            VisualEntry::Jpeg(e) => self.window(index, *e).map(DecoderRun::Jpeg),
            VisualEntry::Hevc(e) => self.window(index, e.clone()).map(DecoderRun::Hevc),
        }
    }

    fn window<E>(&self, index: usize, entry: E) -> Result<VisualTrack<'a, E>> {
        let range = self
            .description_range(index)
            .ok_or(Error::Invalid("sample index"))?;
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
        let presentation = Presentation::plain(self.timescale, duration, &samples, &composition)?;
        let d = &self.descriptions[self.samples[index].description_index as usize - 1];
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
                entry,
                width: d.width,
                height: d.height,
                color: d.color,
                aux_type: d.aux_type,
            }],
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
        })
    }
}
