// SPDX-License-Identifier: LGPL-3.0-or-later
//! Single-item AVIF, with the sequence header in mdat and a four-byte
//! AV1CodecConfigurationRecord. The libaom packet is copied only once.
use super::{EncodeError, Encoding};
use heif_core::{ItemError, SingleImage};
use heif_pixels::Format;

// Scan sized low-overhead OBUs until the first sequence header. With
// reduced_still_picture_header, seq_level_idx follows the first five bits.
fn sequence_header(mut bytes: &[u8]) -> Option<&[u8]> {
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
            1 => return Some(obu),
            2 | 5 | 15 => bytes = rest, // delimiter, metadata or padding
            _ => return None,
        }
    }
    None
}

pub(super) fn level(bytes: &[u8], profile: u8) -> Option<u8> {
    let [a, b, ..] = *sequence_header(bytes)? else {
        return None;
    };
    if a >> 5 != profile || a & 0x18 != 0x18 {
        return None;
    }
    Some(((a & 7) << 2) | (b >> 6))
}

fn profile_flags(format: Format) -> Result<(u8, u8), EncodeError> {
    let (base_profile, sampling) = match format {
        Format::I400 | Format::I400p10 | Format::I400p12 => (0, 0x1c),
        Format::I420 | Format::I420p10 | Format::I420p12 => (0, 0x0c),
        Format::I422 | Format::I422p10 | Format::I422p12 => (2, 0x0a),
        Format::I444 | Format::I444p10 | Format::I444p12 => (1, 0x02),
    };
    // high_bitdepth and twelve_bit accompany the AV1 Professional profile.
    let (profile, flags) = match format.bit_depth() {
        8 => (base_profile, sampling),
        10 => (base_profile, sampling | 0x40),
        12 => (2, sampling | 0x60),
        _ => return Err(EncodeError::Packet),
    };
    Ok((profile, flags))
}

/// Single operating point with in-band sequence header, no timing model or
/// initial display delay. A normal sequence has a different level bit offset
/// from a reduced still picture header.
pub(super) fn sequence_config(bytes: &[u8], format: Format) -> Result<Vec<u8>, EncodeError> {
    use EncodeError::Packet;
    let (profile, mut flags) = profile_flags(format)?;
    let [a, b, c, d, ..] = *sequence_header(bytes).ok_or(Packet)? else {
        return Err(Packet);
    };
    if a != profile << 5 || b != 0 || c != 0 {
        return Err(Packet);
    }
    let level = d >> 3;
    if level > 7 && d & 4 != 0 {
        flags |= 0x80;
    }
    // Chroma sample position is unspecified for these tracks.
    Ok(vec![0x81, (profile << 5) | level, flags & !3, 0])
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
    let (profile, flags) = profile_flags(format)?;
    let seq_level = level(payload, profile).ok_or(EncodeError::Packet)?;
    let image = SingleImage::Avif {
        config: [0x81, (profile << 5) | seq_level, flags, 0],
        packet: payload,
    };
    match encoding {
        Encoding::RgbLossy => image.mux(w, h),
        Encoding::Hdr(transfer) => image.mux_hdr10(w, h, transfer),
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
