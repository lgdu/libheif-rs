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
//! Port of libheif 1.23.7 tests/nal_split.cc.
use super::{Error, scan, split_nal_units};

#[test]
fn two_nals() {
    let packet = [0, 0, 0, 3, 0xaa, 0xbb, 0xcc, 0, 0, 0, 2, 0xdd, 0xee];
    assert_eq!(
        split_nal_units(&packet).unwrap(),
        [&packet[4..7], &packet[11..]]
    );
}

#[test]
fn truncated_tail_keeps_complete_prefix() {
    let packet = [0, 0, 0, 1, 0xaa, 0, 0, 0, 100, 0xbb, 0xcc];
    assert_eq!(split_nal_units(&packet).unwrap(), [&[0xaa]]);
    assert_eq!(scan(&packet, 4, |_| Ok(())), Err(Error::Truncated));
}

#[test]
fn skip_empty_nal() {
    let packet = [0, 0, 0, 0, 0, 0, 0, 1, 0x7e];
    assert_eq!(split_nal_units(&packet).unwrap(), [&[0x7e]]);
}

#[test]
fn partial_prefix() {
    assert!(split_nal_units(&[0, 0, 0]).unwrap().is_empty());
}

#[test]
fn empty_packet() {
    assert!(split_nal_units(&[]).unwrap().is_empty());
}
