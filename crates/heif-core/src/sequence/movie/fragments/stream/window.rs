// SPDX-License-Identifier: LGPL-3.0-or-later
//! Bounded, forward-only demuxer. Keep initialization bytes and at most
//! one live fragment group. Never make absolute tfhd offsets local to a segment.
use super::{Error, FragmentPacket, FragmentReader, FragmentStatus, Result, SequenceLimits, State};
use crate::sequence::{MixedTrack, SequenceMovie, SequenceTrack};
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
    read_in_group: bool,
    extending: bool,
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
            read_in_group: false,
            extending: false,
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
        let result = self.append(chunk, 0);
        self.reader.error = result.as_ref().err().copied();
        result
    }

    /// Keep the current, unread packets while appending one more fragment
    /// within the same input and index limits. Use when a closed GOP or its
    /// synchronized auxiliary samples span several fragments. Repeat with
    /// the remaining input until the next complete fragment has arrived.
    /// Check [Self::group_ready] before opening the group.
    pub fn extend_group(&mut self, chunk: &[u8]) -> Result<usize> {
        self.status()?;
        if self.reader.sealed || self.reader.ready == 0 || self.read_in_group {
            return Err(Error::Invalid("no unread fragment group"));
        }
        let already = self.reader.ready;
        let result = self.append(chunk, already);
        // A complete styp/free box is not the next media fragment.
        if !chunk.is_empty() {
            self.extending = self.reader.ready == already;
        }
        self.reader.error = result.as_ref().err().copied();
        result
    }

    fn append(&mut self, chunk: &[u8], already: usize) -> Result<usize> {
        let mut used = 0;
        while used < chunk.len() && self.reader.ready == already {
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
            self.read_in_group = false;
            self.extending = false;
        }
    }

    /// Start or continue a physical read. After consuming a packet the
    /// group can only be drained as packets, even during an extension.
    pub fn next_packet(&mut self) -> Option<FragmentPacket<'_>> {
        if self.reader.ready == 0 {
            self.release();
            return None;
        }
        self.read_in_group = true;
        self.reader.next_packet()
    }

    fn directory(&self) -> Result<SequenceMovie<'_>> {
        self.status()?;
        let r = &self.reader;
        let init = r.moov.clone().ok_or(Error::Truncated)?;
        SequenceMovie::initial(&r.file, &r.file[init], true, r.limits)
    }

    /// Inspect track IDs, references and codec configurations after moov.
    /// No sample tables or media data are copied.
    pub fn tracks(&self) -> Result<Vec<SequenceTrack<'_>>> {
        Ok(self.directory()?.tracks)
    }

    /// True for a complete group that has not been partially read.
    pub fn group_ready(&self) -> bool {
        let r = &self.reader;
        !self.read_in_group
            && !self.extending
            && r.error.is_none()
            && r.ready != 0
            && r.ready == r.queue.len()
            && r.pending.is_empty()
            && r.pos == r.file.len()
    }

    /// Open the unread media as one independently decodable group. The
    /// returned timestamps are group-local, before edits. The first tuple
    /// element is the absolute decode timestamp of the first color packet.
    /// Add that base to composition_time for the signed physical PTS.
    ///
    /// All requested picture and auxiliary tracks must start on a common
    /// random access boundary. Close the decoder before [Self::discard_group].
    /// For unaligned cuts append more fragments from an earlier checkpoint.
    pub fn visual_group(&self, id: u32) -> Result<(u64, MixedTrack<'_>)> {
        if !self.group_ready() {
            return Err(Error::Invalid(
                "incomplete or partially read fragment group",
            ));
        }
        let r = &self.reader;
        let mut movie = self.directory()?;
        let main = movie.track(id).ok_or(Error::Missing("track ID"))?;
        if !main.primary() {
            return Err(Error::Unsupported("window requires primary picture track"));
        }
        let (id, scale) = (main.id, main.timescale);
        let base = r
            .queue
            .iter()
            .find(|q| q.id == id)
            .ok_or(Error::Missing("picture packets"))?
            .dts;
        for t in &mut movie.tracks {
            if t.id != id
                && !t
                    .references()
                    .iter()
                    .any(|e| e.target == id && matches!(&e.kind, b"auxl" | b"thmb"))
            {
                continue;
            }
            t.duration = 0;
            let mut runs = Vec::new();
            for q in r.queue.iter().filter(|q| q.id == t.id) {
                if q.fragment.is_none() || q.index != 0 {
                    return Err(Error::Unsupported("initial or partial sample table"));
                }
                if runs.is_empty()
                    && u128::from(q.dts) * u128::from(scale)
                        != u128::from(base) * u128::from(t.timescale)
                {
                    return Err(Error::Invalid("unaligned fragment clocks"));
                }
                let run = super::super::Run {
                    records: &r.file[q.records.clone()],
                    start: q.offset,
                    ..q.run
                };
                t.offsets |= run.fields & 0x800 != 0;
                for rec in run.records() {
                    let rec = rec?;
                    if rec.offset != i64::from(i32::MIN) {
                        t.duration += u64::from(rec.duration);
                    }
                }
                runs.try_reserve(1).map_err(|_| Error::Limit)?;
                runs.push(run);
            }
            if runs.is_empty() {
                return Err(Error::Missing("auxiliary fragment packets"));
            }
            t.runs = Arc::new(runs);
            t.track_duration = t.movie_ticks(t.duration, movie.timescale)?;
        }
        let track = movie.media_track(id)?;
        for t in [
            Some(&track),
            track.alpha_track(),
            track.depth_track(),
            track.thumbnail_track(),
        ]
        .into_iter()
        .flatten()
        {
            movie
                .track(t.id)
                .ok_or(Error::Missing("track ID"))?
                .check_fragment_starts(t.samples())?;
        }
        Ok((base, track))
    }

    /// Release a complete group including any unselected tracks. A partial
    /// read must be drained normally so that a checkpoint cannot hide it.
    pub fn discard_group(&mut self) -> Result<()> {
        if !self.group_ready() {
            return Err(Error::Invalid("no complete fragment group"));
        }
        self.reader.queue.clear();
        self.reader.ready = 0;
        self.release();
        Ok(())
    }

    /// Confirm physical end of input. On [Error::Truncated] append more
    /// bytes and retry. A size-zero final mdat can return Ready here.
    pub fn finish(&mut self) -> Result<FragmentStatus> {
        self.reader.check_end()?;
        self.reader.sealed = true;
        self.extending = false;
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
        self.read_in_group = false;
        self.extending = false;
        Ok(())
    }
}
