// SPDX-License-Identifier: LGPL-3.0-or-later
//! Pull one display-order frame at a time. Keep only file offsets across
//! Wasm calls. A fresh decoder starts after the preceding run has drained.
use super::{
    BAD, Decoder, Error, HevcEntry, InputTag, NalParser, Nclx, Options, Picture, Raster, Result,
    Size, color, plan, push_nal, scan_nal_units,
};
use heif_core::{Boxes, HeicTrack};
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

pub(super) struct Movie {
    runs: VecDeque<Run>,
    options: Options,
    decoder: Decoder,
    parser: NalParser,
    length_size: usize,
    sent: usize,
    shown: usize,
    drained: bool,
}

impl Movie {
    pub(super) fn open(file: &[u8], options: Options) -> Result<Self> {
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
        let track = HeicTrack::parse_with_limits(file, plan::LIMITS)?;
        let mut runs = VecDeque::new();
        let mut start = 0;
        let mut endpoint = 0;
        for segment in plan::sequence(&track)?.segments {
            let size = (segment.width, segment.height);
            options.check_size(size)?;
            let profile = if options.srgb {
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
                let mut raster = Raster::render(Picture(frame), run.size, false, run.color)?;
                if self.options.srgb {
                    let profile = run.profile.as_ref().map(|range| &file[range.clone()]);
                    color::convert(&mut raster.data, profile, raster.color)?;
                }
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
