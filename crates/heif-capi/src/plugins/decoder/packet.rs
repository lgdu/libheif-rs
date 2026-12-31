// SPDX-License-Identifier: LGPL-3.0-or-later
//! The decoder ABI has no NAL length field. Configuration and media units
//! must have the same four-byte big-endian framing, even after a track or
//! description change. Reframe only for the plugin, never for raw reads.
use super::{BAD, Error, Failure, Limits, UNSUPPORTED, error};
use heif_core::{ItemError, scan_nal_units};
use std::borrow::Cow;

pub(crate) fn frame_packet<'a>(
    config: &[&[u8]],
    prefix: &[u8],
    sample: &'a [u8],
    width: usize,
    limits: &Limits,
) -> Result<Cow<'a, [u8]>, Error> {
    let mut len = config
        .iter()
        .try_fold(
            sample
                .len()
                .checked_add(prefix.len())
                .ok_or(Failure::Limit)?,
            |n, unit| n.checked_add(4)?.checked_add(unit.len()),
        )
        .ok_or(Failure::Limit)?;
    if width != 4 {
        if sample.is_empty() {
            return Err(Failure::Invalid.into());
        }
        // Validate the entire packet and charge the expanded size before a
        // single allocation. scan_nal_units also caps the number of units.
        scan_nal_units(sample, width, |unit| {
            if unit.is_empty() {
                return Err(ItemError::Invalid("empty NAL unit"));
            }
            len = len.checked_add(4 - width).ok_or(ItemError::Limit)?;
            Ok(())
        })
        .map_err(Failure::from)?;
    }
    if len > 256 << 20
        || [limits.max_memory_block_size, limits.max_total_memory]
            .iter()
            .any(|&cap| cap != 0 && len as u64 > cap)
    {
        return Err(Failure::Limit.into());
    }
    if len == sample.len() {
        return Ok(Cow::Borrowed(sample));
    }
    let mut data = Vec::new();
    data.try_reserve_exact(len).map_err(|_| Failure::Memory)?;
    let append = |out: &mut Vec<u8>, nal: &[u8]| {
        out.extend_from_slice(&(nal.len() as u32).to_be_bytes());
        out.extend_from_slice(nal);
    };
    for unit in config {
        append(&mut data, unit);
    }
    data.extend_from_slice(prefix);
    if width == 4 {
        data.extend_from_slice(sample);
    } else {
        scan_nal_units(sample, width, |unit| {
            append(&mut data, unit);
            Ok(())
        })
        .map_err(Failure::from)?;
    }
    Ok(Cow::Owned(data))
}

// Stop at SOF. Optional JPEG codec features must not be needed merely to
// check the dimensions of a sample going to an external plugin.
fn jpeg_sof(data: &[u8]) -> Result<&[u8], Error> {
    let mut data = data.strip_prefix(&[255, 216]).ok_or(BAD)?;
    loop {
        data = data.strip_prefix(&[255]).ok_or(BAD)?;
        while let Some(rest) = data.strip_prefix(&[255]) {
            data = rest;
        }
        let (&kind, segment) = data.split_first().ok_or(BAD)?;
        let (len, _) = segment.split_first_chunk::<2>().ok_or(BAD)?;
        let len = usize::from(u16::from_be_bytes(*len));
        if len < 2 || matches!(kind, 0 | 0xd0..=0xda) {
            return Err(Failure::Invalid.into());
        }
        let (header, rest) = segment.split_at_checked(len).ok_or(BAD)?;
        if matches!(kind, 0xc0..=0xc3 | 0xc5..=0xc7 | 0xc9..=0xcb | 0xcd..=0xcf) {
            return Ok(header);
        }
        data = rest;
    }
}

fn jpeg_dimensions(header: &[u8]) -> Result<(u32, u32), Error> {
    let header = header.first_chunk::<7>().ok_or(BAD)?;
    let height = u16::from_be_bytes([header[3], header[4]]);
    let width = u16::from_be_bytes([header[5], header[6]]);
    if width == 0 || height == 0 {
        return Err(Failure::Invalid.into());
    }
    Ok((u32::from(width), u32::from(height)))
}

pub(crate) fn jpeg_area(data: &[u8]) -> Result<u64, Error> {
    let (width, height) = jpeg_dimensions(jpeg_sof(data)?)?;
    Ok(u64::from(width) * u64::from(height))
}

