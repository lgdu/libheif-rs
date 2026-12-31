// SPDX-License-Identifier: LGPL-3.0-or-later
//! Packet restart on a seekable, immutable source. Only the active fragment
//! group and the original initialization interval need to be fetched again.
use super::{Error, FragmentCheckpoint, FragmentWindow, Result, SequenceLimits};
use std::io::{self, ErrorKind, Read, Seek, SeekFrom};

#[derive(Clone, PartialEq)]
struct Next {
    track: u32,
    fragment: Option<u32>,
    index: usize,
    description: u32,
    dts: u64,
    pts: Option<i64>,
    duration: u32,
    sync: bool,
    size: usize,
}

/// Bookmark of the next physical packet. Carries clocks and positioning
/// information only. This does not imply that a video decoder can start here.
#[derive(Clone)]
pub struct FragmentPacketCheckpoint {
    start: FragmentCheckpoint,
    init_end: u64,
    end: u64,
    consumed: usize,
    next: Next,
    limit: usize,
    storage_cap: Option<usize>,
    limits: SequenceLimits,
    sealed: bool,
}

impl FragmentWindow {
    fn next_identity(&self) -> Result<Next> {
        if !self.complete_group() {
            return Err(Error::Invalid("expected complete fragment group"));
        }
        let mut cursor = self
            .reader
            .queue
            .front()
            .ok_or(Error::Missing("packet"))?
            .clone();
        let p = cursor.next(&self.reader.file);
        Ok(Next {
            track: p.track_id,
            fragment: p.fragment,
            index: p.sample_index,
            description: p.description_index,
            dts: p.dts,
            pts: p.pts,
            duration: p.decode_duration,
            sync: p.is_sync,
            size: p.bytes.len(),
        })
    }

    /// Bookmark the next packet even when earlier packets in this group
    /// have been delivered. Incomplete extensions have no stable endpoint.
    pub fn packet_checkpoint(&self) -> Result<FragmentPacketCheckpoint> {
        self.status()?;
        let next = self.next_identity()?;
        let start = self
            .beginning
            .clone()
            .ok_or(Error::Missing("fragment start"))?;
        // A hybrid initialization segment may include packets in mdat
        // between moov and the first moof. Re-read that prefix as well.
        let init_end = if start.fragments == 0 && start.states.iter().any(|s| s.initial_count != 0)
        {
            start.offset()
        } else {
            self.reader.moov.as_ref().ok_or(Error::Missing("moov"))?.end as u64
        };
        Ok(FragmentPacketCheckpoint {
            start,
            init_end,
            end: self.position(),
            consumed: self.read_in_group,
            next,
            limit: self.limit,
            storage_cap: self.reader.storage_cap,
            limits: self.reader.limits,
            sealed: self.reader.sealed,
        })
    }

    /// Account for a known-length top-level free or skip box without
    /// buffering its contents. Pass exactly its 8- or 16-byte header at a
    /// drained box boundary after initialization. Resume at [Self::position].
    pub fn skip_padding(&mut self, header: &[u8]) -> Result<()> {
        self.status()?;
        let (kind, data) = super::super::header(header, 0, usize::MAX, false)?;
        if !matches!(&kind, b"free" | b"skip") || header.len() != data.start {
            return Err(Error::Invalid("fragment padding header"));
        }
        let r = &self.reader;
        if r.sealed
            || r.final_box
            || r.pos != r.file.len()
            || !r.pending.is_empty()
            || !r.queue.is_empty()
            || r.moov.is_none()
            || self.extending
            || r.fragments == 0 && r.states.iter().any(|s| s.initial_count != 0)
        {
            return Err(Error::Invalid("not at a padding boundary"));
        }
        r.discarded
            .checked_add(r.pos)
            .and_then(|x| x.checked_add(data.end))
            .ok_or(Error::Limit)?;
        self.release();
        self.reader.discarded += data.end;
        Ok(())
    }
}

impl FragmentPacketCheckpoint {
    /// The two half-open byte ranges read by [Self::reopen], in order.
    pub fn ranges(&self) -> [std::ops::Range<u64>; 2] {
        [0..self.init_end, self.start.offset()..self.end]
    }

    /// Track ID and zero-based physical index of the next packet.
    pub fn next_sample(&self) -> (u32, usize) {
        (self.next.track, self.next.index)
    }

    /// Open a new bounded reader with the original frame, index and window
    /// limits. The source must be unchanged. A failed read leaves this
    /// bookmark reusable and publishes no partial queue. Continue feeding
    /// bytes at the resulting window's position.
    pub fn reopen(&self, source: &mut (impl Read + Seek)) -> io::Result<FragmentWindow> {
        let invalid = |e| io::Error::new(ErrorKind::InvalidData, e);
        let mut w = FragmentWindow::with_limits(self.limit, self.limits);
        w.reader.storage_cap = self.storage_cap;
        if source.seek(SeekFrom::Start(0))? != 0 {
            return Err(invalid(Error::Invalid("wrong initialization position")));
        }
        w.read_until(self.init_end, source)?;
        let states = &w.reader.states;
        if states.len() != self.start.states.len()
            || !states.iter().zip(&self.start.states).all(|(a, b)| {
                (
                    a.id,
                    a.handler,
                    a.timescale,
                    a.duration,
                    &a.kinds,
                    a.defaults,
                    a.initial_count,
                ) == (
                    b.id,
                    b.handler,
                    b.timescale,
                    b.duration,
                    &b.kinds,
                    b.defaults,
                    b.initial_count,
                )
            })
            || w.reader.moov.is_none()
            || w.reader.fragments != 0
        {
            return Err(invalid(Error::Invalid("changed initialization")));
        }
        if self.start.fragments != 0 || self.start.offset() != self.init_end {
            let mut start = self.start.clone();
            start.owner = w.owner.clone();
            w.restore(&start).map_err(invalid)?;
        }
        if source.seek(SeekFrom::Start(self.start.offset()))? != self.start.offset() {
            return Err(invalid(Error::Invalid("wrong fragment position")));
        }
        w.read_until(self.end, source)?;
        if self.sealed {
            w.finish().map_err(invalid)?;
        }
        for _ in 0..self.consumed {
            w.next_packet().ok_or_else(|| invalid(Error::Truncated))?;
        }
        if w.next_identity().map_err(invalid)? != self.next {
            return Err(invalid(Error::Invalid("changed fragment packet")));
        }
        Ok(w)
    }
}
