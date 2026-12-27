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
//! Port of libheif 1.23.7 tests/av1_coded_size.cc.
use super::{tests::reduced, *};
use crate::writer::BitWriter;

fn size(config: &[u8]) -> Result<(u32, u32)> {
    let mut h = Headers::default();
    scan(config, true, 0, &mut h)?;
    Ok((h.width, h.height))
}

fn normalize(sample: &[u8]) -> Result<Cow<'_, [u8]>> {
    still_packet(&[], sample, (8192, 4096), 0, u64::MAX)
}

fn timed(zeros: usize) -> Vec<u8> {
    let mut bits = BitWriter::default();
    // Normal header, equal_picture_interval and a UVLC of the requested width.
    for (v, n) in [
        (1, 6),
        (1, 32),
        (1, 32),
        (1, 1),
        (0, zeros),
        (1, 1),
        (0, zeros),
        (0, 19),
        (16, 5),
        (0, 1),
        (255, 8),
        (8191, 16),
        (4095, 16),
        (0b000100101011111001000000000, 27),
        (1, 1),
    ] {
        bits.put(v, n);
    }
    assert!(bits.0.len() < 128);
    let mut obu = vec![0x0a, bits.0.len() as u8];
    obu.extend(bits.0);
    obu
}

#[test]
fn largest_header() {
    let data = [reduced(64, 64), reduced(8192, 4096)].concat();
    assert_eq!(size(&data), Ok((8192, 4096)));
}

#[test]
fn uvlc_21_and_31() {
    for zeros in [21, 31] {
        let obu = timed(zeros);
        assert_eq!(size(&obu), Ok((8192, 4096)));
        assert_eq!(sequence_config(&obu[2..], 0, 12), Ok([0x81, 16, 12, 0]));
        eprintln!("p173 118={zeros}");
    }
}

#[test]
fn uvlc_32_rejected() {
    let obu = timed(32);
    assert_eq!(size(&obu), Err(Error::Invalid("AV1 timing interval")));
    assert_eq!(
        sequence_config(&obu[2..], 0, 12),
        Err(Error::Invalid("AV1 timing interval"))
    );
}

#[test]
fn empty_delimiter() {
    let mut data = reduced(64, 48);
    data.extend([0x12, 0]);
    assert_eq!(size(&data), Ok((64, 48)));
}

#[test]
fn unsized_configuration() {
    for header in [0, 0x10, 0x78] {
        let data = [reduced(64, 64), vec![header], reduced(8192, 4096)].concat();
        assert_eq!(
            size(&data),
            Err(Error::Invalid("unsized AV1 configuration OBU"))
        );
        eprintln!("p173 167={header:#04x}");
    }
}

#[test]
fn size_terminal_obu() {
    for header in [0x10, 0x78] {
        let mut data = reduced(64, 48);
        let pos = data.len();
        data.extend([header, 0xaa, 0xbb]);
        let out = normalize(&data).unwrap();
        assert_eq!(&out[pos..], &[header | 2, 2, 0xaa, 0xbb]);
        assert_eq!(size(&out), Ok((64, 48)));
        eprintln!("p173 184={header:#04x}");
    }
}

#[test]
fn unsized_sequence_header() {
    let expected = reduced(320, 240);
    let mut data = vec![8];
    data.extend_from_slice(&expected[2..]);
    let out = normalize(&data).unwrap();
    assert_eq!(out.as_ref(), expected);
    assert_eq!(size(&out), Ok((320, 240)));
}

#[test]
fn count_frames_in_both_regions() {
    let config = [0x32, 1, 0].repeat(3);
    let sample = [0x1a, 1, 0, 0x22, 1, 0].repeat(6);
    assert_eq!(coded_work(&config, &[]), Ok((0, 3)));
    assert_eq!(coded_work(&config, &sample), Ok((0, 9)));
}

#[test]
fn opaque_payload() {
    let mut data = reduced(64, 64);
    let pos = data.len();
    data.push(0);
    let payload = reduced(8192, 4096);
    data.extend(&payload);
    let out = normalize(&data).unwrap();
    assert_eq!(&out[pos..pos + 2], &[2, payload.len() as u8]);
    assert_eq!(&out[pos + 2..], payload);
    assert_eq!(size(&out), Ok((64, 64)));
}

#[test]
fn size_after_extension() {
    assert_eq!(
        normalize(&[0x14, 0xab, 0xca, 0xfe]).unwrap().as_ref(),
        &[0x16, 0xab, 2, 0xca, 0xfe]
    );
}

#[test]
fn multibyte_size() {
    let mut data = vec![0xaa; 301];
    data[0] = 0x10;
    let out = normalize(&data).unwrap();
    assert_eq!(out.len(), 303);
    assert_eq!(&out[..3], &[0x12, 0xac, 2]);
}

#[test]
fn preserve_config_prefix() {
    let data = [0, 0x10, 0xaa];
    let (prefix, sample) = data.split_at(1);
    let last = scan(sample, false, 0, &mut Headers::default()).unwrap();
    let out = normalized_packet(prefix, sample, last, data.len()).unwrap();
    assert_eq!(out.as_ref(), &[0, 0x12, 1, 0xaa]);
    assert_eq!(
        size(&out[..1]),
        Err(Error::Invalid("unsized AV1 configuration OBU"))
    );
    assert!(still_packet(prefix, sample, (1, 1), 0, u64::MAX).is_err());
}

#[test]
fn malformed_size_prevents_normalization() {
    assert_eq!(normalize(&[0x12, 8]), Err(Error::Truncated));
}

#[test]
fn truncated_size() {
    assert_eq!(size(&[0x0a, 0x80]), Err(Error::Truncated));
}

#[test]
fn malformed_sequence_header() {
    assert!(size(&[0x0a, 0]).is_err());
}

#[test]
fn oversized_obu() {
    assert_eq!(size(&[0x12, 8]), Err(Error::Truncated));
}
