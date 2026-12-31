// SPDX-License-Identifier: LGPL-3.0-or-later
//! Repack referenced media only. Old caption packets and unattached bytes
//! must not leak into the rewritten file. Keep the original sample groups.
use super::{Boxes, Error, MAX_PACKET, Result, TrackMetadata, Writer, encode_streams, track_id};
use crate::sequence::{full, index_with_chunks, optional, required};
use crate::{AnnotationWriter, SequenceMovie, SequenceReference, SequenceTrack};

impl SequenceMovie<'_> {
    /// Update existing unfragmented tracks without re-encoding any samples.
    /// Supply a complete replacement per real ID. To change a single field,
    /// first read [Self::track_metadata]. Existing sample order, description
    /// switches and edits are retained. The new auxiliary tables are contiguous.
    pub fn rewrite_annotations(&self, edits: &[(u32, &TrackMetadata)]) -> Result<Vec<u8>> {
        if optional(self.file, b"meta")?.is_some() {
            return AnnotationWriter::open(self.file, true)?.write_with_track_metadata(edits);
        }
        let mut w = Writer(Vec::new());
        w.leaf(b"ftyp", required(self.file, b"ftyp")?);
        self.rewrite_after_cover(w, edits, &[], Default::default())
    }

    /// Replace the outgoing references of selected tracks in a flat movie.
    /// Each ID occurs once. An empty slice unlinks the source. Group types by
    /// first use and retain the exact target order, including repetitions.
    /// Auxiliary, premultiplication and calibration roles must be preserved.
    /// Media and cover data are repacked without decoding.
    pub fn rewrite_references(&self, tracks: &[(u32, &[SequenceReference])]) -> Result<Vec<u8>> {
        if optional(self.file, b"meta")?.is_some() {
            return AnnotationWriter::open(self.file, true)?.write_with_track_references(tracks);
        }
        let mut w = Writer(Vec::new());
        w.leaf(b"ftyp", required(self.file, b"ftyp")?);
        self.rewrite_after_cover(w, &[], tracks, Default::default())
    }

    pub(crate) fn rewrite_after_cover(
        &self,
        mut out: Writer,
        edits: &[(u32, &TrackMetadata)],
        links: &[(u32, &[SequenceReference])],
        mut patches: std::collections::BTreeMap<u32, Vec<usize>>,
    ) -> Result<Vec<u8>> {
        if self.file.len() > MAX_PACKET || edits.len() > self.tracks().len() {
            return Err(Error::Limit);
        }
        for b in Boxes::new(self.file) {
            if !matches!(&b?.kind, b"ftyp" | b"moov" | b"meta" | b"mdat" | b"free") {
                return Err(Error::Unsupported("movie file layout"));
            }
        }
        for (i, (id, _)) in edits.iter().enumerate() {
            if *id == 0 || self.track(*id).is_none() || edits[..i].iter().any(|(old, _)| old == id)
            {
                return Err(Error::Invalid("annotation track ID"));
            }
        }
        if links.len() > self.tracks().len() {
            return Err(Error::Limit);
        }
        for (i, &(id, refs)) in links.iter().enumerate() {
            if refs.len() > crate::sequence::movie::MAX_REFS {
                return Err(Error::Limit);
            }
            if id == 0 {
                return Err(Error::Invalid("track edit requires a real ID"));
            }
            let t = self.track(id).ok_or(Error::Missing("track ID"))?;
            if links[..i].iter().any(|p| p.0 == id) {
                return Err(Error::Invalid("duplicate track edit"));
            }
            let calibration = t.descriptions().iter().any(|entry| {
                matches!(
                    entry.uri,
                    Some(crate::DEPTH_CALIBRATION_URI | crate::TIMED_DEPTH_CALIBRATION_URI)
                )
            });
            for kind in [*b"auxl", *b"prem", *b"cdsc"] {
                if (calibration || kind != *b"cdsc")
                    && !t
                        .targets(kind)
                        .eq(refs.iter().filter(|r| r.kind == kind).map(|r| r.target))
                {
                    return Err(Error::Unsupported("change track role"));
                }
            }
        }
        let mut moov = Writer(Vec::new());
        let mdat = out.start(b"mdat");
        let mut tracks = self.tracks().iter();
        for b in Boxes::new(required(self.file, b"moov")?) {
            let b = b?;
            match &b.kind {
                b"trak" => {
                    let t = tracks.next().ok_or(Error::Missing("track"))?;
                    let edit = edits.iter().find(|(id, _)| *id == t.id).map(|p| p.1);
                    if let Some(fields) = patches.remove(&t.id) {
                        for at in fields {
                            out.patch(at, out.0.len());
                        }
                    }
                    let refs = links.iter().find(|p| p.0 == t.id).map(|p| p.1);
                    self.rewrite_track(t, edit, refs, &mut out, &mut moov)?;
                }
                b"mvhd" | b"free" | b"udta" | b"iods" => moov.leaf(&b.kind, b.payload),
                _ => return Err(Error::Unsupported("movie annotation layout")),
            }
            if out.0.len() + moov.0.len() + 8 > MAX_PACKET {
                return Err(Error::Limit);
            }
        }
        out.end(mdat);
        out.leaf(b"moov", &moov.0);
        if !links.is_empty() {
            // Reject dangling IDs and invalid role combinations atomically.
            SequenceMovie::parse(&out.0)?;
        }
        Ok(out.0)
    }

    fn rewrite_track(
        &self,
        t: &SequenceTrack<'_>,
        edit: Option<&TrackMetadata>,
        references: Option<&[SequenceReference]>,
        data: &mut Writer,
        movie: &mut Writer,
    ) -> Result<()> {
        t.local()?;
        let audio = t.descriptions().iter().all(|e| &e.kind == b"mp4a");
        let existing = if audio {
            if edit.is_some()
                || !t.auxiliary_types()?.is_empty()
                || optional(t.trak, b"meta")?.is_some()
            {
                return Err(Error::Unsupported("audio annotations"));
            }
            TrackMetadata::default()
        } else {
            self.track_metadata(t.id)?
        };
        let info = edit.unwrap_or(&existing);
        let mut starts = Vec::new();
        let samples = index_with_chunks(
            self.file,
            &self.media,
            t.table,
            t.descriptions().len(),
            |i| starts.push(i),
        )?;
        let mut offsets = Vec::with_capacity(starts.len());
        let mut chunks = starts.into_iter().peekable();
        for (i, s) in samples.iter().enumerate() {
            if chunks.peek() == Some(&i) {
                chunks.next();
                offsets.push(data.0.len());
            }
            append(data, s.bytes)?;
        }
        let pos = movie.start(b"trak");
        if !info.clocks.is_empty() && info.clocks.len() != t.descriptions().len() {
            return Err(Error::Invalid("clock count"));
        }
        for b in Boxes::new(t.trak) {
            let b = b?;
            match &b.kind {
                b"meta" => (),
                b"tref" if references.is_some() => (),
                b"mdia" => rewrite_child(movie, &b.kind, b.payload, b"minf", |w, minf| {
                    rewrite_child(w, b"minf", minf, b"stbl", |w, table| {
                        let stbl = w.start(b"stbl");
                        for entry in Boxes::new(table) {
                            let entry = entry?;
                            match &entry.kind {
                                b"saiz" | b"saio" => (),
                                b"stco" | b"co64" => {
                                    let p = w.start(&entry.kind);
                                    w.u32(0);
                                    w.u32(offsets.len() as u32);
                                    for &at in &offsets {
                                        if &entry.kind == b"co64" {
                                            w.0.extend((at as u64).to_be_bytes());
                                        } else {
                                            w.u32(at as u32);
                                        }
                                    }
                                    w.end(p);
                                }
                                b"stsd" if edit.is_some() => descriptions(w, entry.payload, info)?,
                                b"iloc" | b"senc" | b"uuid" => {
                                    return Err(Error::Unsupported("offset-bearing sample box"));
                                }
                                _ => w.leaf(&entry.kind, entry.payload),
                            }
                        }
                        for mut stream in encode_streams(info, samples.len())? {
                            stream.offsets.push(data.0.len() as u32);
                            append(data, &stream.data)?;
                            stream.tables(w);
                        }
                        w.end(stbl);
                        Ok(())
                    })
                })?,
                b"tkhd" | b"edts" | b"tref" | b"free" | b"udta" | b"tapt" => {
                    movie.leaf(&b.kind, b.payload)
                }
                _ => return Err(Error::Unsupported("track annotation layout")),
            }
        }
        if let Some(references) = references {
            super::super::mux::write_references(movie, &mut references.to_vec(), true);
        }
        if let Some(meta) = optional(t.trak, b"meta")? {
            crate::item::annotations::repack_track(
                self.file,
                meta,
                info.content_id.as_deref(),
                movie,
            )?;
        } else if let Some(id) = &info.content_id {
            track_id(movie, id)?;
        }
        movie.end(pos);
        Ok(())
    }
}

