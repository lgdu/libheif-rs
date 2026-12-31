// SPDX-License-Identifier: LGPL-3.0-or-later
//! AVIF still-picture framing and sequence-header dimensions.
use crate::{
    boxes::{ItemError as Error, Result},
    coded_pixel_limit,
    nal::Bits,
};
use std::borrow::Cow;
mod layers;
mod temporal;
pub use layers::{LayerIndex, index_layers};
pub use temporal::{TemporalUnit, temporal_layers, temporal_units};

const PACKET_LIMIT: usize = 256 << 20;

// AV1 section 5.5.1, sequence_header_obu through max_frame_height_minus_1.
// We need the coded dimensions even if the decoder selects a smaller layer.
#[derive(Default)]
struct Headers {
    width: u32,
    height: u32,
    required_layers: u8,
    frame_layers: u8,
    pictures: usize,
    selected_idc: Option<u16>,
}

fn dimensions(payload: &[u8], point: u8, headers: &mut Headers) -> Result<Option<(u8, bool)>> {
    let mut primary = None;
    let mut bits = Bits(payload, 0);
    bits.read(4)?; // profile and still_picture
    if bits.read(1)? != 0 {
        bits.read(5)?; // reduced header has a single operating point
    } else {
        let mut delay_bits = 0;
        if bits.read(1)? != 0 {
            bits.read(64)?; // timing_info
            if bits.read(1)? != 0 {
                // libheif 1.23.7 only accepts intervals representable
                // with a complete UVLC prefix of at most 31 zero bits.
                let mut zeros = 0;
                while bits.read(1)? == 0 {
                    zeros += 1;
                    if zeros >= 32 {
                        return Err(Error::Invalid("AV1 timing interval"));
                    }
                }
                bits.read(zeros)?;
            }
            if bits.read(1)? != 0 {
                delay_bits = bits.read(5)? as usize + 1;
                bits.read(42)?; // time scale and removal/presentation lengths
            }
        }
        let initial_delay = bits.read(1)? != 0;
        let points = bits.read(5)? + 1;
        for index in 0..points {
            let idc = bits.read(12)?;
            if index == u32::from(point) {
                headers.selected_idc = Some(idc as u16);
                // An operating point promises its highest spatial layer.
                // Lower layers alone cannot stand in for that picture.
                let mask = (idc >> 8) as u8;
                if mask != 0 {
                    headers.required_layers |= 0x80 >> mask.leading_zeros();
                }
            }
            let level = bits.read(5)? as u8;
            let tier = level > 7 && bits.read(1)? != 0;
            if points == 1 && idc == 0 && !initial_delay && delay_bits == 0 {
                primary = Some((level, tier));
            }
            if delay_bits != 0 && bits.read(1)? != 0 {
                bits.read(2 * delay_bits + 1)?;
            }
            if initial_delay && bits.read(1)? != 0 {
                bits.read(4)?;
            }
        }
    }
    let w = bits.read(4)? as usize + 1;
    let h = bits.read(4)? as usize + 1;
    headers.width = headers.width.max(bits.read(w)? + 1);
    headers.height = headers.height.max(bits.read(h)? + 1);
    Ok(primary)
}

/// av1C for a single, non-layered sequence. The encoder supplies the
/// negotiated bit-depth and sampling flags. Read the level and tier from
/// the same validated sequence header used by coded-size admission.
#[doc(hidden)]
pub fn sequence_config(payload: &[u8], profile: u8, flags: u8) -> Result<[u8; 4]> {
    let (level, tier) = dimensions(payload, 0, &mut Headers::default())?
        .ok_or(Error::Unsupported("AV1 track operating points"))?;
    if payload[0] >> 5 != profile || payload[0] & 0x18 != 0 {
        return Err(Error::Invalid("AV1 sequence profile"));
    }
    Ok([
        0x81,
        (profile << 5) | level,
        (u8::from(tier) << 7) | (flags & 0x7c),
        0,
    ])
}

fn length(data: &mut &[u8]) -> Result<usize> {
    let mut n = 0u64;
    for shift in (0..56).step_by(7) {
        let (&byte, rest) = data.split_first().ok_or(Error::Truncated)?;
        *data = rest;
        n |= u64::from(byte & 0x7f) << shift;
        if byte < 128 {
            return usize::try_from(n).map_err(|_| Error::Limit);
        }
    }
    Err(Error::Invalid("AV1 OBU length"))
}

