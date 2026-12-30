// SPDX-License-Identifier: LGPL-3.0-or-later
//! Convert parameter-set placement without decoding or touching any VCL bytes.
use super::{Error, HevcEntry, PlayerEntry, Reader, Result, SequenceConfig, VisualTrack};

#[derive(Default)]
pub(super) struct Placement {
    // Prefix before / after any parameter sets already present, per sample.
    cuts: Vec<(u32, u32)>,
    // Small shared values per description, never per repeated picture.
    inserts: Vec<Vec<u8>>,
    records: Vec<Option<Vec<u8>>>,
}

impl Placement {
    pub(super) fn rewrites(&self) -> bool {
        !self.records.is_empty()
    }

    pub(super) fn prepare<'a, E: PlayerEntry<'a>>(
        track: &VisualTrack<'a, E>,
        sync: &[bool],
        inline: bool,
    ) -> Result<Self> {
        let mut out = Self::default();
        if !inline
            && !track
                .descriptions
                .iter()
                .any(|d| d.entry.hevc().is_some_and(HevcEntry::allows_updates))
        {
            return Ok(out);
        }
        let mut origin = None;
        let mut level = 0;
        for d in &track.descriptions {
            let entry = d.entry.hevc().ok_or(Error::Unsupported("non-HEVC video"))?;
            if entry.config_nals().is_empty() {
                // Parameterless hev1 stsd entries never supply an active configuration.
                out.inserts.push(Vec::new());
                out.records.push(None);
                continue;
            }
            let record = entry.decoder_configuration()?;
            if inline {
                let key = (
                    entry.nal_length_size,
                    record[1] & 31,
                    record[16] & 3,
                    record[17] & 7,
                    record[18] & 7,
                );
                if origin.replace(key).is_some_and(|old| old != key) {
                    return Err(Error::Unsupported(
                        "different hev1 profile, format or length size",
                    ));
                }
                let [vps, sps, pps] = entry.config_nals() else {
                    return Err(Error::Unsupported(
                        "one HEVC parameter set of each type required",
                    ));
                };
                let mut prefix = Vec::new();
                for (kind, nal) in [(32, *vps), (33, *sps), (34, *pps)] {
                    if nal[0] >> 1 != kind
                        || nal[1] != 1
                        || (entry.nal_length_size == 1 && nal.len() > 255)
                    {
                        return Err(Error::Unsupported("hev1 parameter framing"));
                    }
                    let len = (nal.len() as u32).to_be_bytes();
                    prefix.extend_from_slice(&len[4 - entry.nal_length_size..]);
                    prefix.extend_from_slice(nal);
                }
                level = level.max(record[12]);
                out.inserts.push(prefix);
                // Use an incomplete array declaration. Keep initial extradata
                // for decoders that inspect it before the first media packet.
                let mut bytes = record[..23].to_vec();
                bytes[22] = 3;
                for nal in entry.config_nals() {
                    bytes.extend_from_slice(&[nal[0] >> 1, 0, 1]);
                    bytes.extend_from_slice(&(nal.len() as u16).to_be_bytes());
                    bytes.extend_from_slice(nal);
                }
                out.records.push(Some(bytes));
            } else {
                out.records.push(Some(record.into_owned()));
            }
        }
        if inline {
            let first = out.records[track.initial]
                .as_mut()
                .ok_or(Error::Missing("initial hvcC"))?;
            first[12] = level;
        }
        out.cuts
            .try_reserve_exact(track.samples.len())
            .map_err(|_| Error::Limit)?;
        for (i, sample) in track.samples.iter().enumerate() {
            let entry = track.sample_entry(i).unwrap().hevc().unwrap();
            let (aud, body) = entry.sample_parts(sample.bytes)?;
            let mut before = aud.len();
            let mut after = sample.bytes.len() - body.len();
            if inline && sync[i] {
                entry.validate_inline_idr(
                    body,
                    track
                        .sample_dimensions(i)
                        .ok_or(Error::Missing("HEVC size"))?,
                )?;
                if before == 0 && after == 0 {
                    let mut r = Reader(body);
                    let first = r.uint(entry.nal_length_size)?;
                    let unit = r.take(first)?;
                    if unit.first() == Some(&70) {
                        // Keep the AUD first.
                        before = first + entry.nal_length_size;
                        after = before;
                    }
                }
                let desc = track.config_index(i).unwrap();
                let length = before + out.inserts[desc].len() + sample.bytes.len() - after;
                if length > crate::sequence::MAX_PACKET {
                    return Err(Error::Limit);
                }
            }
            out.cuts.push((before as u32, after as u32));
        }
        Ok(out)
    }

    pub(super) fn split<'a, 's, E>(
        &'s self,
        t: &VisualTrack<'a, E>,
        i: usize,
        sync: bool,
    ) -> Option<(&'a [u8], &'s [u8], &'a [u8])> {
        let &(before, after) = self.cuts.get(i)?;
        let bytes = t.samples[i].bytes;
        let insert = if sync && !self.inserts.is_empty() {
            self.inserts[t.config_index(i).unwrap()].as_slice()
        } else {
            &[]
        };
        Some((&bytes[..before as usize], insert, &bytes[after as usize..]))
    }

    pub(super) fn config<'s>(
        &'s self,
        default: SequenceConfig<'s>,
        i: usize,
        inline: bool,
    ) -> Result<SequenceConfig<'s>> {
        if self.records.is_empty() {
            return Ok(default);
        }
        let bytes = self.records[i]
            .as_deref()
            .ok_or(Error::Missing("player active hvcC"))?;
        Ok(match default {
            SequenceConfig::HeicSized(_, w, h) if !inline => SequenceConfig::HeicSized(bytes, w, h),
            _ => SequenceConfig::Heic(bytes),
        })
    }
}
