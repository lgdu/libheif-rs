// SPDX-License-Identifier: LGPL-3.0-or-later
//! Copy local MPEG-4 audio without interpreting access units. Rebuild every
//! file offset and keep the independent audio clock, including the last delta.
use super::{
    Chunk, Error, MAX_PACKET, Result, SequenceMuxer, Writer, mux, sample_tables, timing_runs,
};
use crate::sequence::{
    SequenceMovie, SequenceSample, full, only, optional, required, table_required,
};

pub(crate) struct AudioPlan<'a> {
    stsd: &'a [u8],
    samples: Vec<SequenceSample<'a>>,
    timescale: u32,
    duration: u64,
    length: u64,
    pub(crate) bytes: usize,
}

impl<'a> AudioPlan<'a> {
    pub(crate) fn new(movie: &SequenceMovie<'a>, id: u32, scale: u32) -> Result<Self> {
        let t = movie.track(id).ok_or(Error::Missing("audio track"))?;
        if &t.handler != b"soun"
            || !t.enabled
            || !t.references().is_empty()
            || movie
                .tracks()
                .iter()
                .any(|s| s.references().iter().any(|r| r.target == id))
            || optional(t.trak, b"edts")?.is_some()
            || t.width != 0
            || t.height != 0
        {
            return Err(Error::Unsupported("edited or linked audio track"));
        }
        let stsd = table_required(t.table, b"stsd")?;
        if stsd.len() > MAX_PACKET {
            return Err(Error::Limit);
        }
        let mut entries = full(stsd)?;
        if entries.uint(4)? != 1 {
            return Err(Error::Unsupported("audio description switch"));
        }
        let entry = only(entries.0, b"mp4a")?;
        // The directory has checked data_reference_index. Version zero
        // carries a 28-byte prefix. Reject protected sample entries.
        if entry.len() < 28
            || entry[8..10] != [0, 0]
            || entry[16..18] == [0, 0]
            || entry[24..28] == [0; 4]
            || full(required(&entry[28..], b"esds")?)?.0.is_empty()
        {
            return Err(Error::Invalid("mp4a description"));
        }
        let samples = movie.samples(id)?;
        let mut bytes = 0usize;
        for sample in &samples {
            bytes = bytes.checked_add(sample.bytes.len()).ok_or(Error::Limit)?;
        }
        // Track headers may round either way by less than one movie tick.
        let declared = u128::from(t.track_duration) * u128::from(t.timescale);
        let media = u128::from(t.duration) * u128::from(movie.timescale);
        if declared.abs_diff(media) >= u128::from(t.timescale) {
            return Err(Error::Invalid("audio track duration"));
        }
        let scaled = u128::from(t.track_duration) * u128::from(scale);
        let length = if scaled % u128::from(movie.timescale) == 0 {
            scaled / u128::from(movie.timescale)
        } else {
            (u128::from(t.duration) * u128::from(scale)).div_ceil(u128::from(t.timescale))
        };
        if !(1..u128::from(u64::MAX)).contains(&length) {
            return Err(Error::Limit);
        }
        Ok(Self {
            stsd,
            samples,
            timescale: t.timescale,
            duration: t.duration,
            length: length as u64,
            bytes,
        })
    }

    pub(crate) fn sample_count(&self) -> usize {
        self.samples.len()
    }

    pub(crate) fn append(self, mux: &mut SequenceMuxer) -> Result<u32> {
        let id = mux.next(1)?;
        let (data, _) = mux.data.as_mut().ok_or(Error::Missing("visual track"))?;
        let start = data.0.len();
        let bound = 512 + self.stsd.len() + 20 * self.samples.len();
        if start
            .checked_add(self.bytes)
            .and_then(|v| v.checked_add(bound))
            .is_none_or(|v| v > u32::MAX as usize)
        {
            return Err(Error::Limit);
        }
        let mut chunks = Vec::with_capacity(self.samples.len());
        let mut durations = Vec::with_capacity(self.samples.len());
        let mut pos = start;
        for s in &self.samples {
            chunks.push(Chunk {
                start: pos as u32,
                len: s.bytes.len() as u32,
                sync: s.is_sync,
                display: chunks.len() as u32,
            });
            durations.push(s.decode_duration);
            pos += s.bytes.len();
        }
        let mut media = Writer(Vec::new());
        media.0.try_reserve_exact(bound).map_err(|_| Error::Limit)?;
        let close = mux::media_header(&mut media, b"soun", self.timescale, self.duration);
        media.leaf(b"stsd", self.stsd);
        timing_runs(&mut media, b"stts", 0, &durations);
        let stco = sample_tables(&mut media, &chunks, &[]);
        for end in close {
            media.end(end);
        }
        data.0.try_reserve(self.bytes).map_err(|_| Error::Limit)?;
        for s in self.samples {
            data.0.extend_from_slice(s.bytes);
        }
        mux.tracks.push(mux::Track {
            close,
            stco,
            annotations: None,
            is_depth: false,
            calibration_for: None,
            length: self.length,
            header: mux::track_header(id, self.length, 0, 0, 256),
            media,
            refs: Vec::new(),
        });
        Ok(id)
    }
}

impl SequenceMuxer {
    /// Copy a self-contained, unedited `soun/mp4a` track once, with its
    /// original media timescale and packet boundaries. Requires an existing
    /// visual group. Playback repetitions of other tracks do not loop audio.
    pub fn copy_audio_track(&mut self, movie: &SequenceMovie<'_>, id: u32) -> Result<u32> {
        AudioPlan::new(movie, id, self.scale)?.append(self)
    }
}
