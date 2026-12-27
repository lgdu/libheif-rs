// SPDX-License-Identifier: LGPL-3.0-or-later
//! A callback-only movie retains the small header and an index of verified
//! packet ranges. No dummy media, sparse prefix or per-tile re-read.
use super::*;
use heif_core::{Nclx, SequenceLimits, VisualEntry, uncompressed::Layout};
use std::ops::Range;

pub(crate) struct ReaderTrack {
    packets: Vec<(Range<usize>, u32)>,
    layout: Layout,
    width: u32,
    height: u32,
    color: Option<Nclx>,
}

impl ReaderTrack {
    pub(crate) fn new(metadata: &[u8], media: &[Range<u64>], limit: u64) -> Result<Self, Error> {
        let limits = SequenceLimits {
            max_index_bytes: limit.saturating_sub(metadata.len() as u64).max(1),
            ..Default::default()
        };
        let movie = SequenceMovie::parse_with_limits(metadata, limits).map_err(Failure::from)?;
        let [track] = movie.tracks() else {
            return Err(UNSUPPORTED);
        };
        if !matches!(track.descriptions(), [d] if &d.kind == b"uncv") {
            return Err(UNSUPPORTED);
        }
        let description = track.visual_description(1).map_err(Failure::from)?;
        let VisualEntry::Uncompressed(entry) = description.entry else {
            return Err(UNSUPPORTED);
        };
        let width = description.width;
        let height = description.height;
        let layout = entry.layout;
        let bytes = layout.packet_size(width, height).map_err(Failure::from)?;
        let local = media
            .iter()
            .map(|r| {
                let start = usize::try_from(r.start).map_err(|_| Failure::Limit)?;
                let end = usize::try_from(r.end).unwrap_or(usize::MAX);
                Ok(start..end)
            })
            .collect::<Result<Vec<_>, Error>>()?;
        let packets = track
            .uncompressed_packet_ranges(&local)
            .map_err(Failure::from)?;
        if packets.iter().any(|(range, _)| range.len() != bytes) {
            return Err(Failure::Invalid.into());
        }
        Ok(Self {
            packets,
            layout,
            width,
            height,
            color: description.color,
        })
    }
}

impl Track {
    pub(super) fn reader_packet(
        &self,
        emitted: u32,
        once: bool,
    ) -> Result<(Sample, &ReaderTrack), Error> {
        let reader = self.reader.as_deref().ok_or(BAD)?;
        let track = reader.movie.as_deref().ok_or(BAD)?;
        let i = self.position(emitted, track.packets.len(), once)?;
        let (range, duration) = &track.packets[i];
        let budget = self.budget.as_ref().ok_or(BAD)?;
        let bytes = reader.read_packet(range, budget.input_limit())?;
        let extra = ImageExtra::from_sample(*duration, None);
        Ok((Sample { bytes, extra }, track))
    }

    pub(super) fn reader_frame(
        &self,
        emitted: u32,
        once: bool,
        space: i32,
        chroma: i32,
        settings: &crate::options::Settings,
    ) -> Result<Image, Error> {
        let track = self
            .reader
            .as_ref()
            .and_then(|s| s.movie.as_deref())
            .ok_or(BAD)?;
        let budget = self.budget.as_ref().ok_or(BAD)?;
        budget.check_pixels(track.width, track.height)?;
        let limits = budget.snapshot();
        let layout = &track.layout;
        let exceeds = |n: u64, max: u64| max != 0 && n > max;
        if exceeds(
            u64::from(layout.columns) * u64::from(layout.rows),
            limits.max_number_of_tiles,
        ) || exceeds(layout.components.len() as u64, limits.max_components.into())
            || exceeds(
                layout.pixel_size.into(),
                limits.max_iso23001_17_pixel_size_bytes.into(),
            )
        {
            return Err(Failure::Limit.into());
        }
        let (sample, _) = self.reader_packet(emitted, once)?;
        let mut available = budget
            .input_limit()
            .checked_sub(sample.bytes.len())
            .ok_or(Failure::Limit)?;
        for (i, c) in layout.components.iter().enumerate() {
            let (w, h) = layout
                .dimensions(i, track.width, track.height)
                .map_err(Failure::from)?;
            available = available
                .checked_sub(
                    (w as usize)
                        .checked_mul(h as usize)
                        .and_then(|n| n.checked_mul(c.bytes()))
                        .ok_or(Failure::Limit)?,
                )
                .ok_or(Failure::Limit)?;
        }
        let mut raw = layout
            .decode_packet(track.width, track.height, &sample.bytes)
            .map_err(Failure::from)?;
        raw.color = track.color;
        let mut image = crate::image::unci::with_settings(raw, space, chroma, settings)?;
        image.extra = sample.extra;
        Ok(image)
    }
}
