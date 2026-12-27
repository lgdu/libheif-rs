// SPDX-License-Identifier: LGPL-3.0-or-later
use super::{
    Boxes, Error, MAX_PACKET, Reader, Result, SequenceMovie, full, index_with_chunks, optional,
    table_required,
};
use crate::{TaiClockInfo, TaiTimestamp, annotations::string, item::annotations::track_id};
use std::collections::BTreeMap;

pub(super) const MAX_STREAMS: usize = 32;
pub(super) const MAX_CELLS: usize = 4_000_000;

/// A physical sample's standard auxiliary fields. None has zero encoded size.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SampleMetadata {
    pub timestamp: Option<TaiTimestamp>,
    pub content_id: Option<String>,
}

/// Opaque saiz/saio stream. An empty payload represents an absent value.
/// Each payload is limited to 255 bytes by saiz.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuxiliaryStream {
    pub kind: [u8; 4],
    pub parameter: u32,
    pub samples: Vec<Vec<u8>>,
}

/// Track ID, clocks in description order and metadata in decode order.
/// For writing, an empty clocks or samples vector omits those fields.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TrackMetadata {
    pub content_id: Option<String>,
    pub clocks: Vec<Option<TaiClockInfo>>,
    pub samples: Vec<SampleMetadata>,
    pub extra: Vec<AuxiliaryStream>,
}

/// By default, missing fields are allowed and streams are stored contiguously.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct AuxiliaryOptions {
    pub require_timestamps: bool,
    pub require_content_ids: bool,
    /// Place auxiliary packets immediately before their individual media samples.
    pub interleaved: bool,
}

type Key = ([u8; 4], u32);
#[derive(Default)]
struct Pair<'a> {
    wide: bool,
    sizes: Option<&'a [u8]>,
    offsets: Option<&'a [u8]>,
}

fn streams(table: &[u8]) -> Result<BTreeMap<Key, Pair<'_>>> {
    let mut pairs = BTreeMap::<Key, Pair>::new();
    for b in Boxes::new(table) {
        let b = b?;
        let size = match &b.kind {
            b"saiz" => true,
            b"saio" => false,
            _ => continue,
        };
        let mut r = Reader(b.payload);
        let (v, flags) = r.full(u8::from(!size), 1)?;
        let key = if flags == 1 {
            (r.fourcc()?, r.uint(4)? as u32)
        } else {
            ([0; 4], 0)
        };
        let pair = pairs.entry(key).or_default();
        if !size {
            pair.wide = v == 1;
        }
        let slot = if size {
            &mut pair.sizes
        } else {
            &mut pair.offsets
        };
        if slot.replace(r.0).is_some() {
            return Err(Error::Invalid("duplicate sample auxiliary table"));
        }
        if pairs.len() > MAX_STREAMS {
            return Err(Error::Limit);
        }
    }
    if pairs
        .values()
        .any(|p| p.sizes.is_none() || p.offsets.is_none())
    {
        return Err(Error::Invalid("unpaired sample auxiliary tables"));
    }
    Ok(pairs)
}

impl super::SequenceTrack<'_> {
    /// List the auxiliary stream FourCCs and parameters without loading media.
    /// An untyped stream uses the all-zero key.
    pub fn auxiliary_types(&self) -> Result<Vec<([u8; 4], u32)>> {
        Ok(streams(self.table)?.into_keys().collect())
    }
}