/// An encoder must return a complete image in the negotiated layout.
pub(crate) fn check_jpeg_still(data: &[u8], size: (u32, u32), chroma: i32) -> Result<(), Error> {
    let header = jpeg_sof(data)?;
    if !data.ends_with(&[0xff, 0xd9])
        || jpeg_dimensions(header)? != size
        || jpeg_layout(header) != Some((8, chroma))
    {
        return Err(BAD);
    }
    Ok(())
}

/// Metadata-only path. If jpgC ends in the middle of a marker, leave
/// precision unknown until the fully budgeted packet is assembled at decode.
pub(crate) fn jpeg_format(item: &heif_core::PrimaryItem<'_>) -> Option<(i32, i32)> {
    let header = jpeg_sof(item.jpeg_config.unwrap_or_default())
        .or_else(|_| jpeg_sof(&item.data))
        .ok()?;
    jpeg_layout(header)
}

fn jpeg_layout(header: &[u8]) -> Option<(i32, i32)> {
    let components = usize::from(*header.get(7)?);
    if header.len() != 8 + 3 * components {
        return None;
    }
    let chroma = match components {
        1 => 0,
        3 if header[12] == header[15] => {
            let y = header[9];
            let uv = header[12];
            match (y >> 4, y & 15, uv >> 4, uv & 15) {
                (w, h, u, v)
                    if (1..=4).contains(&u) && (1..=4).contains(&v) && w <= 4 && h <= 4 =>
                {
                    if (w, h) == (2 * u, 2 * v) {
                        1
                    } else if (w, h) == (2 * u, v) {
                        2
                    } else if (w, h) == (u, v) {
                        3
                    } else {
                        99
                    }
                }
                _ => 99,
            }
        }
        _ => 99,
    };
    Some((i32::from(header[2]), chroma))
}

fn check_area(area: u64, size: (u32, u32), limits: &Limits) -> Result<(), Error> {
    let maximum = if limits.max_image_size_pixels == 0 {
        64 << 20
    } else {
        limits.max_image_size_pixels.min(64 << 20)
    };
    if area > heif_core::coded_pixel_limit(size, 64, maximum) {
        return Err(Failure::Limit.into());
    }
    Ok(())
}

pub(super) fn still_packet<'a>(
    item: &'a heif_core::PrimaryItem<'_>,
    limits: &Limits,
) -> Result<Cow<'a, [u8]>, Error> {
    let size = (item.width, item.height);
    match &item.kind {
        b"vvc1" => {
            let cfg = heif_core::VvcEntry::parse(item.vvc_config.ok_or(Failure::Invalid)?)
                .map_err(Failure::from)?;
            let (w, h) = cfg.coded_dimensions();
            check_area(u64::from(w) * u64::from(h), size, limits)?;
            // A single vvc1 item needs one independent access unit. This
            // also validates every NAL length and forbids parameter set
            // substitution before handing bytes to either plugin.
            if cfg.dimensions() != size {
                return Err(Failure::ImageSize.into());
            }
            if !cfg.is_irap(&item.data).map_err(Failure::from)? {
                return Err(Failure::Invalid.into());
            }
            frame_packet(
                cfg.config_nals(),
                &[],
                &item.data,
                cfg.nal_length_size,
                limits,
            )
        }
        b"avc1" => {
            let (cfg, idr) =
                heif_core::AvcEntry::parse_picture(item.avc_config.ok_or(BAD)?, &item.data, size)
                    .map_err(Failure::from)?;
            let (w, h) = cfg.coded_dimensions();
            check_area(u64::from(w) * u64::from(h), size, limits)?;
            if !idr || cfg.dimensions() != size {
                return Err(Failure::ImageSize.into());
            }
            frame_packet(
                cfg.config_nals(),
                &[],
                &item.data,
                cfg.nal_length_size,
                limits,
            )
        }
        b"jpeg" => {
            let packet = frame_packet(
                &[],
                item.jpeg_config.unwrap_or_default(),
                &item.data,
                4,
                limits,
            )?;
            check_area(jpeg_area(&packet)?, size, limits)?;
            Ok(packet)
        }
        b"j2k1" => {
            let packet = frame_packet(&[], &[], &item.data, 4, limits)?;
            check_j2k(&packet, item.jpeg_config, size, limits)?;
            Ok(packet)
        }
        _ => Err(UNSUPPORTED),
    }
}

