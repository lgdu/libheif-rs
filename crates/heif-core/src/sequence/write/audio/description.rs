// SPDX-License-Identifier: LGPL-3.0-or-later
use super::{Boxes, Error, MAX_PACKET, Result, SequenceMovie, Writer, full, table_required};

/// A self-contained version-zero audio sample entry. The sample rate is an
/// integer in Hz, independent of the media timescale. The muxer supplies the
/// reserved fields and a local data reference. Extensions include their box
/// headers, e.g. an entire `esds` box for `mp4a`. Codec-specific data and
/// compressed packets are supplied by the caller, never synthesized here.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AudioDescription<'a> {
    pub kind: [u8; 4],
    pub channels: u16,
    pub sample_size: u16,
    pub sample_rate: u32,
    pub extensions: &'a [u8],
}

impl AudioDescription<'_> {
    /// Interleaved, signed 16-bit little-endian PCM. Use one media tick per
    /// PCM frame. A packet can contain any positive number of frames.
    pub const fn pcm_s16le(sample_rate: u32, channels: u16) -> Self {
        Self {
            kind: *b"sowt",
            channels,
            sample_size: 16,
            sample_rate,
            extensions: &[],
        }
    }

    fn check(&self) -> Result<()> {
        if self.channels == 0 || self.sample_size == 0 || !(1..=65535).contains(&self.sample_rate) {
            return Err(Error::Invalid("audio channels, sample size or rate"));
        }
        // Reject known visual, metadata and protected entries. Private audio
        // FourCCs are permitted. Their codec-specific body remains opaque.
        match &self.kind {
            b"enca" | b"encv" | b"drms" | b"resv" | b"urim" | b"gpmd" | b"fdsc" | b"mett"
            | b"metx" | b"av01" | b"hvc1" | b"hev1" | b"avc1" | b"avc3" | b"vvc1" | b"vvi1"
            | b"jpeg" | b"mjpg" | b"j2ki" | b"uncv" | b"mski" => {
                return Err(Error::Unsupported("non-audio or protected description"));
            }
            b"sowt" | b"twos" if self.sample_size != 16 => {
                return Err(Error::Invalid("PCM sample size"));
            }
            _ if self.kind.contains(&0) || self.kind == *b"    " => {
                return Err(Error::Invalid("audio entry type"));
            }
            _ => {}
        }
        let expected = match &self.kind {
            b"mp4a" => Some(b"esds"),
            b"Opus" => Some(b"dOps"),
            b"fLaC" => Some(b"dfLa"),
            b"alac" => Some(b"alac"),
            b"ac-3" => Some(b"dac3"),
            b"ec-3" => Some(b"dec3"),
            _ => None,
        };
        let mut config = None;
        for b in Boxes::new(self.extensions) {
            let b = b?;
            match &b.kind {
                b"sinf" | b"senc" | b"schm" | b"schi" | b"tenc" | b"wave" => {
                    return Err(Error::Unsupported("protected or nested audio description"));
                }
                b"esds" | b"dOps" | b"dfLa" | b"alac" | b"dac3" | b"dec3" => {}
                _ => continue,
            }
            if expected != Some(&b.kind) || config.replace(b.payload).is_some() {
                return Err(Error::Invalid(
                    "duplicate or mismatched audio configuration",
                ));
            }
        }
        let Some(kind) = expected else {
            return Ok(());
        };
        let d = config.ok_or(Error::Missing("audio configuration"))?;
        // Check the container envelope. The audio decoder is responsible
        // for the encoded bitstream and opaque MPEG-4 descriptors.
        let valid = match kind {
            b"esds" => !full(d)?.0.is_empty(),
            b"dOps" => self.valid_opus(d),
            b"dfLa" => {
                let data = full(d)?.0;
                data.len() >= 38 && data[0] & 0x7f == 0 && data[1..4] == [0, 0, 34]
            }
            b"alac" => full(d)?.0.len() >= 24,
            b"dac3" => d.len() == 3,
            b"dec3" => d.len() >= 5,
            _ => unreachable!(),
        };
        if !valid {
            return Err(Error::Invalid("audio configuration"));
        }
        Ok(())
    }

    fn valid_opus(&self, d: &[u8]) -> bool {
        if self.sample_rate != 48_000
            || d.len() < 11
            || d[0] != 0
            || u16::from(d[1]) != self.channels
        {
            return false;
        }
        if d[10] == 0 {
            return self.channels <= 2 && d.len() == 11;
        }
        if d.len() != 13 + usize::from(self.channels) || d[11] == 0 || d[12] > d[11] {
            return false;
        }
        let coded = u16::from(d[11]) + u16::from(d[12]);
        coded <= 255 && d[13..].iter().all(|&i| i == 255 || u16::from(i) < coded)
    }

    pub(super) fn check_packet(&self, timescale: u32, duration: u32, size: usize) -> Result<()> {
        if matches!(&self.kind, b"sowt" | b"twos")
            && (timescale != self.sample_rate
                || u64::from(duration) * u64::from(self.channels) * 2 != size as u64)
        {
            return Err(Error::Invalid("PCM packet length or clock"));
        }
        Ok(())
    }
}

