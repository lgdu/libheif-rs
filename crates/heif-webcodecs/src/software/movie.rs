// SPDX-License-Identifier: LGPL-3.0-or-later
//! Pull one display-order frame at a time. Keep only file offsets across
//! Wasm calls. A fresh decoder starts after the preceding run has drained.
use super::{
    BAD, Decoder, Error, HevcEntry, InputTag, NalParser, Nclx, Options, Picture, Raster, Result,
    Size, area, color, plan, push_nal, scan_nal_units,
};
use heif_core::{Boxes, FileType, HeicTrack, SequenceMovie, SequenceTrack};
use std::{borrow::Cow, collections::VecDeque, ops::Range};

struct Packet {
    data: Range<usize>,
    timestamp: i64,
    duration: u64,
}

struct Run {
    description: Range<usize>,
    size: Size,
    color: Option<Nclx>,
    profile: Option<Range<usize>>,
    packets: Vec<Packet>,
    ordered: Vec<usize>,
}

// Metadata-only enumeration must not expand every track into an index.
fn directory(file: &[u8]) -> Result<SequenceMovie<'_>> {
    let ty = FileType::parse(file).map_err(|_| Error::Invalid("sequence ftyp"))?;
    if !std::iter::once(ty.major_brand)
        .chain(ty.compatible_brands())
        .any(|b| matches!(&b, b"msf1" | b"hevc" | b"hevx"))
    {
        return Err(Error::Unsupported("HEIC sequence brand"));
    }
    SequenceMovie::parse_with_limits(file, plan::LIMITS)
}

fn primary(track: &SequenceTrack<'_>) -> bool {
    track.enabled
        && matches!(&track.handler, b"pict" | b"vide")
        && !track
            .references()
            .iter()
            .any(|r| matches!(&r.kind, b"thmb" | b"auxl"))
        && !track.descriptions().is_empty()
        && track.descriptions().iter().all(|d| &d.kind == b"hvc1")
}

pub(super) fn tracks(file: &[u8]) -> Result<Vec<u8>> {
    let movie = directory(file)?;
    let mut out = Vec::new();
    for t in movie.tracks().iter().filter(|t| primary(t)) {
        for value in [t.id, t.width, t.height, u32::from(&t.handler == b"vide")] {
            out.extend_from_slice(&value.to_le_bytes());
        }
    }
    Ok(out)
}

pub(super) struct Movie {
    color: Channel,
    alpha: Option<Channel>,
    premultiplied: bool,
    pub(super) id: u32,
}

impl Movie {
    pub(super) fn open(
        file: &[u8],
        options: Options,
        requested: u32,
        max_frames: usize,
        max_total: u64,
    ) -> Result<Self> {
        if !(1..=plan::LIMITS.max_sequence_frames as usize).contains(&max_frames) {
            return Err(Error::Limit);
        }
        let movie = directory(file)?;
        let mut main = movie
            .tracks()
            .iter()
            .filter(|t| primary(t) && (requested == 0 || t.id == requested));
        let id = main.next().ok_or(Error::Missing("HEVC picture track"))?.id;
        if main.next().is_some() {
            return Err(Error::Unsupported("ambiguous HEVC animation, set trackId"));
        }
        let track = movie.heic_track(id)?;
        if track.samples().len() > max_frames {
            return Err(Error::Limit);
        }
        let mut bytes = max_total;
        for i in 0..track.samples().len() {
            let size = track.sample_dimensions(i).ok_or(BAD)?;
            options.check_size(size)?;
            bytes = bytes
                .checked_sub(4 * area(size)? as u64)
                .ok_or(Error::Limit)?;
        }
        let mut remaining = plan::MAX_INPUT;
        let color = Channel::open(file, &track, options, &mut remaining, false)?;
        let alpha = track
            .alpha_track()
            .map(|t| Channel::open(file, t, options, &mut remaining, true))
            .transpose()?;
        Ok(Self {
            color,
            alpha,
            premultiplied: track.is_premultiplied(),
            id,
        })
    }

    pub(super) fn next(&mut self, file: &[u8]) -> Result<Option<(Raster, i64, u64)>> {
        let base = self.color.next(file)?;
        let mask = match &mut self.alpha {
            Some(a) => a.next(file)?,
            None => None,
        };
        let Some((mut frame, timestamp, duration)) = base else {
            if mask.is_some() {
                return Err(BAD);
            }
            return Ok(None);
        };
        if self.alpha.is_some() {
            let (a, start, len) = mask.ok_or(Error::Missing("HEVC alpha frame"))?;
            if (start, len, a.size) != (timestamp, duration, frame.size) {
                return Err(BAD);
            }
            for (p, coverage) in frame.data.chunks_exact_mut(4).zip(a.data) {
                if self.premultiplied {
                    for v in &mut p[..3] {
                        let alpha = u32::from(coverage);
                        *v = if alpha == 0 {
                            0
                        } else {
                            ((u32::from(*v) * 255 + alpha / 2) / alpha).min(255) as u8
                        };
                    }
                }
                p[3] = coverage;
            }
        }
        if self.color.options.srgb {
            let profile = self
                .color
                .runs
                .front()
                .ok_or(BAD)?
                .profile
                .as_ref()
                .map(|range| &file[range.clone()]);
            color::convert(&mut frame.data, profile, frame.color)?;
        }
        Ok(Some((frame, timestamp, duration)))
    }
}

