// SPDX-License-Identifier: LGPL-3.0-or-later
//! Packet locations for seekable, callback-backed C movie input. Media
//! offsets are in the caller's file, never in the compact header snapshot.
use super::{Error, Flat, Range, Result, SequenceMovie, SequenceSample};
use crate::sequence::{MixedTrack, SequenceLimits, SequenceTrack, composition, tracks};
use std::sync::Arc;

struct Packet {
    range: Range<usize>,
    duration: u32,
    description: u32,
    sync: bool,
}

struct Lane {
    id: u32,
    chunks: Vec<usize>,
    packets: Vec<Packet>,
}

/// The C reader owns the header. No payload, placeholder data or sparse
/// allocation is retained. The selected track borrows the same header.
#[doc(hidden)]
pub struct ReaderPacketIndex {
    header: Arc<Vec<u8>>,
    lanes: Vec<Lane>,
    allocated: usize,
}

impl ReaderPacketIndex {
    pub fn new(
        header: Arc<Vec<u8>>,
        media: &[Range<usize>],
        limits: SequenceLimits,
    ) -> Result<Self> {
        let movie = SequenceMovie::parse_with_limits(&header, limits)?;
        if !movie.media.is_empty()
            || movie.is_fragmented()
            || media.is_empty()
            || media.iter().any(Range::is_empty)
            || media.windows(2).any(|p| p[0].end > p[1].start)
        {
            return Err(Error::Invalid("callback media extents"));
        }
        let mut lanes = Vec::new();
        let mut allocated = 0usize;
        for t in movie.tracks() {
            t.local()?;
            if !matches!(&t.handler, b"pict" | b"vide" | b"auxv")
                || t.descriptions().is_empty()
                || t.descriptions()
                    .iter()
                    .any(|d| !matches!(&d.kind, b"hvc1" | b"av01"))
            {
                return Err(Error::Unsupported("callback sample description"));
            }
            let mut flat = Flat::with_extent(
                &[],
                media.last().unwrap().end,
                t.table,
                t.descriptions().len(),
            )?;
            let mut packets = Vec::new();
            let mut chunks = Vec::new();
            allocated = allocated
                .checked_add(flat.count * size_of::<Packet>() + flat.chunks * size_of::<usize>())
                .ok_or(Error::Limit)?;
            if limits.max_index_bytes != 0 && allocated as u64 > limits.max_index_bytes {
                return Err(Error::Limit);
            }
            packets
                .try_reserve_exact(flat.count)
                .map_err(|_| Error::Limit)?;
            chunks
                .try_reserve_exact(flat.chunks)
                .map_err(|_| Error::Limit)?;
            while flat.remaining != 0 {
                if flat.in_chunk == 0 {
                    chunks.push(packets.len());
                }
                let (range, sync) = flat.next_extent(Some(media))?;
                if flat.unordered {
                    return Err(Error::Unsupported("non-monotone callback chunks"));
                }
                packets.push(Packet {
                    range,
                    sync,
                    duration: flat.delta,
                    description: flat.description,
                });
            }
            flat.finish()?;
            if flat.dts != t.duration {
                return Err(Error::Invalid("media duration or sample count"));
            }
            lanes.push(Lane {
                id: t.id,
                chunks,
                packets,
            });
        }
        let index = Self {
            header: header.clone(),
            lanes,
            allocated,
        };
        // Check dimensions, roles, composition and independent switches
        // before the caller can request even a single packet.
        for t in movie.tracks() {
            index.timing_view(&movie, t.id)?;
        }
        Ok(index)
    }

