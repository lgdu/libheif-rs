// SPDX-License-Identifier: LGPL-3.0-or-later
//! Convert one x265 output access unit into an hvc1 item.
use super::{Color, EncodeError, padded};
use crate::{Format, hevc::check_sps};
use heif_core::{ItemError, SingleImage};

pub(super) fn heic(
    nals: &[&[u8]],
    width: u32,
    height: u32,
    format: Format,
    color: Color,
) -> Result<Vec<u8>, EncodeError> {
    heic_coded(
        nals,
        width,
        height,
        format,
        color,
        (padded(width), padded(height)),
    )
}

pub(super) fn heic_coded(
    nals: &[&[u8]],
    width: u32,
    height: u32,
    format: Format,
    color: Color,
    padded_size: (u32, u32),
) -> Result<Vec<u8>, EncodeError> {
    use EncodeError::{Limit, Packet};
    let [vps, sps, pps, sample @ ..] = nals else {
        return Err(Packet);
    };
    // A single-layer x265 still picture carries one parameter set of each
    // type, then one independent picture, possibly split into slices.
    for (kind, nal) in (32u8..=34).zip([vps, sps, pps]) {
        if nal.len() < 3 || nal[..2] != [kind << 1, 1] || nal.len() > u16::MAX as usize {
            return Err(Packet);
        }
    }
    let mut picture = false;
    for nal in sample {
        if nal.len() < 3 || nal[0] & 0x81 != 0 || nal[1] != 1 {
            return Err(Packet);
        }
        match nal[0] >> 1 {
            16..=21 => {
                let first = nal[2] & 0x80 != 0;
                if first == picture {
                    return Err(Packet);
                }
                picture = true;
            }
            35..=40 => (), // delimiter, end, filler or SEI
            _ => return Err(Packet),
        }
    }
    if !picture {
        return Err(Packet);
    }
    let config = configuration(sps, padded_size, format)?;
    let image = SingleImage::Heic {
        config,
        parameters: [vps, sps, pps],
        nals: sample,
        padded_size,
    };
    match color {
        Color::Implicit => image.mux(width, height),
        Color::Identity => image.mux_with_color(width, height, format.bit_depth(), 0),
        Color::Planar => image.mux_planar(width, height, format.bit_depth(), format.chroma_id()),
        Color::Hdr(transfer) => image.mux_hdr10(width, height, transfer),
    }
    .map_err(|err| match err {
        ItemError::Limit => Limit,
        _ => Packet,
    })
}

fn configuration(
    sps: &[u8],
    padded_size: (u32, u32),
    format: Format,
) -> Result<[u8; 23], EncodeError> {
    use EncodeError::Packet;
    let profile = check_sps(&sps[2..], padded_size.0, padded_size.1, format).map_err(|_| Packet)?;
    // Accept the declared profile or a corresponding compatibility flag.
    // x265 uses range extensions for 10/12-bit intra and non-4:2:0 layouts.
    let compatible = |id: u8| profile[0] & 31 == id || profile[1] & (0x80 >> id) != 0;
    let valid = match format {
        // Kvazaar declares Main for 8-bit monochrome. check_sps already
        // required chroma_format_idc == 0 and matching bit depth.
        Format::I400 => compatible(1) || compatible(4),
        // x265 also emits RExt Main Intra for all-intra 8-bit sequences.
        Format::I420 => compatible(1) || compatible(3) || (compatible(4) && profile[6] & 0x20 != 0),
        Format::I420p10 => compatible(2) || compatible(4),
        _ => compatible(4),
    };
    if profile[0] >> 6 != 0 || !valid {
        return Err(Packet);
    }
    let mut config = [0; 23];
    config[0] = 1;
    config[1..13].copy_from_slice(&profile);
    // No segmentation/parallelism claim, equal channel depths, unspecified fps,
    // one temporal layer, SPS temporal nesting, four-byte lengths, 3 arrays.
    config[13..].copy_from_slice(&[
        0xf0,
        0,
        0xfc,
        0xfc | format.chroma_id(),
        0xf8 | (format.bit_depth() - 8),
        0xf8 | (format.bit_depth() - 8),
        0,
        0,
        0x0b | ((sps[2] & 1) << 2),
        3,
    ]);
    Ok(config)
}