struct Channel {
    alpha: bool,
    runs: VecDeque<Run>,
    options: Options,
    decoder: Decoder,
    parser: NalParser,
    length_size: usize,
    sent: usize,
    shown: usize,
    drained: bool,
}

impl Channel {
    fn open(
        file: &[u8],
        track: &HeicTrack<'_>,
        options: Options,
        remaining: &mut usize,
        alpha: bool,
    ) -> Result<Self> {
        let span = |bytes: &[u8]| -> Result<Range<usize>> {
            let pos = (bytes.as_ptr() as usize)
                .checked_sub(file.as_ptr() as usize)
                .ok_or(BAD)?;
            let end = pos
                .checked_add(bytes.len())
                .filter(|&n| n <= file.len())
                .ok_or(BAD)?;
            Ok(pos..end)
        };
        let mut runs = VecDeque::new();
        let mut start = 0;
        let mut endpoint = 0;
        for segment in plan::channel(track, remaining)?.segments {
            let size = (segment.width, segment.height);
            options.check_size(size)?;
            let profile = if options.srgb && !alpha {
                let properties = track.sample_properties(start).ok_or(BAD)?;
                color::profile(Boxes::new(properties))?
                    .map(span)
                    .transpose()?
            } else {
                None
            };
            let color = track.sample_color(start);
            let mut packets = Vec::new();
            packets
                .try_reserve_exact(segment.chunks.len())
                .map_err(|_| Error::Limit)?;
            for chunk in segment.chunks {
                let Cow::Borrowed(bytes) = chunk.data else {
                    return Err(BAD);
                };
                packets.push(Packet {
                    data: span(bytes)?,
                    timestamp: chunk.timestamp,
                    duration: chunk.duration,
                });
            }
            start += packets.len();
            let mut ordered: Vec<usize> = (0..packets.len()).collect();
            ordered.sort_unstable_by_key(|&i| packets[i].timestamp);
            for &i in &ordered {
                let packet = &packets[i];
                if packet.timestamp != endpoint {
                    return Err(Error::Unsupported("noncontiguous HEVC animation"));
                }
                endpoint += packet.duration as i64;
            }
            runs.push_back(Run {
                description: span(segment.description)?,
                size,
                color,
                profile,
                packets,
                ordered,
            });
        }
        if runs.is_empty() {
            return Err(BAD);
        }
        Ok(Self {
            alpha,
            runs,
            options,
            decoder: Decoder::default(),
            parser: NalParser::default(),
            length_size: 0,
            sent: 0,
            shown: 0,
            drained: false,
        })
    }

    pub(super) fn next(&mut self, file: &[u8]) -> Result<Option<(Raster, i64, u64)>> {
        while let Some(run) = self.runs.front() {
            if let Some(output) = self.decoder.pop() {
                let i = *run.ordered.get(self.shown).ok_or(BAD)?;
                let packet = &run.packets[i];
                let frame = output.frame;
                if output.faulty
                    || output.tag.user_data != i
                    || output.tag.pts != packet.timestamp
                    || (frame.width, frame.height) != (run.size.0 as usize, run.size.1 as usize)
                {
                    return Err(Error::Invalid("HEVC output order or size"));
                }
                let raster = Raster::render(Picture(frame), run.size, self.alpha, run.color)?;
                self.shown += 1;
                return Ok(Some((raster, packet.timestamp, packet.duration)));
            }
            if self.drained {
                if self.shown != run.packets.len() {
                    return Err(Error::Missing("HEVC output frame"));
                }
                self.runs.pop_front();
                self.decoder = Decoder::default();
                self.parser = NalParser::default();
                self.sent = 0;
                self.shown = 0;
                self.drained = false;
                continue;
            }
            if self.sent == 0 {
                let entry = HevcEntry::parse(&file[run.description.clone()])?;
                self.length_size = entry.nal_length_size;
                for &nal in entry.config_nals() {
                    push_nal(
                        &mut self.parser,
                        &mut self.decoder,
                        run.size,
                        nal,
                        InputTag::default(),
                    )?;
                }
            }
            if let Some(packet) = run.packets.get(self.sent) {
                let tag = InputTag {
                    pts: packet.timestamp,
                    user_data: self.sent,
                };
                scan_nal_units(&file[packet.data.clone()], self.length_size, |nal| {
                    push_nal(&mut self.parser, &mut self.decoder, run.size, nal, tag)
                })?;
                self.sent += 1;
            } else {
                self.decoder.flush().map_err(|_| BAD)?;
                self.drained = true;
            }
        }
        Ok(None)
    }
}
