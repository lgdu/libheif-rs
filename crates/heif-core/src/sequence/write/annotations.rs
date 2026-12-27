// SPDX-License-Identifier: LGPL-3.0-or-later
use super::{Error, MAX_PACKET, Result, SequenceMuxer, Writer, mux::Track};
use crate::{
    AuxiliaryOptions, Boxes, TrackMetadata,
    annotations::terminated,
    item::annotations::TRACK_URI,
    sequence::annotations::{MAX_CELLS, MAX_STREAMS},
};
use std::collections::BTreeSet;

mod fragment;
mod recovery;
pub(super) use fragment::FragmentAux;
pub(super) use recovery::Recovery;

pub(super) struct Pending {
    header: Writer,
    description: Option<Writer>,
    streams: Vec<Stream>,
    interleaved: bool,
}

struct Stream {
    kind: [u8; 4],
    parameter: u32,
    sizes: Vec<u8>,
    data: Vec<u8>,
    offsets: Vec<u32>,
}

impl Stream {
    fn new(kind: [u8; 4], parameter: u32) -> Self {
        Self {
            kind,
            parameter,
            sizes: Vec::new(),
            data: Vec::new(),
            offsets: Vec::new(),
        }
    }
    fn push(&mut self, data: &[u8], budget: &mut usize) -> Result<()> {
        *budget = budget.checked_sub(data.len()).ok_or(Error::Limit)?;
        self.sizes
            .push(u8::try_from(data.len()).map_err(|_| Error::Limit)?);
        self.data.extend_from_slice(data);
        Ok(())
    }
    fn tables(&self, w: &mut Writer) {
        let typed = self.kind != [0; 4] || self.parameter != 0;
        for kind in [b"saiz", b"saio"] {
            let pos = w.start(kind);
            w.u32(u32::from(typed));
            if typed {
                w.0.extend(self.kind);
                w.u32(self.parameter);
            }
            if kind == b"saiz" {
                let fixed = if self.sizes.iter().all(|&n| n == self.sizes[0]) {
                    self.sizes[0]
                } else {
                    0
                };
                w.0.push(fixed);
                w.u32(self.sizes.len() as u32);
                if fixed == 0 {
                    w.0.extend(&self.sizes);
                }
            } else {
                w.u32(self.offsets.len() as u32);
                for &offset in &self.offsets {
                    w.u32(offset);
                }
            }
            w.end(pos);
        }
    }
}

fn track_id(w: &mut Writer, id: &str) -> Result<()> {
    if id.len() >= MAX_PACKET {
        return Err(Error::Limit);
    }
    let packet = terminated(id)?;
    let meta = w.start(b"meta");
    w.u32(0);
    let handler = w.start(b"hdlr");
    w.0.extend([0; 8]);
    w.0.extend(b"meta");
    w.0.extend([0; 13]);
    w.end(handler);
    let ii = w.start(b"iinf");
    w.u32(0);
    w.u16(1);
    let entry = w.start(b"infe");
    w.u32(2 << 24);
    w.u16(1);
    w.u16(0);
    w.0.extend(b"uri \0");
    w.0.extend(terminated(TRACK_URI)?);
    w.end(entry);
    w.end(ii);
    let iloc = w.start(b"iloc");
    w.u32(1 << 24);
    for n in [0x4400, 1, 1, 1, 0, 1] {
        w.u16(n);
    }
    w.u32(0);
    w.u32(packet.len() as u32);
    w.end(iloc);
    w.leaf(b"idat", &packet);
    w.end(meta);
    Ok(())
}

// Only called with offsets into the muxer's own, completed sample tables.
fn field(w: &Writer, at: usize) -> usize {
    u32::from_be_bytes(w.0[at..at + 4].try_into().unwrap()) as usize
}

impl Track {
    fn count(&self) -> usize {
        field(&self.media, self.stco + 12)
    }
    fn stsd(&self) -> std::ops::Range<usize> {
        let start = self.close[0] + 8;
        start..start + field(&self.media, start)
    }
}

impl SequenceMuxer {
    /// Set annotations for an existing visual, auxiliary or URI track.
    /// A successful call replaces that track's pending metadata atomically.
    pub fn set_track_metadata(
        &mut self,
        id: u32,
        meta: &TrackMetadata,
        options: AuxiliaryOptions,
    ) -> Result<()> {
        let t = id
            .checked_sub(1)
            .and_then(|i| self.tracks.get_mut(i as usize))
            .ok_or(Error::Missing("track ID"))?;
        let n = t.count();
        let streams = encode_streams(meta, n)?;
        if options.require_timestamps
            && (meta.samples.is_empty() || meta.samples.iter().any(|s| s.timestamp.is_none()))
        {
            return Err(Error::Missing("sample TAI"));
        }
        if options.require_content_ids
            && (meta.samples.is_empty() || meta.samples.iter().any(|s| s.content_id.is_none()))
        {
            return Err(Error::Missing("sample GIMI"));
        }
        let mut header = Writer(Vec::new());
        if let Some(id) = &meta.content_id {
            track_id(&mut header, id)?;
        }
        let mut description = None;
        if !meta.clocks.is_empty() {
            let range = t.stsd();
            if field(&t.media, range.start + 12) != meta.clocks.len() {
                return Err(Error::Invalid("clock count"));
            }
            let mut w = Writer(Vec::new());
            w.0.extend_from_slice(&t.media.0[range.start..range.start + 16]);
            for (entry, clock) in
                Boxes::new(&t.media.0[range.start + 16..range.end]).zip(&meta.clocks)
            {
                let entry = entry?;
                let pos = w.start(&entry.kind);
                w.0.extend_from_slice(entry.payload);
                if let Some(c) = clock {
                    w.leaf(b"taic", &c.encode()?);
                }
                w.end(pos);
            }
            w.end(0);
            description = Some(w);
        }
        t.annotations = Some(Pending {
            header,
            description,
            streams,
            interleaved: options.interleaved,
        });
        Ok(())
    }
}