// Scan av1C and the item separately. Never search inside a payload for
// another OBU. Return offsets only if the terminal item OBU needs a size.
fn scan(
    region: &[u8],
    config: bool,
    point: u8,
    headers: &mut Headers,
) -> Result<Option<(usize, usize)>> {
    let mut data = region;
    while let Some((&header, tail)) = data.split_first() {
        let start = region.len() - data.len();
        data = tail
            .get(usize::from(header & 4 != 0)..)
            .ok_or(Error::Truncated)?;
        let sized = header & 2 != 0;
        let n = if sized {
            length(&mut data)?
        } else if config {
            return Err(Error::Invalid("unsized AV1 configuration OBU"));
        } else {
            data.len()
        };
        let (payload, rest) = data.split_at_checked(n).ok_or(Error::Truncated)?;
        let kind = (header >> 3) & 15;
        if matches!(kind, 3 | 6) {
            headers.pictures += 1;
        }
        match kind {
            1 => {
                dimensions(payload, point, headers)?;
            }
            // Frame header or complete frame. The extension byte, when
            // present, was already bounds checked above.
            3 | 6 if !config => {
                let spatial_id = if header & 4 == 0 {
                    0
                } else {
                    (tail[0] >> 3) & 3
                };
                headers.frame_layers |= 1 << spatial_id;
            }
            _ => {}
        }
        if !sized {
            return Ok(Some((start, region.len() - n)));
        }
        data = rest;
    }
    Ok(None)
}

/// Largest coded area declared by the combined AV1 configuration and
/// sample headers. This checks dimensions independently of frame/layer
/// availability so a container reader can apply its budget before decode.
/// No sequence header yields zero. For non-default operating points this
/// describes the whole sequence, not necessarily the selected layer.
pub fn coded_pixels(config_obus: &[u8], sample: &[u8]) -> Result<u64> {
    Ok(coded_work(config_obus, sample)?.0)
}

/// Largest uncropped area and number of frame headers / complete frames in
/// both regions of a single AV1 submission. Tile group OBUs add no pictures.
pub fn coded_work(config_obus: &[u8], sample: &[u8]) -> Result<(u64, usize)> {
    let mut headers = Headers::default();
    scan(config_obus, true, 0, &mut headers)?;
    scan(sample, false, 0, &mut headers)?;
    Ok((
        u64::from(headers.width) * u64::from(headers.height),
        headers.pictures,
    ))
}

/// Form the packet for an AVIF still from configOBUs (without the four
/// av1C bytes) and the item payload. Check all sequence headers against
/// the ispe-derived pixel budget and the caller's hard pixel limit.
/// For a non-default operating point the decoder must enforce ispe on
/// each selected layer. The hard limit still bounds the entire sequence.
/// Normal sized items without configOBUs are borrowed without copying.
pub fn still_packet<'a>(
    config_obus: &[u8],
    sample: &'a [u8],
    ispe: (u32, u32),
    point: u8,
    upper: u64,
) -> Result<Cow<'a, [u8]>> {
    let size = config_obus
        .len()
        .checked_add(sample.len())
        .filter(|&n| n <= PACKET_LIMIT)
        .ok_or(Error::Limit)?;
    let mut headers = Headers::default();
    scan(config_obus, true, point, &mut headers)?;
    let last = scan(sample, false, point, &mut headers)?;
    if headers.frame_layers != 0 && headers.required_layers & !headers.frame_layers != 0 {
        return Err(Error::Unsupported("AV1 picture layout"));
    }
    let limit = if point == 0 {
        coded_pixel_limit(ispe, 128, upper)
    } else {
        upper
    };
    if u64::from(headers.width) * u64::from(headers.height) > limit {
        return Err(Error::Limit);
    }
    normalized_packet(config_obus, sample, last, size)
}

