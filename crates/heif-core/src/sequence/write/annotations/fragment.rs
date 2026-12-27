// SPDX-License-Identifier: LGPL-3.0-or-later
//! Relocate auxiliary data from file offsets to a moof-relative address
//! space. Interleaved input is packed as one contiguous span per stream.
use super::{Result, Stream, Writer};
use crate::sequence::{
    SequenceMovie, SequenceTrack,
    annotations::{Cursor, Layout, Section},
};

pub(in crate::sequence::write) struct FragmentAux<'a> {
    file: &'a [u8],
    chunks: Vec<usize>,
    streams: Vec<(Layout<'a>, Cursor)>,
    index: usize,
    pending: usize,
}

impl<'a> FragmentAux<'a> {
    pub fn new(movie: &SequenceMovie<'a>, track: &SequenceTrack<'a>) -> Result<Self> {
        let mut out = Self {
            file: movie.file,
            chunks: Vec::new(),
            streams: Vec::new(),
            index: 0,
            pending: 0,
        };
        if let Some(initial) = Section::initial(movie.file, track)? {
            initial.validate(&movie.media, |_| Ok(()))?;
            for layout in initial.layouts()? {
                out.streams.push((layout, Cursor::default()));
            }
            out.chunks = initial.chunks;
        }
        Ok(out)
    }

    pub fn next_bytes(&self) -> usize {
        self.streams.iter().map(|(l, _)| l.size(self.index)).sum()
    }

    pub fn advance(&mut self) -> usize {
        let bytes = self.next_bytes();
        self.index += 1;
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
        for (layout, cursor) in &mut self.streams {
            let mut stream = Stream::new(layout.key.0, layout.key.1);
            stream.offsets.push(0);
            let start = offset;
            for i in self.index - count..self.index {
                let data = layout.packet(self.file, &self.chunks, cursor, i)?;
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
