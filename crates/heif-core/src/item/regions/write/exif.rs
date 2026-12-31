// SPDX-License-Identifier: LGPL-3.0-or-later
//! Edit only IFD0's inline Orientation value. A MakerNote may contain
//! offsets relative to the original TIFF, so rebuilding an IFD is unsafe.
use super::{Addition, Error, ImageIndex, MAX_ITEM_BYTES, RegionWriter, Result};
use crate::item::exif::Tiff;

struct Entry {
    offset: usize,
    little: bool,
    value: u8,
}

fn orientation(packet: &[u8]) -> Result<Option<Entry>> {
    let (tiff, start) = Tiff::parse(packet)?;
    let Some(field) = tiff.find(start, 0x112)? else {
        return Ok(None);
    };
    let value = if tiff.little {
        field.value as u16
    } else {
        (field.value >> 16) as u16
    };
    if field.kind != 3 || field.count != 1 || !(1..=8).contains(&value) {
        return Err(Error::Invalid("Exif orientation entry"));
    }
    Ok(Some(Entry {
        offset: packet.len() - tiff.bytes.len() + field.offset,
        little: tiff.little,
        value: value as u8,
    }))
}

impl<'a> ImageIndex<'a> {
    /// Read the TIFF Orientation tag on a specific Exif item. HEIF display
    /// transforms are independent and must not be applied a second time.
    pub fn exif_orientation(&self, id: u32) -> Result<Option<u8>> {
        Ok(orientation(&self.exif_packet(id, MAX_ITEM_BYTES)?)?.map(|e| e.value))
    }
}

impl RegionWriter<'_> {
    /// Set an existing IFD0 SHORT Orientation in an Exif item, preserving
    /// all other bytes and every attachment. No TIFF offsets move. Returns
    /// an error for absent, duplicate or non-inline Orientation entries.
    /// This does not change HEIF irot/imir properties or rotate pixels.
    pub fn set_exif_orientation(&mut self, id: u32, value: u8) -> Result<()> {
        let key = u16::try_from(id).map_err(|_| Error::Invalid("Exif item ID"))?;
        if !(1..=8).contains(&value) || self.replacements.contains_key(&key) {
            return Err(Error::Invalid("Exif orientation replacement"));
        }
        let bytes = self.index.exif_packet(id, self.remaining)?;
        let e = orientation(&bytes)?.ok_or(Error::Missing("Exif orientation"))?;
        let mut data = bytes.into_owned();
        let v = u16::from(value);
        let pair = if e.little {
            v.to_le_bytes()
        } else {
            v.to_be_bytes()
        };
        data[e.offset..e.offset + 2].copy_from_slice(&pair);
        self.remaining -= data.len();
        self.replacements.insert(
            key,
            Addition {
                id: key,
                data,
                mime: None,
                mask: None,
                targets: Vec::new(),
                refs: Vec::new(),
            },
        );
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reject_ambiguous_and_short_tiff_without_scanning_makernotes() {
        let mut v =
            b"\0\0\0\0II*\0\x08\0\0\0\x01\0\x12\x01\x03\0\x01\0\0\0\x06\0\xcc\xdd\0\0\0\0".to_vec();
        assert_eq!(orientation(&v).unwrap().unwrap().value, 6);
        for n in 0..v.len() {
            assert!(orientation(&v[..n]).is_err());
        }
        v[12] = 0;
        assert!(orientation(&v).unwrap().is_none());
        v[12] = 2;
        v.splice(26..26, v[14..26].to_vec());
        assert!(orientation(&v).is_err());
        v[12] = 1;
        for (at, val) in [(16, 4), (18, 2), (22, 9), (8, 1), (0, 255)] {
            let mut bad = v.clone();
            bad[at] = val;
            assert!(orientation(&bad).is_err());
        }
    }
}
