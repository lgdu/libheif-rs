// SPDX-License-Identifier: LGPL-3.0-or-later
//! Single-item AVIF, with the sequence header in mdat and a four-byte
//! AV1CodecConfigurationRecord. The libaom packet is copied only once.
use super::EncodeError;
use heif_core::FileType;

// Scan sized low-overhead OBUs until the first sequence header. With
// reduced_still_picture_header, seq_level_idx follows the first five bits.
fn level(mut bytes: &[u8]) -> Option<u8> {
    while let Some((&header, rest)) = bytes.split_first() {
        if header & 0x83 != 2 {
            return None;
        }
        bytes = rest.get(usize::from(header & 4 != 0)..)?;
        let mut size = 0u64;
        for i in 0..8 {
            let (&b, tail) = bytes.split_first()?;
            bytes = tail;
            size |= u64::from(b & 127) << (7 * i);
            if b & 128 == 0 {
                break;
            }
            if i == 7 {
                return None;
            }
        }
        let (obu, rest) = bytes.split_at_checked(usize::try_from(size).ok()?)?;
        match (header >> 3) & 15 {
            1 => {
                let [a, b, ..] = *obu else {
                    return None;
                };
                if a & 0xf8 != 0x18 {
                    return None;
                }
                return Some(((a & 7) << 2) | (b >> 6));
            }
            2 | 5 | 15 => bytes = rest, // delimiter, metadata or padding
            _ => return None,
        }
    }
    None
}

struct Writer(Vec<u8>);
impl Writer {
    fn u16(&mut self, n: u16) {
        self.0.extend_from_slice(&n.to_be_bytes());
    }
    fn u32(&mut self, n: u32) {
        self.0.extend_from_slice(&n.to_be_bytes());
    }
    fn patch(&mut self, at: usize, value: usize) {
        self.0[at..at + 4].copy_from_slice(&(value as u32).to_be_bytes());
    }
    fn start(&mut self, kind: &[u8; 4]) -> usize {
        let pos = self.0.len();
        self.u32(0);
        self.0.extend_from_slice(kind);
        pos
    }
    fn end(&mut self, pos: usize) {
        self.patch(pos, self.0.len() - pos);
    }
    fn leaf(&mut self, kind: &[u8; 4], data: &[u8]) {
        let pos = self.start(kind);
        self.0.extend_from_slice(data);
        self.end(pos);
    }
}

pub(super) fn avif(payload: &[u8], w: u32, h: u32) -> Result<Vec<u8>, EncodeError> {
    let seq_level = level(payload).ok_or(EncodeError::Packet)?;
    // All boxes have fixed-length fields in this profile. The caller
    // bounds mdat to 256 MiB so all lengths and offsets fit in u32.
    const HEADER: usize = 250;
    let mut out = Writer(Vec::new());
    out.0
        .try_reserve_exact(HEADER + payload.len())
        .map_err(|_| EncodeError::Limit)?;
    FileType::new(*b"avif", 0, &[*b"mif1", *b"avif", *b"miaf"])
        .map_err(|_| EncodeError::Packet)?
        .write_to(&mut out.0)
        .map_err(|_| EncodeError::Limit)?;
    let meta = out.start(b"meta");
    out.u32(0);
    let hdlr = out.start(b"hdlr");
    out.0.extend_from_slice(&[0; 8]);
    out.0.extend_from_slice(b"pict");
    out.0.extend_from_slice(&[0; 13]);
    out.end(hdlr);

    let iloc = out.start(b"iloc");
    out.u32(0);
    out.u16(0x4440); // four-byte offset, length and base offset
    out.u16(1); // item count
    out.u16(1); // item id
    out.u16(0); // local data
    let offset = out.0.len();
    out.u32(0);
    out.u16(1); // one extent
    out.u32(0);
    out.u32(payload.len() as u32);
    out.end(iloc);

    let iinf = out.start(b"iinf");
    out.u32(0);
    out.u16(1);
    let infe = out.start(b"infe");
    out.u32(2 << 24);
    out.u16(1);
    out.u16(0);
    out.0.extend_from_slice(b"av01\0");
    out.end(infe);
    out.end(iinf);
    out.leaf(b"pitm", &[0, 0, 0, 0, 0, 1]);

    let iprp = out.start(b"iprp");
    let ipco = out.start(b"ipco");
    out.leaf(b"av1C", &[0x81, seq_level, 0x0c, 0]); // Main, 8-bit 4:2:0
    let ispe = out.start(b"ispe");
    out.u32(0);
    out.u32(w);
    out.u32(h);
    out.end(ispe);
    out.leaf(b"pixi", &[0, 0, 0, 0, 3, 8, 8, 8]);
    out.end(ipco);
    let ipma = out.start(b"ipma");
    out.u32(0);
    out.u32(1);
    out.u16(1);
    out.0.extend_from_slice(&[3, 0x81, 2, 3]); // only av1C is essential
    out.end(ipma);
    out.end(iprp);
    out.end(meta);
    let mdat = out.start(b"mdat");
    out.patch(offset, out.0.len());
    out.0.extend_from_slice(payload);
    out.end(mdat);
    Ok(out.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn derive_level_from_sequence_after_delimiter() {
        assert_eq!(level(&[0x12, 0, 0x0a, 2, 0x1a, 0x40]), Some(9));
        for bytes in [
            &[0x0a, 1, 0x18][..],
            &[0x0a, 2, 0, 0],
            &[0x0a, 128],
            &[0x0a, 3, 0x18, 0x40],
            &[0x32, 0],
        ] {
            assert_eq!(level(bytes), None);
        }
    }
}
