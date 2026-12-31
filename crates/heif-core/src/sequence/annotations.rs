// SPDX-License-Identifier: LGPL-3.0-or-later
use super::{
    Boxes, Error, MAX_PACKET, Reader, Result, SequenceMovie, full, optional, table_required,
};
use crate::{TaiClockInfo, TaiTimestamp, annotations::string, item::annotations::track_id};
use std::collections::{BTreeMap, BTreeSet};
mod auxiliary;
mod recovery;
pub(super) use auxiliary::{Cursor, Layout, Section};
pub(super) use recovery::RecoveryGroup;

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
        let mut types = BTreeSet::from_iter(streams(self.table)?.into_keys());
        for section in &self.side {
            types.extend(streams(section.table)?.into_keys());
            if types.len() > MAX_STREAMS {
                return Err(Error::Limit);
            }
        }
        Ok(types.into_iter().collect())
    }
}

impl<'a> Section<'a> {
    // The flat table may also be the initial section of a hybrid movie.
    pub(super) fn initial(file: &[u8], t: &super::SequenceTrack<'a>) -> Result<Option<Self>> {
        if streams(t.table)?.is_empty() {
            return Ok(None);
        }
        let mut chunks = Vec::new();
        let count = super::cursor::flat_starts(file, t.table, t.descriptions().len(), &mut chunks)?;
        Ok(Some(Section {
            table: t.table,
            first: 0,
            count,
            base: 0,
            chunks,
        }))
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
                b"av01" | b"hvc1" | b"avc1" | b"avc3" | b"vvc1" | b"hev1" | b"mjpg" | b"j2ki"
                | b"uncv" => 78,
                b"urim" => 8,
                b"gpmd" if entry.payload.get(8..12) == Some(&[0; 4]) => 12,
                b"fdsc" if entry.payload.get(8..10) == Some(&[0, 1]) => 10,
                _ if &t.handler == b"soun" && entry.payload.get(8..10) == Some(&[0, 0]) => 28,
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
        let n = self.sample_iter(id)?.len();
        let types = t.auxiliary_types()?;
        if types.len() * n > MAX_CELLS {
            return Err(Error::Limit);
        }
        let mut samples = vec![SampleMetadata::default(); n];
        let mut extra = BTreeMap::new();
        for key @ (kind, parameter) in types {
            if parameter != 0 || !matches!(&kind, b"stai" | b"suid") {
                extra.insert(
                    key,
                    AuxiliaryStream {
                        kind,
                        parameter,
                        samples: vec![Vec::new(); n],
                    },
                );
            }
        }
        let mut budget = MAX_PACKET;
        let initial = Section::initial(self.file, t)?;
        for section in initial.iter().chain(&t.side) {
            for layout in section.layouts()? {
                layout.validate(&self.media, &section.chunks, &mut budget, |_| Ok(()))?;
                let mut cursor = Cursor::default();
                let start = section.first;
                for (i, sample) in samples[start..start + section.count].iter_mut().enumerate() {
                    let data = layout.packet(self.file, &section.chunks, &mut cursor, i)?;
                    if data.is_empty() {
                        continue;
                    }
                    if let Some(raw) = extra.get_mut(&layout.key) {
                        raw.samples[start + i] = data.to_vec();
                    } else if &layout.key.0 == b"stai" {
                        sample.timestamp = Some(TaiTimestamp::from_packet(data)?);
                    } else {
                        let mut r = Reader(data);
                        sample.content_id = Some(string(&mut r)?.to_owned());
                        r.end()?;
                    }
                }
            }
        }
        Ok(TrackMetadata {
            content_id,
            clocks,
            samples,
            extra: extra.into_values().collect(),
        })
    }
}
