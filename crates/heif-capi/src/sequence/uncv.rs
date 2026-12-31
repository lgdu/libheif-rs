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
        let layout = &track.layout;
        let size = layout
            .packet_size(track.width, track.height)
            .map_err(Failure::from)?;
        let _inputs = reserve_input(budget, layout, track.width, track.height, size)?;
        let (sample, _) = self.reader_packet(emitted, once)?;
        let mut raw = layout
            .decode_packet(track.width, track.height, &sample.bytes)
            .map_err(Failure::from)?;
        raw.color = track.color;
        let mut image = crate::image::unci::with_settings(raw, space, chroma, settings)?;
        image.retain_frame(budget)?;
        image.extra = sample.extra;
        Ok(image)
    }
}

/// Store uncompressed packet bytes in their original component layout. The
/// caller can release each source image (including its filter references)
/// immediately after submitting it.
pub(super) struct EncoderTrack {
    layout: Layout,
    color: Option<Nclx>,
    packets: Vec<(Vec<u8>, u32, crate::limits::Reservation)>,
}

impl EncoderTrack {
    pub(super) fn append(
        entry: &mut Entry,
        image: &Image,
        profile: Option<Nclx>,
        budget: &Arc<crate::limits::Budget>,
    ) -> Result<(), Error> {
        let count = entry.raw_video.as_ref().map_or(0, |v| v.packets.len());
        let max = budget.snapshot().max_sequence_frames;
        if count >= 1_000_000 || (max != 0 && count >= max as usize) {
            return Err(Failure::Limit.into());
        }
        budget.check_pixels(image.width, image.height)?;
        let frame = crate::image::unci::convert(image)?;
        let color = profile.or(frame.color);
        if let Some(track) = &entry.raw_video {
            if frame.layout != track.layout || color != track.color {
                return Err(error(5, 0, c"Cannot change the sequence pixel layout"));
            }
        }
        let size = frame
            .layout
            .packet_size(frame.width, frame.height)
            .map_err(Failure::from)?;
        if size.saturating_mul(count + 1) > 512 << 20 {
            return Err(Failure::Limit.into());
        }
        let extra = (entry.opts.gimi != 0 || entry.opts.timestamps != 0)
            .then(|| image.extra.metadata(&entry.opts))
            .transpose()?;
        let (charge, _planes) =
            reserve_input(budget, &frame.layout, frame.width, frame.height, size)?;
        let bytes = frame.encode_packet().map_err(Failure::from)?;
        if let Some(extra) = extra {
            entry.samples.push(extra);
        }
        let track = entry.raw_video.get_or_insert_with(|| {
            Box::new(Self {
                layout: frame.layout,
                color,
                packets: Vec::new(),
            })
        });
        track.packets.push((bytes, image.extra.duration, charge));
        Ok(())
    }

    pub(super) fn write(
        &self,
        mux: &mut heif_core::SequenceMuxer,
        entry: &Entry,
        plays: SequencePlays,
        cover: Option<&[u8]>,
    ) -> Result<u32, Error> {
        use heif_core::{SequenceConfig, SequenceDescriptions, SequenceWriter, VisualHandler};
        let mut writer = SequenceWriter::with_optional_color(
            entry.w,
            entry.h,
            entry.opts.scale,
            plays,
            self.color,
        )
        .map_err(Failure::from)?;
        if let Some(cover) = cover {
            writer.set_cover(cover).map_err(Failure::from)?;
        }
        for (bytes, duration, _) in &self.packets {
            writer
                .push_sample(bytes, *duration, true)
                .map_err(Failure::from)?;
        }
        let handler = if entry.handler == VIDE {
            VisualHandler::Video
        } else {
            VisualHandler::Picture
        };
        writer
            .finish_into(
                mux,
                handler,
                SequenceDescriptions::single(&SequenceConfig::Uncompressed(&self.layout)),
                None,
                None,
            )
            .map_err(|err| Failure::from(err).into())
    }
}

pub(super) fn reserve_input(
    budget: &Arc<crate::limits::Budget>,
    layout: &Layout,
    width: u32,
    height: u32,
    packet_size: usize,
) -> Result<(crate::limits::Reservation, crate::limits::Reservation), Error> {
    budget.check_pixels(width, height)?;
    let limits = budget.snapshot();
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
    let packet = budget.retain(packet_size)?;
    let mut planes = Vec::with_capacity(layout.components.len());
    for (i, c) in layout.components.iter().enumerate() {
        let (w, h) = layout.dimensions(i, width, height).map_err(Failure::from)?;
        let bytes = (w as usize)
            .checked_mul(h as usize)
            .and_then(|n| n.checked_mul(c.bytes()))
            .ok_or(Failure::Limit)?;
        planes.push(Ok(bytes as u64));
    }
    Ok((packet, budget.retain_frame(planes.into_iter())?))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mono(depth: u16) -> Image {
        let raw = heif_core::uncompressed::Image {
            width: 8,
            height: 4,
            color: None,
            layout: Layout::mono(depth),
            planes: vec![vec![0; if depth == 8 { 32 } else { 64 }]],
        };
        let mut image =
            crate::image::unci::from_raw(raw, 99, 99).unwrap_or_else(|_| panic!("mono frame"));
        image.extra.duration = 40;
        image
    }

    #[test]
    fn rejected_sample_does_not_advance_the_track_or_retain_scratch() {
        let budget: Arc<crate::limits::Budget> = Arc::default();
        // SAFETY: no other thread or C caller can access this budget.
        unsafe {
            budget.test_update(|limits| {
                limits.max_total_memory = 95;
                limits.max_sequence_frames = 2;
            });
        }
        let mut track = Entry::default();
        track.opts.gimi = 1;
        let append = |t: &mut Entry, depth| EncoderTrack::append(t, &mono(depth), None, &budget);
        assert!(append(&mut track, 8).is_ok());
        assert!(append(&mut track, 10).is_err());
        // 32 retained bytes, plus the 32-byte frame and packet being encoded.
        assert!(append(&mut track, 8).is_err());
        assert_eq!(track.samples.len(), 1);
        // SAFETY: this thread still has exclusive access to the limit table.
        unsafe {
            budget.test_update(|limits| limits.max_total_memory = 96);
        }
        assert!(append(&mut track, 8).is_ok());
        assert!(append(&mut track, 8).is_err());
        assert_eq!(track.samples.len(), 2);
        assert_eq!(track.raw_video.as_ref().unwrap().packets.len(), 2);
        drop(track);
        assert!(budget.retain(96).is_ok());
    }
}
