// SPDX-License-Identifier: LGPL-3.0-or-later
//! Single-item AVIF, with the sequence header in mdat and a four-byte
//! AV1CodecConfigurationRecord. The libaom packet is copied only once.
use super::{EncodeError, Encoding};
use heif_core::{ItemError, SingleImage};
use heif_pixels::Format;

// Scan sized low-overhead OBUs until the first sequence header. With
// reduced_still_picture_header, seq_level_idx follows the first five bits.
fn level(mut bytes: &[u8], profile: u8) -> Option<u8> {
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
                if a >> 5 != profile || a & 0x18 != 0x18 {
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

pub(super) fn avif(
    payload: &[u8],
    w: u32,
    h: u32,
    encoding: Encoding,
) -> Result<Vec<u8>, EncodeError> {
    // libheif keeps position 2 (colocated) for both 4:2:2 and 4:4:4
    // in av1C. Only 4:2:0 carries a position in the AV1 sequence header.
    let format = encoding.format();
    let (profile, sampling) = match format {
        Format::I400 | Format::I400p10 => (0, 0x1c),
        Format::I420 | Format::I420p10 => (0, 0x0c),
        Format::I422 | Format::I422p10 => (2, 0x0a),
        Format::I444 | Format::I444p10 => (1, 0x02),
        _ => return Err(EncodeError::Packet),
    };
    let flags = sampling | if format.bit_depth() == 10 { 0x40 } else { 0 };
    let seq_level = level(payload, profile).ok_or(EncodeError::Packet)?;
    let image = SingleImage::Avif {
        config: [0x81, (profile << 5) | seq_level, flags, 0],
        packet: payload,
    };
    match encoding {
        Encoding::RgbLossy => image.mux(w, h),
        Encoding::Gbr => image.mux_with_color(w, h, 8, 0),
        Encoding::Planar(format) => image.mux_planar(w, h, format.bit_depth(), format.chroma_id()),
    }
    .map_err(|err| match err {
        ItemError::Limit => EncodeError::Limit,
        _ => EncodeError::Packet,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn derive_level_from_sequence_after_delimiter() {
        assert_eq!(level(&[0x12, 0, 0x0a, 2, 0x1a, 0x40], 0), Some(9));
        assert_eq!(level(&[0x0a, 2, 0x3a, 0x40], 1), Some(9));
        assert_eq!(level(&[0x0a, 2, 0x3a, 0x40], 0), None);
        for bytes in [
            &[0x0a, 1, 0x18][..],
            &[0x0a, 2, 0, 0],
            &[0x0a, 128],
            &[0x0a, 3, 0x18, 0x40],
            &[0x32, 0],
        ] {
            assert_eq!(level(bytes, 0), None);
        }
    }
}