pub(super) fn encode(entries: &[AudioDescription<'_>]) -> Result<Vec<u8>> {
    if entries.is_empty() {
        return Err(Error::Invalid("empty audio descriptions"));
    }
    if entries.len() > 256 {
        return Err(Error::Limit);
    }
    let mut size = 8usize;
    for entry in entries {
        size = size
            .checked_add(36)
            .and_then(|x| x.checked_add(entry.extensions.len()))
            .filter(|&n| n <= MAX_PACKET)
            .ok_or(Error::Limit)?;
        entry.check()?;
    }
    let mut stsd = Writer(Vec::new());
    stsd.0.try_reserve_exact(size).map_err(|_| Error::Limit)?;
    stsd.u32(0);
    stsd.u32(entries.len() as u32);
    for entry in entries {
        let at = stsd.start(&entry.kind);
        stsd.u32(0);
        stsd.u32(1);
        stsd.u32(0);
        stsd.u32(0);
        stsd.u16(entry.channels);
        stsd.u16(entry.sample_size);
        stsd.u32(0);
        stsd.u32(entry.sample_rate << 16);
        stsd.0.extend_from_slice(entry.extensions);
        stsd.end(at);
    }
    Ok(stsd.0)
}

impl<'a> SequenceMovie<'a> {
    /// Read the local version-zero audio descriptions in sample table order.
    /// Extension bytes borrow the file. Use `copy_audio_track` to also
    /// preserve an existing track's sample groups and presentation edits.
    pub fn audio_descriptions(&self, id: u32) -> Result<Vec<AudioDescription<'a>>> {
        let track = self.track(id).ok_or(Error::Missing("audio track"))?;
        if &track.handler != b"soun" {
            return Err(Error::Invalid("not an audio track"));
        }
        track.local()?;
        let table = table_required(track.table, b"stsd")?;
        if table.len() > MAX_PACKET {
            return Err(Error::Limit);
        }
        // The movie directory already checked the FullBox, count and local
        // data_reference_index of every entry, including unused entries.
        let mut out = Vec::with_capacity(track.descriptions().len());
        for entry in Boxes::new(&table[8..]) {
            let entry = entry?;
            let data = entry.payload;
            if data.len() < 28 || data[8..10] != [0; 2] || data[26..28] != [0; 2] {
                return Err(Error::Unsupported(
                    "audio sample entry version or fractional rate",
                ));
            }
            let field = |i| u16::from_be_bytes([data[i], data[i + 1]]);
            let description = AudioDescription {
                kind: entry.kind,
                channels: field(16),
                sample_size: field(18),
                sample_rate: u32::from(field(24)),
                extensions: &data[28..],
            };
            description.check()?;
            out.push(description);
        }
        Ok(out)
    }
}