    pub fn allocated_bytes(&self) -> usize {
        self.allocated
    }
    fn lane(&self, id: u32) -> Result<&Lane> {
        self.lanes
            .iter()
            .find(|t| t.id == id)
            .ok_or(Error::Missing("reader track"))
    }
    pub fn chunks(&self, id: u32) -> Result<&[usize]> {
        Ok(&self.lane(id)?.chunks)
    }
    pub fn count(&self, id: u32) -> Result<usize> {
        Ok(self.lane(id)?.packets.len())
    }
    pub fn packet(&self, id: u32, i: usize) -> Result<(&Range<usize>, u32)> {
        let p = self
            .lane(id)?
            .packets
            .get(i)
            .ok_or(Error::Missing("reader packet"))?;
        Ok((&p.range, p.duration))
    }
    /// Resolve descriptions and presentation timing only. Packet bytes
    /// are empty in this view. Read them via packet() at the point of push.
    pub fn timing_view<'a>(&self, movie: &SequenceMovie<'a>, id: u32) -> Result<MixedTrack<'a>> {
        if !std::ptr::eq(movie.file, self.header.as_slice()) && movie.file != self.header.as_slice()
        {
            return Err(Error::Invalid("reader header"));
        }
        tracks::reader(movie, id, self)
    }

    pub(in crate::sequence) fn samples<'a>(
        &self,
        t: &SequenceTrack<'a>,
    ) -> Result<(Vec<SequenceSample<'a>>, composition::Composition)> {
        let lane = self.lane(t.id)?;
        let mut out = Vec::new();
        out.try_reserve_exact(lane.packets.len())
            .map_err(|_| Error::Limit)?;
        let mut dts = 0;
        for p in &lane.packets {
            out.push(SequenceSample {
                bytes: &[],
                dts,
                decode_duration: p.duration,
                pts: dts,
                duration: p.duration,
                is_sync: p.sync,
                description_index: p.description,
            });
            dts += u64::from(p.duration);
        }
        let order = composition::parse(t.table, t.descriptions(), &mut out, t.duration, true)?;
        Ok((out, order))
    }
}

/// The packet and its resource reservation are released together immediately
/// after the native decoder has consumed the bytes.
#[doc(hidden)]
pub trait PacketSource: Send + Sync + std::fmt::Debug {
    fn load(&self, track: u32, index: usize) -> Result<Box<dyn AsRef<[u8]>>>;
}

#[doc(hidden)]
pub enum PacketData<'a> {
    Borrowed(&'a [u8]),
    Owned(Box<dyn AsRef<[u8]>>),
}
impl std::ops::Deref for PacketData<'_> {
    type Target = [u8];
    fn deref(&self) -> &Self::Target {
        match self {
            Self::Borrowed(v) => v,
            Self::Owned(v) => v.as_ref().as_ref(),
        }
    }
}

impl ReaderPacketIndex {
    /// Bind an external packet supplier to the verified physical sample
    /// numbers. It never sees display indices, even across a decoder switch.
    pub fn streaming_track<'a>(
        &self,
        movie: &SequenceMovie<'a>,
        id: u32,
        source: Arc<dyn PacketSource>,
    ) -> Result<MixedTrack<'a>> {
        let mut track = self.timing_view(movie, id)?;
        for t in [&mut track.alpha, &mut track.depth].into_iter().flatten() {
            t.reader = Some((source.clone(), 0));
        }
        track.reader = Some((source, 0));
        Ok(track)
    }
}

impl<'a, E> crate::sequence::VisualTrack<'a, E> {
    #[doc(hidden)]
    pub fn packet_data(&self, index: usize) -> Result<PacketData<'a>> {
        let sample = self
            .samples
            .get(index)
            .ok_or(Error::Invalid("sample index"))?;
        if let Some((reader, base)) = &self.reader {
            let data = PacketData::Owned(
                reader.load(self.id, base.checked_add(index).ok_or(Error::Limit)?)?,
            );
            if data.is_empty() || data.len() > super::MAX_PACKET {
                return Err(Error::Invalid("reader packet length"));
            }
            Ok(data)
        } else {
            Ok(PacketData::Borrowed(sample.bytes))
        }
    }
}