fn append(data: &mut Writer, bytes: &[u8]) -> Result<()> {
    if bytes.len() > MAX_PACKET.saturating_sub(data.0.len()) {
        return Err(Error::Limit);
    }
    data.0.try_reserve(bytes.len()).map_err(|_| Error::Limit)?;
    data.0.extend_from_slice(bytes);
    Ok(())
}

fn rewrite_child(
    w: &mut Writer,
    kind: &[u8; 4],
    data: &[u8],
    target: &[u8; 4],
    mut replace: impl FnMut(&mut Writer, &[u8]) -> Result<()>,
) -> Result<()> {
    let start = w.start(kind);
    for child in Boxes::new(data) {
        let b = child?;
        if &b.kind == target {
            replace(w, b.payload)?;
        } else if matches!(&b.kind, b"meta" | b"iloc" | b"uuid") {
            return Err(Error::Unsupported("nested movie metadata"));
        } else {
            w.leaf(&b.kind, b.payload);
        }
    }
    w.end(start);
    Ok(())
}

fn descriptions(w: &mut Writer, payload: &[u8], info: &TrackMetadata) -> Result<()> {
    let pos = w.start(b"stsd");
    let mut r = full(payload)?;
    w.u32(0);
    w.u32(r.uint(4)? as u32);
    for (i, b) in Boxes::new(r.0).enumerate() {
        let b = b?;
        let width = match &b.kind {
            b"av01" | b"hvc1" | b"avc1" | b"avc3" | b"vvc1" | b"hev1" | b"mjpg" | b"j2ki"
            | b"uncv" => 78,
            b"urim" => 8,
            b"gpmd" if b.payload.get(8..12) == Some(&[0; 4]) => 12,
            b"fdsc" if b.payload.get(8..10) == Some(&[0, 1]) => 10,
            _ => return Err(Error::Unsupported("annotation description")),
        };
        let p = w.start(&b.kind);
        let (header, rest) = b.payload.split_at_checked(width).ok_or(Error::Truncated)?;
        w.0.extend_from_slice(header);
        for entry in Boxes::new(rest) {
            let e = entry?;
            if &e.kind != b"taic" {
                w.leaf(&e.kind, e.payload);
            }
        }
        if let Some(Some(clock)) = info.clocks.get(i) {
            w.leaf(b"taic", &clock.encode()?);
        }
        w.end(p);
    }
    w.end(pos);
    Ok(())
}
