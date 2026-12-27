// SPDX-License-Identifier: LGPL-3.0-or-later
//! Bounded, forward-only demuxer. Keep initialization bytes and at most
//! one live fragment. Never make absolute tfhd offsets local to a segment.
use super::{Error, FragmentPacket, FragmentReader, FragmentStatus, Result, SequenceLimits, State};
use std::sync::Arc;

/// A packet boundary captured after draining a complete fragment. Holds
/// clocks and track descriptions, no compressed bytes or decoder state.
#[derive(Clone)]
pub struct FragmentCheckpoint {
    owner: Arc<()>,
    offset: usize,
    states: Vec<State>,
    previous: Option<usize>,
    fragments: usize,
    media: usize,
    extents: usize,
}

impl FragmentCheckpoint {
    /// Seek the same byte source here before resuming after restore.
    pub fn offset(&self) -> u64 {
        self.offset as u64
    }
}

/// A bounded alternative to [FragmentReader] for physical packets.
///
/// The input window must fit initialization through moov and one complete
/// fragment including its referenced media. A populated initial table and
/// its media are retained through the first fragment. [Self::push] stops
/// on ready packets, so even a much larger caller buffer is accepted in
/// parts. Drain [Self::next_packet] to None before pushing the suffix.
///
/// [Self::finish] checks physical clocks and declared durations. Discarded
/// media cannot be replayed or sorted into a full presentation index here.
/// For complete composition validation and in-memory seeking use
/// [FragmentReader], or retain a seekable source and use checkpoints.
pub struct FragmentWindow {
    reader: FragmentReader,
    limit: usize,
    owner: Arc<()>,
}

impl FragmentWindow {
    pub fn new(max_window_bytes: usize) -> Self {
        Self::with_limits(max_window_bytes, SequenceLimits::default())
    }

    /// Frame limits cover the whole stream. Index charges are released
    /// with the corresponding fragment. The byte window bounds compressed
    /// input separately from parser structures and caller-held checkpoints.
    pub fn with_limits(max_window_bytes: usize, limits: SequenceLimits) -> Self {
        Self {
            reader: FragmentReader::with_limits(usize::MAX, limits),
            limit: max_window_bytes,
            owner: Arc::new(()),
        }
    }

    /// Logical byte position including all previously released fragments.
    pub fn position(&self) -> u64 {
        (self.reader.discarded + self.reader.file.len()) as u64
    }

    pub fn buffered_bytes(&self) -> usize {
        self.reader.file.len()
    }

    pub fn status(&self) -> Result<FragmentStatus> {
        self.reader.status()
    }

    /// Append a prefix of the supplied bytes. Returns the number consumed.
    /// Zero with nonempty input means ready packets must be drained first.
    pub fn push(&mut self, chunk: &[u8]) -> Result<usize> {
        self.status()?;
        if self.reader.sealed {
            return Err(Error::Invalid("closed fragment stream"));
        }
        let result = self.append(chunk);
        self.reader.error = result.as_ref().err().copied();
        result
    }

