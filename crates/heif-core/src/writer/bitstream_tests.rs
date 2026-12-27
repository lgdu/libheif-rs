// SPDX-License-Identifier: LGPL-3.0-or-later
/*
  MIT License

  Copyright (c) 2024 Brad Hards <bradh@frogmouth.net>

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
//! Port of libheif 1.23.7 tests/bitstream_tests.cc.
use super::BitWriter;
use crate::{boxes::Reader, nal::Bits};

const INPUT: &[u8] = &[0x7f, 0xf1, 0x41, 0x87, 0x8f];

#[test]
fn read_bits() {
    let mut bits = Bits(INPUT, 0);
    for (width, value) in [(8, 127), (4, 15), (4, 1), (3, 2), (3, 0), (11, 0x30f)] {
        assert_eq!(bits.read(width), Ok(value));
    }
}

#[test]
fn read_uint8() {
    let mut bits = Bits(INPUT, 0);
    for (width, value) in [(8, 127), (4, 15), (4, 1), (3, 2), (3, 0), (8, 0x61)] {
        assert_eq!(u8::try_from(bits.read(width).unwrap()), Ok(value));
    }
}

#[test]
fn read_uint32() {
    let mut bits = Bits(INPUT, 0);
    assert_eq!(bits.read(8), Ok(127));
    assert_eq!(bits.read(1), Ok(1));
    assert_eq!(bits.read(30), Ok(0b111000101000001100001111000111));
}

#[test]
fn write_flags() {
    let mut writer = BitWriter::default();
    for bit in [1, 0, 1, 1, 0, 0, 1, 0] {
        writer.put(bit, 1);
    }
    assert_eq!(writer.0, [0xb2]);
}

#[test]
fn write_multiple_fields() {
    let mut writer = BitWriter::default();
    writer.put(1, 2);
    writer.put(6, 3);
    writer.put(5, 3);
    assert_eq!(writer.0, [0x75]);
}

#[test]
fn write_cross_byte() {
    let mut writer = BitWriter::default();
    writer.put(31, 5);
    writer.put(7, 6);
    assert_eq!(writer.0, [0xf8, 0xe0]);
}

#[test]
fn write_uint16() {
    let mut writer = BitWriter::default();
    writer.put(0x1234, 16);
    assert_eq!(writer.0, [0x12, 0x34]);
}

#[test]
fn write_uint32() {
    let mut writer = BitWriter::default();
    writer.put(0xdeadbeef, 32);
    assert_eq!(writer.0, [0xde, 0xad, 0xbe, 0xef]);
}

#[test]
fn align_partial() {
    let mut writer = BitWriter::default();
    writer.put(5, 3);
    assert_eq!(writer.1, 3);
    writer.align();
    assert_eq!(writer.1, 8);
    writer.put(255, 8);
    assert_eq!(writer.0, [0xa0, 255]);
}

#[test]
fn align_complete() {
    let mut writer = BitWriter::default();
    writer.put(0xab, 8);
    writer.align();
    writer.put(0xcd, 8);
    assert_eq!(writer.0, [0xab, 0xcd]);
}

#[test]
fn write_bytes() {
    let mut writer = BitWriter::default();
    writer.put(0xaa, 8);
    writer.bytes(&[1, 2, 3]);
    assert_eq!(writer.0, [0xaa, 1, 2, 3]);
}

#[test]
fn mixed_fields_roundtrip() {
    let fields = [
        (2, 2),
        (0, 1),
        (1, 1),
        (1, 1),
        (0, 1),
        (1, 1),
        (0, 1),
        (1, 1),
        (0, 1),
        (1, 1),
        (1, 2),
        (4, 3),
        (1, 1),
        (255, 15),
        (127, 15),
        (0xab, 8),
    ];
    let mut writer = BitWriter::default();
    for (value, width) in fields {
        writer.put(value, width);
    }
    let mut bits = Bits(&writer.0, 0);
    for (value, width) in fields {
        assert_eq!(bits.read(width), Ok(value));
    }
}

#[test]
fn current_byte_index() {
    let mut writer = BitWriter::default();
    assert_eq!(writer.byte_index(), 0);
    writer.put(255, 8);
    assert_eq!(writer.byte_index(), 1);
    writer.put(0, 3);
    assert_eq!(writer.byte_index(), 1);
    writer.align();
    assert_eq!(writer.byte_index(), 2);
}

#[test]
fn write_zero_bits() {
    let mut writer = BitWriter::default();
    writer.put(0, 0);
    assert!(writer.0.is_empty());
    assert_eq!(writer.1, 0);
}

#[test]
fn read_float32() {
    let mut stream = Reader(&[0x40, 0, 0, 0]);
    assert_eq!(f32::from_bits(stream.uint(4).unwrap() as u32), 2.0);
}
