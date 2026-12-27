// SPDX-License-Identifier: LGPL-3.0-or-later
/*
  MIT License

  Copyright (c) 2026 Dirk Farin <dirk.farin@gmail.com>

  Permission is hereby granted, free of charge, to any person obtaining a copy
  of this software and associated documentation files (the "Software"), to deal
  in the Software without restriction, including without limitation the rights
  to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
  copies of the Software, and to permit persons to whom the Software is
  furnished to do so, subject to the following conditions:

  The above copyright notice and this permission notice shall be included in all
  copies or substantial portions of the Software.

  THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
  IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
  FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
  AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
  LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
  OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
  SOFTWARE.
*/
//! Port of libheif 1.23.7 tests/hevc_sps.cc.
use super::*;

// hvcC SPS from upstream rainbow-451x461.heic, including emulation prevention.
const RAINBOW: &[u8] = &[
    0x42, 0x01, 0x01, 0x03, 0x70, 0x00, 0x00, 0x03, 0x00, 0x90, 0x00, 0x00, 0x03, 0x00, 0x00, 0x03,
    0x00, 0x3f, 0xa0, 0x0e, 0x48, 0x07, 0x47, 0x75, 0x96, 0xea, 0x49, 0x29, 0xae, 0x6e, 0x02, 0x1a,
    0x0c, 0x08, 0x00, 0x00, 0x03, 0x00, 0xc8, 0x00, 0x00, 0x03, 0x00, 0x08, 0x40,
];

fn invalid_sps() -> Vec<u8> {
    let mut nal = RAINBOW.to_vec();
    assert_eq!(nal[18] & 0xf0, 0xa0);
    nal[18] = 0x94 | (nal[18] & 3);
    nal
}

fn frame(nals: &[&[u8]]) -> Vec<u8> {
    let mut packet = Vec::new();
    for nal in nals {
        packet.extend((nal.len() as u32).to_be_bytes());
        packet.extend_from_slice(nal);
    }
    packet
}

#[test]
fn sublayer_profile_88_bits() {
    // General PTL, both sub-layer flags, fourteen reserved bits, sub-layer PTL.
    let profile = [1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 120];
    let mut nal = vec![0x42, 1, 3];
    nal.extend(profile);
    nal.extend([0xc0, 0]);
    nal.extend(profile);
    // Exp-Golomb: id=0, chroma=1, 64x48. No crop, both depths 8.
    nal.extend([0xa0, 0x20, 0x83, 0x16]);
    assert_eq!(
        checked_sps(&nal[2..], 64, 48, Format::I420),
        Ok((profile, (64, 48)))
    );
}

#[test]
fn later_invalid_sps() {
    let mut config = [0u8; 23].to_vec();
    config[0] = 1;
    config[16] = 1;
    config[21] = 3;
    config[22] = 3;
    for (kind, bytes) in [(32, &[64, 1, 0][..]), (33, RAINBOW), (34, &[68, 1, 0])] {
        config.extend([kind, 0, 1]);
        config.extend((bytes.len() as u16).to_be_bytes());
        config.extend_from_slice(bytes);
    }
    let entry = heif_core::HevcEntry::parse(&config).unwrap();
    assert_eq!(
        sequence_coded_pixels(&entry, &frame(&[RAINBOW]), (452, 462)),
        Ok(456 * 464)
    );
    let packet = frame(&[RAINBOW, &invalid_sps()]);
    assert_eq!(
        sequence_coded_pixels(&entry, &packet, (452, 462)),
        Err(Invalid("SPS chroma_format_idc"))
    );
}

#[test]
fn conformance_window() {
    let (_, coded) = checked_sps(&RAINBOW[2..], 452, 462, Format::I420).unwrap();
    assert_eq!(coded, (456, 464));
    // checked_sps verifies the visible width and height, chroma and both
    // channel depths. Changing any expected field must fail.
    assert!(check_sps(&RAINBOW[2..], 456, 464, Format::I420).is_err());
    assert!(check_sps(&RAINBOW[2..], 452, 462, Format::I420p10).is_err());
    assert!(check_sps(&RAINBOW[2..], 452, 462, Format::I444).is_err());
}

#[cfg(feature = "encode")]
#[test]
fn constraint_flags_roundtrip() {
    let headers = frame(&[&[64, 1, 0], RAINBOW, &[68, 1, 0]]);
    let mut config = crate::encoder::sequence_config(&headers, (452, 462), Format::I420).unwrap();
    assert_eq!(config[1] & 31, 3);
    assert_eq!(&config[6..12], &[0x90, 0, 0, 0, 0, 0]);
    for bit in [8, 23, 47] {
        config[6 + bit / 8] |= 0x80 >> (bit % 8);
    }
    assert_eq!(&config[6..12], &[0x90, 0x80, 1, 0, 0, 1]);
    let entry = heif_core::HevcEntry::parse(&config).unwrap();
    let file = heif_core::SingleImage::Heic {
        config: config[..23].try_into().unwrap(),
        parameters: entry.config_nals().try_into().unwrap(),
        nals: &[&[38, 1, 128]],
        padded_size: (452, 462),
    }
    .mux_planar(452, 462, 8, 1)
    .unwrap();
    let index = heif_core::ImageIndex::parse(&file).unwrap();
    let saved = index
        .resolve(index.primary_id())
        .unwrap()
        .hevc_config
        .unwrap();
    let parsed = heif_core::HevcEntry::parse(saved).unwrap();
    assert_eq!(parsed.hevc_config[6..12], config[6..12]);
}

#[test]
fn reject_chroma_format_idc_four() {
    assert_eq!(
        check_sps(&invalid_sps()[2..], 452, 462, Format::I420),
        Err(Invalid("SPS chroma_format_idc"))
    );
}