    fn append(&mut self, chunk: &[u8]) -> Result<usize> {
        let mut used = 0;
        while used < chunk.len() && self.reader.ready == 0 {
            self.release();
            let r = &mut self.reader;
            let tail = &r.file[r.pos..];
            // Stop at a box boundary, including when its extended length
            // is split across pushes. Never copy the caller's whole chunk.
            let end = if tail.len() < 8 {
                r.pos.checked_add(8).ok_or(Error::Limit)?
            } else if tail[..4] == [0, 0, 0, 1] && tail.len() < 16 {
                r.pos.checked_add(16).ok_or(Error::Limit)?
            } else if tail[..4] == [0; 4] {
                // The final open-ended box stays private until EOF.
                self.limit
            } else {
                super::header(tail, r.pos, self.limit, false)?.1.end
            };
            let n = (chunk.len() - used).min(end.min(self.limit) - r.file.len());
            if n == 0 {
                return Err(Error::Limit);
            }
            let new_len = r.file.len() + n;
            r.discarded.checked_add(new_len).ok_or(Error::Limit)?;
            if r.file.capacity() < new_len {
                let target = new_len
                    .max(r.file.capacity().saturating_mul(2))
                    .min(self.limit);
                r.file
                    .try_reserve_exact(target - r.file.len())
                    .map_err(|_| Error::Limit)?;
            }
            r.file.extend_from_slice(&chunk[used..used + n]);
            used += n;
            r.scan(false, self.limit)?;
            if r.pending
                .back()
                .is_some_and(|v| v.end - r.discarded > self.limit)
            {
                return Err(Error::Limit);
            }
            if r.pos < r.file.len()
                && r.file.len() == self.limit
                && r.file[r.pos..].get(..4) != Some(&[0; 4])
            {
                return Err(Error::Limit);
            }
        }
        Ok(used)
    }

    /// Recycle the previous fragment once no outstanding borrow can refer
    /// to its bytes. Never erase an incomplete moof or any of its media.
    fn release(&mut self) {
        let r = &mut self.reader;
        if r.fragments != 0 && r.queue.is_empty() && r.pending.is_empty() && r.file.len() == r.pos {
            let keep = r.moov.as_ref().expect("initialized fragment").end;
            r.discarded += r.pos - keep;
            r.pos = keep;
            r.file.truncate(keep);
            r.index_bytes = 0;
            r.prefix.clear();
        }
    }

    pub fn next_packet(&mut self) -> Option<FragmentPacket<'_>> {
        if self.reader.ready == 0 {
            self.release();
            return None;
        }
        self.reader.next_packet()
    }

    /// Confirm physical end of input. On [Error::Truncated] append more
    /// bytes and retry. A size-zero final mdat can return Ready here.
    pub fn finish(&mut self) -> Result<FragmentStatus> {
        self.reader.check_end()?;
        self.reader.sealed = true;
        self.release();
        self.status()
    }

    /// Save the next byte position and cumulative clock/limit state after
    /// a complete fragment. This does not assert codec random access.
    pub fn checkpoint(&self) -> Result<FragmentCheckpoint> {
        let r = &self.reader;
        r.status()?;
        if r.fragments == 0
            || !r.pending.is_empty()
            || !r.queue.is_empty()
            || r.pos != r.file.len()
            || r.final_box
            || r.sealed
        {
            return Err(Error::Invalid("not at a drained fragment boundary"));
        }
        Ok(FragmentCheckpoint {
            owner: Arc::clone(&self.owner),
            offset: r.discarded + r.pos,
            states: r.states.clone(),
            previous: r.previous,
            fragments: r.fragments,
            media: r.media,
            extents: r.extents,
        })
    }

    /// Restore the packet reader only. Reposition the source separately
    /// and supply identical bytes from [FragmentCheckpoint::offset].
    /// Decoder users must also honor sync points and any required preroll.
    pub fn restore(&mut self, checkpoint: &FragmentCheckpoint) -> Result<()> {
        if !Arc::ptr_eq(&self.owner, &checkpoint.owner) {
            return Err(Error::Invalid("unrelated fragment checkpoint"));
        }
        let r = &mut self.reader;
        let keep = r.moov.as_ref().expect("same initialized reader").end;
        r.file.truncate(keep);
        r.pos = keep;
        r.discarded = checkpoint.offset - keep;
        r.states.clone_from(&checkpoint.states);
        r.previous = checkpoint.previous;
        r.fragments = checkpoint.fragments;
        r.media = checkpoint.media;
        r.extents = checkpoint.extents;
        r.prefix.clear();
        r.pending.clear();
        r.queue.clear();
        r.index_bytes = 0;
        r.ready = 0;
        r.final_box = false;
        r.error = None;
        r.sealed = false;
        Ok(())
    }
}