// Each emitted chunk holds one sample. Visit chunks in reverse physical
// order so the original mdat can grow in place without copying the cover.
fn interleave(out: &mut Writer, tracks: &mut [Track], mut shift: usize) {
    let mut end = out.0.len();
    out.0.resize(end + shift, 0);
    let mut remaining = tracks.iter().map(Track::count).collect::<Vec<_>>();
    while shift > 0 {
        let (start, k, at) = tracks
            .iter()
            .enumerate()
            .filter(|(k, _)| remaining[*k] > 0)
            .map(|(k, t)| {
                let at = t.stco + 12 + 4 * remaining[k];
                (field(&t.media, at), k, at)
            })
            .max()
            .expect("auxiliary data is attached to a sample");
        let t = &mut tracks[k];
        remaining[k] -= 1;
        out.0.copy_within(start..end, start + shift);
        end = start;
        t.media.patch(at, start + shift);
        if let Some(a) = t.annotations.as_mut().filter(|a| a.interleaved) {
            for stream in a.streams.iter_mut().rev() {
                let len = stream.sizes[remaining[k]] as usize;
                shift -= len;
                let offset = start + shift;
                let from = stream.data.len() - len;
                out.0[offset..offset + len].copy_from_slice(&stream.data[from..]);
                stream.data.truncate(from);
                stream.offsets.push(offset as u32);
            }
        }
    }
}

pub(super) fn write(out: &mut Writer, tracks: &mut [Track]) -> Result<()> {
    let mut extra = 0usize;
    let mut shift = 0;
    for a in tracks.iter().filter_map(|t| t.annotations.as_ref()) {
        for s in &a.streams {
            extra = extra.checked_add(s.data.len()).ok_or(Error::Limit)?;
            if a.interleaved {
                shift += s.data.len();
            }
        }
    }
    if extra > u32::MAX as usize - out.0.len() {
        return Err(Error::Limit);
    }
    out.0.try_reserve(extra).map_err(|_| Error::Limit)?;
    if shift > 0 {
        interleave(out, tracks, shift);
    }
    for t in tracks {
        let Some(a) = t.annotations.take() else {
            continue;
        };
        t.header.0.extend(a.header.0);
        for mut stream in a.streams {
            if a.interleaved {
                // Leading missing samples precede the first shift.
                let missing = stream.sizes.len() - stream.offsets.len();
                for i in (0..missing).rev() {
                    stream
                        .offsets
                        .push(field(&t.media, t.stco + 16 + 4 * i) as u32);
                }
                stream.offsets.reverse();
            } else {
                stream.offsets.push(out.0.len() as u32);
                out.0.extend_from_slice(&stream.data);
            }
            stream.tables(&mut t.media);
        }
        if let Some(desc) = a.description {
            t.media.0.splice(t.stsd(), desc.0);
        }
        for pos in t.close {
            t.media.end(pos);
        }
    }
    Ok(())
}

fn encode_streams(meta: &TrackMetadata, n: usize) -> Result<Vec<Stream>> {
    if meta.extra.len() > MAX_STREAMS || n * meta.extra.len() > MAX_CELLS {
        return Err(Error::Limit);
    }
    if !meta.samples.is_empty() && meta.samples.len() != n {
        return Err(Error::Invalid("sample annotation count"));
    }
    let mut budget = MAX_PACKET;
    let mut streams = Vec::new();
    if meta.samples.iter().any(|s| s.timestamp.is_some()) {
        let mut stream = Stream::new(*b"stai", 0);
        for s in &meta.samples {
            let packet = s.timestamp.map(|t| t.to_packet());
            stream.push(packet.as_ref().map_or(&[][..], |p| &p[..]), &mut budget)?;
        }
        streams.push(stream);
    }
    if meta.samples.iter().any(|s| s.content_id.is_some()) {
        let mut stream = Stream::new(*b"suid", 0);
        for s in &meta.samples {
            if s.content_id.as_ref().is_some_and(|v| v.len() >= 255) {
                return Err(Error::Limit);
            }
            let packet = s
                .content_id
                .as_deref()
                .map(terminated)
                .transpose()?
                .unwrap_or_default();
            stream.push(&packet, &mut budget)?;
        }
        streams.push(stream);
    }
    let mut keys = BTreeSet::new();
    for raw in &meta.extra {
        if raw.samples.len() != n
            || matches!(&raw.kind, b"stai" | b"suid") && raw.parameter == 0
            || !keys.insert((raw.kind, raw.parameter))
        {
            return Err(Error::Invalid("auxiliary stream"));
        }
        let mut stream = Stream::new(raw.kind, raw.parameter);
        for bytes in &raw.samples {
            stream.push(bytes, &mut budget)?;
        }
        streams.push(stream);
    }
    if streams.len() > MAX_STREAMS || n * streams.len() > MAX_CELLS {
        return Err(Error::Limit);
    }
    Ok(streams)
}

mod edit;