impl SequenceMovie<'_> {
    /// Read content identification and clocks without allocating a metadata
    /// record for every physical sample. The two sample vectors remain empty.
    pub fn track_header_metadata(&self, id: u32) -> Result<TrackMetadata> {
        let t = self.track(id).ok_or(Error::Missing("track ID"))?;
        t.local()?;
        let content_id = optional(t.trak, b"meta")?
            .map(|m| track_id(self.file, m))
            .transpose()?
            .flatten();
        let mut clocks = Vec::new();
        let mut entries = full(table_required(t.table, b"stsd")?)?;
        entries.uint(4)?;
        for entry in Boxes::new(entries.0) {
            let entry = entry?;
            let skip = match &entry.kind {
                b"av01" | b"hvc1" | b"avc1" | b"vvc1" | b"hev1" | b"mjpg" | b"j2ki" | b"uncv" => 78,
                b"urim" => 8,
                _ => return Err(Error::Unsupported("annotation sample entry")),
            };
            let children = entry.payload.get(skip..).ok_or(Error::Truncated)?;
            clocks.push(
                optional(children, b"taic")?
                    .map(TaiClockInfo::parse)
                    .transpose()?,
            );
        }
        Ok(TrackMetadata {
            content_id,
            clocks,
            ..Default::default()
        })
    }

    /// Resolve track-level information independently of the image decoder.
    /// Validates every nonempty auxiliary range against a local mdat.
    pub fn track_metadata(&self, id: u32) -> Result<TrackMetadata> {
        let TrackMetadata {
            content_id, clocks, ..
        } = self.track_header_metadata(id)?;
        let t = self.track(id).ok_or(Error::Missing("track ID"))?;
        let pairs = streams(t.table)?;
        let mut chunks = Vec::new();
        let n = if pairs.is_empty() {
            self.sample_iter(id)?.len()
        } else {
            if self.is_fragmented() {
                return Err(Error::Unsupported("fragment auxiliary offsets"));
            }
            index_with_chunks(self.file, &self.media, t.table, clocks.len(), |start| {
                chunks.push(start)
            })?
            .len()
        };
        if pairs.len() * n > MAX_CELLS {
            return Err(Error::Limit);
        }
        let mut samples = vec![SampleMetadata::default(); n];
        let mut extra = Vec::new();
        let mut budget = MAX_PACKET;
        for ((kind, parameter), pair) in pairs {
            let mut sizes = Reader(pair.sizes.ok_or(Error::Missing("saiz"))?);
            let fixed = sizes.uint(1)?;
            let count = sizes.uint(4)?;
            if count > n || sizes.0.len() != if fixed == 0 { count } else { 0 } {
                return Err(Error::Invalid("saiz count"));
            }
            let mut offsets = Reader(pair.offsets.ok_or(Error::Missing("saio"))?);
            let num = offsets.uint(4)?;
            if num != 1 && num != chunks.len() && !(num == 0 && count == 0) {
                return Err(Error::Invalid("saio count"));
            }
            let width = if pair.wide { 8 } else { 4 };
            if offsets.0.len() != num * width {
                return Err(Error::Invalid("saio offsets"));
            }
            let opaque = parameter != 0 || !matches!(&kind, b"stai" | b"suid");
            let mut raw = Vec::new();
            let mut pos = 0usize;
            let mut chunk = 0;
            for (i, sample) in samples.iter_mut().take(count).enumerate() {
                if chunk < num && chunks[chunk] == i {
                    pos = offsets.uint(width)?;
                    chunk += 1;
                }
                let size = if fixed == 0 { sizes.uint(1)? } else { fixed };
                let data = if size == 0 {
                    &[][..]
                } else {
                    budget = budget.checked_sub(size).ok_or(Error::Limit)?;
                    let end = pos.checked_add(size).ok_or(Error::Limit)?;
                    let j = self.media.partition_point(|m| m.end <= pos);
                    if !self
                        .media
                        .get(j)
                        .is_some_and(|m| m.start <= pos && end <= m.end)
                    {
                        return Err(Error::Invalid("auxiliary extent outside mdat"));
                    }
                    let data = &self.file[pos..end];
                    pos = end;
                    data
                };
                if opaque {
                    raw.push(data.to_vec());
                } else if !data.is_empty() {
                    if &kind == b"stai" {
                        sample.timestamp = Some(TaiTimestamp::from_packet(data)?);
                    } else {
                        let mut r = Reader(data);
                        sample.content_id = Some(string(&mut r)?.to_owned());
                        r.end()?;
                    }
                }
            }
            if opaque {
                raw.resize_with(n, Vec::new);
                extra.push(AuxiliaryStream {
                    kind,
                    parameter,
                    samples: raw,
                });
            }
        }
        Ok(TrackMetadata {
            content_id,
            clocks,
            samples,
            extra,
        })
    }
}