fn check_j2k(
    packet: &[u8],
    config: Option<&[u8]>,
    size: (u32, u32),
    limits: &Limits,
) -> Result<(), Error> {
    use heif_core::{ItemError, jpeg2000};
    let invalid = error(2, 140, c"Invalid JPEG 2000 codestream");
    let map = |e| match e {
        ItemError::Limit => Failure::Limit.into(),
        ItemError::Unsupported(_) => UNSUPPORTED,
        _ => invalid,
    };
    let h = jpeg2000::MainHeader::parse(packet).map_err(map)?;
    check_area(u64::from(h.width) * u64::from(h.height), size, limits)?;
    if limits.max_components != 0 && h.components.len() > limits.max_components as usize {
        return Err(Failure::Limit.into());
    }
    if h.components.iter().any(|c| c.signed) {
        return Err(UNSUPPORTED);
    }
    let budget = [limits.max_memory_block_size, limits.max_total_memory]
        .into_iter()
        .filter(|&n| n > 0)
        .min()
        .unwrap_or(0);
    h.check_tile_budget(packet.len(), limits.max_number_of_tiles, budget)
        .map_err(map)?;
    if !packet.ends_with(&[0xff, 0xd9]) {
        return Err(Failure::Decode.into());
    }
    let codestream = jpeg2000::Codestream::parse(packet).map_err(map)?;
    codestream
        .check_header(config.ok_or(invalid)?)
        .map_err(map)?;
    if (codestream.width, codestream.height) != size {
        return Err(Failure::ImageSize.into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn jpeg_still_checks_negotiated_layout_at_the_marker_boundary() {
        // A quantization value may be FF followed by a byte in C0..CF.
        // Do not interpret it as a SOF marker inside the DQT segment.
        let mut jpeg = vec![0xff, 0xd8, 0xff, 0xdb, 0, 67, 0];
        jpeg.extend([1; 62]);
        jpeg.extend([0xff, 0xcb]);
        jpeg.extend([
            0xff, 0xc0, 0, 17, 8, 0, 48, 0, 64, 3, 1, 0x22, 0, 2, 0x11, 0, 3, 0x11, 0,
        ]);
        jpeg.extend([
            0xff, 0xda, 0, 12, 3, 1, 0, 2, 0, 3, 0, 0, 63, 0, 0, 0xff, 0xd9,
        ]);
        assert!(check_jpeg_still(&jpeg, (64, 48), 1).is_ok());
        assert!(check_jpeg_still(&jpeg, (48, 64), 1).is_err());
        assert!(check_jpeg_still(&jpeg, (64, 48), 3).is_err());
        for end in 0..jpeg.len() {
            assert!(check_jpeg_still(&jpeg[..end], (64, 48), 1).is_err());
        }
        jpeg[75] = 12;
        assert!(check_jpeg_still(&jpeg, (64, 48), 1).is_err());
    }

    #[test]
    fn short_prefixes_include_config_and_charge_expansion() {
        let mut limits = Limits::default();
        let expected: &[u8] = &[0, 0, 0, 1, 7, 0, 0, 0, 2, 8, 9, 0, 0, 0, 1, 10];
        let config: &[&[u8]] = &[&[7]];
        for (width, bytes) in [(1, &[2, 8, 9, 1, 10][..]), (2, &[0, 2, 8, 9, 0, 1, 10][..])] {
            limits.max_memory_block_size = expected.len() as u64;
            let packet = frame_packet(config, &[], bytes, width, &limits)
                .ok()
                .unwrap();
            assert_eq!(packet.as_ref(), expected);
            limits.max_memory_block_size -= 1;
            assert!(frame_packet(config, &[], bytes, width, &limits).is_err());
        }
        limits.max_memory_block_size += 1;
        assert!(matches!(
            frame_packet(&[], &[], expected, 4, &limits),
            Ok(Cow::Borrowed(_))
        ));
    }

    #[test]
    fn reject_malformed_short_prefixes() {
        for (width, bytes) in [
            (1, &[][..]),
            (1, &[0]),
            (1, &[1, 7, 2, 8]),
            (2, &[0]),
            (2, &[1, 0, 8]),
            (3, &[0, 0, 1, 7]),
        ] {
            assert!(frame_packet(&[], &[], bytes, width, &Limits::default()).is_err());
        }
    }
}