// Normalization acts only on the sample bytes. The caller validates the
// configuration separately before using the packet for any decoder.
fn normalized_packet<'a>(
    config_obus: &[u8],
    sample: &'a [u8],
    last: Option<(usize, usize)>,
    size: usize,
) -> Result<Cow<'a, [u8]>> {
    if config_obus.is_empty() && last.is_none() {
        return Ok(Cow::Borrowed(sample));
    }
    let mut packet = Vec::new();
    let mut size_field = [0u8; 5];
    let mut bytes = 0;
    if let Some((_, payload)) = last {
        let mut n = sample.len() - payload;
        loop {
            size_field[bytes] = (n & 127) as u8;
            n >>= 7;
            bytes += 1;
            if n == 0 {
                break;
            }
            size_field[bytes - 1] |= 128;
        }
    }
    if size + bytes > PACKET_LIMIT {
        return Err(Error::Limit);
    }
    packet
        .try_reserve_exact(size + bytes)
        .map_err(|_| Error::Limit)?;
    packet.extend_from_slice(config_obus);
    if let Some((start, payload)) = last {
        packet.extend_from_slice(&sample[..payload]);
        packet[config_obus.len() + start] |= 2;
        packet.extend_from_slice(&size_field[..bytes]);
        packet.extend_from_slice(&sample[payload..]);
    } else {
        packet.extend_from_slice(sample);
    }
    Ok(Cow::Owned(packet))
}

#[cfg(test)]
mod av1_coded_size;

#[cfg(test)]
mod tests {
    use super::*;
    pub(super) fn reduced(w: u32, h: u32) -> Vec<u8> {
        let mut bits = vec![0, 0, 0, 1, 1, 0, 0, 0, 0, 0];
        for (value, len) in [(15, 4), (15, 4), (w - 1, 16), (h - 1, 16)] {
            bits.extend((0..len).rev().map(|shift| ((value >> shift) & 1) as u8));
        }
        let mut obu = vec![10, 7];
        bits.resize(56, 0);
        obu.extend(
            bits.chunks_exact(8)
                .map(|b| b.iter().fold(0, |v, x| v * 2 + x)),
        );
        obu
    }
    #[test]
    fn both_regions_count_and_dimensions_are_independent() {
        let a = reduced(512, 64);
        let b = reduced(64, 512);
        assert_eq!(coded_pixels(&a, &b), Ok(512 * 512));
        assert_eq!(coded_pixels(&[], &[]), Ok(0));
        assert_eq!(
            coded_work(&[0x1a, 0], &[0x22, 1, 0, 0x32, 1, 0]),
            Ok((0, 2))
        );
        assert!(matches!(
            still_packet(&[], &a, (64, 64), 0, 65536).unwrap(),
            Cow::Borrowed(_)
        ));
        assert_eq!(still_packet(&a, &b, (64, 64), 0, 65536), Err(Error::Limit));
        assert_eq!(
            still_packet(&[], &[a, b].concat(), (64, 64), 0, 65536),
            Err(Error::Limit)
        );
        let edge = reduced(640, 384);
        assert!(still_packet(&[], &edge, (512, 256), 0, u64::MAX).is_ok());
        assert_eq!(
            still_packet(&edge, &[], (512, 256), 0, 640 * 384 - 1),
            Err(Error::Limit)
        );
        assert_eq!(
            still_packet(&[], &edge, (512, 255), 0, u64::MAX),
            Err(Error::Limit)
        );
    }
    #[test]
    fn spatial_layer_size_does_not_override_the_sequence_cap() {
        let header = reduced(1436, 730);
        let cap = 1436 * 730;
        assert_eq!(
            still_packet(&[], &header, (360, 182), 0, cap),
            Err(Error::Limit)
        );
        assert!(still_packet(&[], &header, (360, 182), 2, cap).is_ok());
        assert_eq!(
            still_packet(&[], &header, (360, 182), 2, cap - 1),
            Err(Error::Limit)
        );
    }

    #[test]
    fn terminal_payload_is_opaque_and_sized_once() {
        let mut input = vec![0x7c, 0];
        input.extend(reduced(4096, 4096));
        input.resize(130, 0);
        let packet = still_packet(&[0x12, 0], &input, (1, 1), 0, 65536).unwrap();
        assert_eq!(&packet[..6], &[0x12, 0, 0x7e, 0, 128, 1]);
        assert_eq!(&packet[6..], &input[2..]);
        assert_eq!(
            still_packet(&input, &[], (1, 1), 0, 65536),
            Err(Error::Invalid("unsized AV1 configuration OBU"))
        );
        for data in [&[10, 3, 0][..], &[10, 1, 0], &[14], &[10, 128]] {
            assert!(still_packet(&[], data, (1, 1), 0, 65536).is_err());
        }
    }
}