/// x265_encoder_headers with bAnnexB disabled. Keep the original escaped
/// NALs in hvcC, but derive its profile fields from the unescaped SPS.
pub fn sequence_config(
    mut data: &[u8],
    size: (u32, u32),
    format: Format,
) -> Result<Vec<u8>, EncodeError> {
    use EncodeError::Packet;
    let mut config = vec![0; 23];
    for kind in 32..=34u8 {
        let (length, rest) = data.split_at_checked(4).ok_or(Packet)?;
        let len = u32::from_be_bytes(length.try_into().unwrap()) as usize;
        let (nal, rest) = rest.split_at_checked(len).ok_or(Packet)?;
        if len < 3 || len > u16::MAX as usize || nal[..2] != [kind << 1, 1] {
            return Err(Packet);
        }
        if kind == 33 {
            config[..23].copy_from_slice(&configuration(nal, size, format)?);
        }
        config.extend_from_slice(&[kind | 0x80, 0, 1]);
        config.extend_from_slice(&(len as u16).to_be_bytes());
        config.extend_from_slice(nal);
        data = rest;
    }
    if !data.is_empty() {
        return Err(Packet);
    }
    Ok(config)
}

#[cfg(test)]
mod tests {
    use super::*;
    use heif_core::{FileType, PrimaryItem};

    // Unmodified NALs from a synthetic black 128x96 RGB8 image via
    // libheif 1.23.7, x265 medium, quality 80.
    const VPS: &[u8] = &[
        0x40, 0x01, 0x0c, 0x01, 0xff, 0xff, 0x03, 0x70, 0x00, 0x00, 0x03, 0x00, 0x90, 0x00, 0x00,
        0x03, 0x00, 0x00, 0x03, 0x00, 0x1e, 0xba, 0x02, 0x40,
    ];
    const SPS: &[u8] = &[
        0x42, 0x01, 0x01, 0x03, 0x70, 0x00, 0x00, 0x03, 0x00, 0x90, 0x00, 0x00, 0x03, 0x00, 0x00,
        0x03, 0x00, 0x1e, 0xa0, 0x10, 0x20, 0x61, 0x65, 0xba, 0x92, 0x4a, 0x6b, 0x9b, 0x80, 0x86,
        0x83, 0x02, 0x00, 0x00, 0x03, 0x00, 0x32, 0x00, 0x00, 0x03, 0x00, 0x02, 0x10,
    ];
    const PPS: &[u8] = &[0x44, 0x01, 0xc1, 0x72, 0xb0, 0x22, 0x40];
    const IDR: &[u8] = &[
        0x28, 0x01, 0xaf, 0x04, 0xf8, 0x41, 0xae, 0xcc, 0x96, 0x6f, 0xfe, 0xf9, 0xfc, 0x23, 0xb7,
        0xb3, 0x54, 0xc6, 0x2e, 0x2c, 0x84, 0x4a, 0x2c, 0xb1, 0xb8, 0x5b, 0xf9, 0x80,
    ];

    #[test]
    fn configuration_uses_unescaped_profile_and_original_parameter_sets() {
        let file = heic(
            &[VPS, SPS, PPS, IDR],
            128,
            96,
            Format::I420,
            Color::Implicit,
        )
        .unwrap();
        assert_eq!(file.len(), 390);
        assert!(
            FileType::parse(&file)
                .unwrap()
                .compatible_brands()
                .any(|b| &b == b"miaf")
        );
        let parsed = PrimaryItem::parse(&file).unwrap();
        let hvcc = parsed.hevc_config.unwrap();
        // The three 00 00 03 escape sequences are absent from profile_tier_level.
        assert_eq!(&hvcc[1..13], &[3, 0x70, 0, 0, 0, 0x90, 0, 0, 0, 0, 0, 30]);
        let mut units = [VPS, SPS, PPS, IDR].into_iter();
        let format = crate::hevc::submit(&parsed, |nal| {
            assert_eq!(Some(nal), units.next());
            Ok(())
        })
        .unwrap();
        assert_eq!(format, Format::I420);
        assert_eq!(units.next(), None);
    }

    #[test]
    fn rejects_incomplete_or_mismatched_access_units() {
        let mut oversized = PPS.to_vec();
        oversized.resize(1 << 16, 0);
        for units in [
            &[VPS, SPS, PPS][..],
            &[VPS, SPS, &oversized, IDR],
            &[VPS, PPS, SPS, IDR],
            &[VPS, &SPS[..12], PPS, IDR],
            &[VPS, SPS, PPS, &IDR[..2]],
            &[VPS, SPS, PPS, &[0x28, 1, 0]],
            &[VPS, SPS, PPS, IDR, IDR],
        ] {
            assert_eq!(
                heic(units, 128, 96, Format::I420, Color::Implicit),
                Err(EncodeError::Packet)
            );
        }
        assert_eq!(
            heic(
                &[VPS, SPS, PPS, IDR],
                130,
                96,
                Format::I420,
                Color::Implicit
            ),
            Err(EncodeError::Packet)
        );
    }
}
