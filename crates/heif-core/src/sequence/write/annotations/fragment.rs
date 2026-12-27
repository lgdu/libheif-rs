// SPDX-License-Identifier: LGPL-3.0-or-later
//! Relocate auxiliary data from file offsets to a moof-relative address
//! space. A new traf can span several old trafs, each with its own saio
//! base, interleaving and set of streams.
use super::{Error, MAX_CELLS, MAX_STREAMS, Result, Stream, Writer};
use crate::sequence::{
    SequenceMovie, SequenceTrack,
    annotations::{Cursor, Layout, Section},
};
use std::{
    collections::{BTreeMap, VecDeque},
    sync::Arc,
};

struct Source<'a> {
    first: usize,
    end: usize,
    chunks: Arc<Vec<usize>>,
    layout: Layout<'a>,
    cursor: Cursor,
}

#[derive(Default)]
struct Sources<'a> {
    pending: VecDeque<Source<'a>>,
    // Size lookahead runs ahead of packet emission by at most one traf.
    ahead: usize,
}

impl Sources<'_> {
    fn size(&self, index: usize) -> usize {
        self.pending
            .get(self.ahead)
            .filter(|s| index >= s.first)
            .map_or(0, |s| s.layout.size(index - s.first))
    }

    fn advance(&mut self, index: usize) {
        if self.pending.get(self.ahead).is_some_and(|s| s.end == index) {
            self.ahead += 1;
        }
    }

    fn packet<'a>(&mut self, file: &'a [u8], index: usize) -> Result<&'a [u8]> {
        let Some(s) = self.pending.front_mut().filter(|s| index >= s.first) else {
            return Ok(&[]);
        };
        let packet = s
            .layout
            .packet(file, &s.chunks, &mut s.cursor, index - s.first)?;
        if index + 1 == s.end {
            self.pending.pop_front();
            self.ahead -= 1;
        }
        Ok(packet)
    }
}

pub(in crate::sequence::write) struct FragmentAux<'a> {
    file: &'a [u8],
    streams: BTreeMap<([u8; 4], u32), Sources<'a>>,
    index: usize,
    pending: usize,
}

impl<'a> FragmentAux<'a> {
    pub fn new(movie: &SequenceMovie<'a>, track: &SequenceTrack<'a>, count: usize) -> Result<Self> {
        let mut out = Self {
            file: movie.file,
            streams: BTreeMap::new(),
            index: 0,
            pending: 0,
        };
        let initial = Section::initial(movie.file, track)?;
        if let Some(initial) = &initial {
            initial.validate(&movie.media, |_| Ok(()))?;
        }
        // Fragment sections were range-checked against their original
        // media at parse time. Keep their payloads borrowed while merging.
        for section in initial.iter().chain(&track.side) {
            if section.chunks.is_empty() {
                continue;
            }
            let chunks = Arc::new(section.chunks.clone());
            for layout in section.layouts()? {
                out.streams
                    .entry(layout.key)
                    .or_default()
                    .pending
                    .push_back(Source {
                        first: section.first,
                        end: section.first + section.count,
                        chunks: Arc::clone(&chunks),
                        layout,
                        cursor: Cursor::default(),
                    });
                if out.streams.len() > MAX_STREAMS || out.streams.len() * count > MAX_CELLS {
                    return Err(Error::Limit);
                }
            }
        }
        Ok(out)
    }

    pub fn next_bytes(&self) -> usize {
        self.streams.values().map(|s| s.size(self.index)).sum()
    }

    pub fn advance(&mut self) -> usize {
        let bytes = self.next_bytes();
        self.index += 1;
        for sources in self.streams.values_mut() {
            sources.advance(self.index);
        }
        self.pending += bytes;
        bytes
    }

    // Media packets have already been queued. Emit one pair of tables per
    // stream, including all-zero runs so absent fields keep their positions.
    pub fn emit(
        &mut self,
        count: usize,
        w: &mut Writer,
        packets: &mut Vec<&'a [u8]>,
        patches: &mut Vec<(usize, usize)>,
        bytes: usize,
    ) -> Result<usize> {
        let mut spans = 0;
        let mut offset = bytes - self.pending;
        for (&(kind, parameter), sources) in &mut self.streams {
            let mut stream = Stream::new(kind, parameter);
            stream.offsets.push(0);
            let start = offset;
            for i in self.index - count..self.index {
                let data = sources.packet(self.file, i)?;
                stream.sizes.push(data.len() as u8);
                if !data.is_empty() {
                    packets.push(data);
                    offset += data.len();
                }
            }
            spans += usize::from(offset != start);
            stream.tables(w);
            // saio ends with the sole 32-bit offset. Patch when moof closes.
            patches.push((w.0.len() - 4, start));
        }
        debug_assert_eq!(offset, bytes);
        self.pending = 0;
        Ok(spans)
    }
}
