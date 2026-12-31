// SPDX-License-Identifier: LGPL-3.0-or-later
//! Narrow HEIF Exif reader for orientation and Apple camera gain maps.
//! Follow only explicitly typed offsets. No recursive IFD traversal.
use super::{Error, ImageIndex, Result};
use std::borrow::Cow;

pub(super) struct Field {
    pub kind: u16,
    pub count: u32,
    pub value: u32,
    pub offset: usize,
}

pub(super) struct Tiff<'a> {
    pub bytes: &'a [u8],
    pub little: bool,
}

impl<'a> Tiff<'a> {
    pub fn parse(packet: &'a [u8]) -> Result<(Self, usize)> {
        let header = packet.first_chunk::<4>().ok_or(Error::Truncated)?;
        // HEIF stores a big-endian displacement relative to the end of this word.
        let bytes = packet[4..]
            .get(u32::from_be_bytes(*header) as usize..)
            .ok_or(Error::Truncated)?;
        let head = bytes.first_chunk::<8>().ok_or(Error::Truncated)?;
        let little = match &head[..4] {
            b"II*\0" => true,
            b"MM\0*" => false,
            _ => return Err(Error::Invalid("Exif TIFF header")),
        };
        let tiff = Self { bytes, little };
        let start = tiff.long(&head[4..]) as usize;
        if start < 8 {
            return Err(Error::Invalid("Exif IFD0 offset"));
        }
        Ok((tiff, start))
    }

    fn short(&self, bytes: &[u8]) -> u16 {
        let v = [bytes[0], bytes[1]];
        if self.little {
            u16::from_le_bytes(v)
        } else {
            u16::from_be_bytes(v)
        }
    }
    fn long(&self, bytes: &[u8]) -> u32 {
        let v = [bytes[0], bytes[1], bytes[2], bytes[3]];
        if self.little {
            u32::from_le_bytes(v)
        } else {
            u32::from_be_bytes(v)
        }
    }

    pub fn find(&self, start: usize, tag: u16) -> Result<Option<Field>> {
        let ifd = self.bytes.get(start..).ok_or(Error::Truncated)?;
        let count = usize::from(self.short(ifd.get(..2).ok_or(Error::Truncated)?));
        let end = 2 + 12 * count;
        if ifd.len() < end + 4 {
            return Err(Error::Truncated);
        }
        let mut field = None;
        for (index, e) in ifd[2..end].chunks_exact(12).enumerate() {
            if self.short(e) != tag {
                continue;
            }
            if field.is_some() {
                return Err(Error::Invalid("duplicate Exif field"));
            }
            field = Some(Field {
                kind: self.short(&e[2..]),
                count: self.long(&e[4..]),
                value: self.long(&e[8..]),
                offset: start + 2 + 12 * index + 8,
            });
        }
        Ok(field)
    }

    fn payload(&self, start: u32, len: u32) -> Result<&'a [u8]> {
        self.bytes
            .get(start as usize..)
            .and_then(|tail| tail.get(..len as usize))
            .ok_or(Error::Truncated)
    }
}

impl<'a> ImageIndex<'a> {
    pub(super) fn exif_packet(&self, id: u32, limit: usize) -> Result<Cow<'a, [u8]>> {
        let item = self.item(id).ok_or(Error::Missing("Exif item"))?;
        if item.kind != *b"Exif" || item.protected {
            return Err(Error::Unsupported("Exif item type or protection"));
        }
        self.raw_item_data(id, limit)
    }

    // Only an explicitly versioned legacy Apple auxiliary may request
    // MakerNote calibration. Require one Exif describing the primary.
    pub(super) fn apple_maker_headroom(&self) -> Result<Option<f32>> {
        let mut candidates = self.references().filter(|edge| {
            edge.to == self.primary_id()
                && edge.kind == *b"cdsc"
                && self.item(edge.from).is_some_and(|e| e.kind == *b"Exif")
        });
        let Some(edge) = candidates.next() else {
            return Ok(None);
        };
        if candidates.next().is_some() {
            return Err(Error::Invalid("ambiguous Apple gain Exif"));
        }
        apple_headroom(&self.exif_packet(edge.from, 1024 * 1024)?)
    }
}

// Exif tags 33 and 48 are exposed as floats by ImageIO. The camera writes
// them as SRATIONAL values relative to the start of the MakerNote.
fn maker_float(note: &Tiff<'_>, tag: u16) -> Result<Option<f32>> {
    let Some(f) = note.find(14, tag)? else {
        return Ok(None);
    };
    if f.count != 1 {
        return Err(Error::Invalid("Apple MakerNote count"));
    }
    match f.kind {
        10 => {
            let end = 14 + 2 + 12 * u32::from(note.short(&note.bytes[14..])) + 4;
            if f.value < end {
                return Err(Error::Invalid("Apple MakerNote offset"));
            }
            let v = note.payload(f.value, 8)?;
            let n = note.long(v) as i32;
            let d = note.long(&v[4..]) as i32;
            if d == 0 {
                return Err(Error::Invalid("Apple MakerNote denominator"));
            }
            Ok(Some((f64::from(n) / f64::from(d)) as f32))
        }
        11 if f32::from_bits(f.value).is_finite() => Ok(Some(f32::from_bits(f.value))),
        _ => Err(Error::Invalid("Apple MakerNote value")),
    }
}

fn apple_headroom(packet: &[u8]) -> Result<Option<f32>> {
    let (tiff, start) = Tiff::parse(packet)?;
    let Some(exif) = tiff.find(start, 0x8769)? else {
        return Ok(None);
    };
    if exif.kind != 4 || exif.count != 1 || exif.value < 8 || exif.value as usize == start {
        return Err(Error::Invalid("Exif subdirectory"));
    }
    let Some(maker) = tiff.find(exif.value as usize, 0x927c)? else {
        return Ok(None);
    };
    if maker.kind != 7 || maker.count <= 4 || maker.value < 8 {
        return Err(Error::Invalid("Exif MakerNote"));
    }
    let bytes = tiff.payload(maker.value, maker.count)?;
    if !bytes.starts_with(b"Apple iOS\0\0\x01") {
        return Ok(None);
    }
    let little = match bytes.get(12..14) {
        Some(b"MM") => false,
        Some(b"II") => true,
        _ => return Err(Error::Invalid("Apple MakerNote byte order")),
    };
    let note = Tiff { bytes, little };
    let (Some(a), Some(b)) = (maker_float(&note, 33)?, maker_float(&note, 48)?) else {
        return Ok(None);
    };
    // Apple's "Applying Apple HDR effect to your photos", in binary32.
    // https://developer.apple.com/documentation/appkit/applying-apple-hdr-effect-to-your-photos
    let (slope, intercept) = match (a < 1., b <= 0.01) {
        (true, true) => (-20., 1.8),
        (true, false) => (-0.101, 1.601),
        (false, true) => (-70., 3.),
        (false, false) => (-0.303, 2.303),
    };
    let stops = slope * b + intercept;
    if !stops.is_finite() || stops > 7. {
        return Err(Error::Invalid("Apple HDR headroom"));
    }
    Ok(Some(stops.max(0.).exp2()))
}
