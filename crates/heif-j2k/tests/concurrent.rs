// SPDX-License-Identifier: LGPL-3.0-or-later
#![cfg(feature = "openjph")]

use heif_j2k::{Encoder, Format, HtOptions, PlanarImage, decode_planar, encode_planar};
use heif_pixels::ENCODE_COLOR;
use std::sync::Barrier;

// Keep this in its own integration test process. Other tests would warm up
// OpenJPH's global encoder tables before the threads reach the barrier.
#[test]
fn concurrent_first_ht_encodes_match_serial() {
    let src = PlanarImage {
        width: 96,
        height: 64,
        format: Format::I400,
        bytes: (0..64)
            .flat_map(|y| (0..96).map(move |x| (x * 17 + y * 11 + (x * y % 29) * 3) as u8))
            .collect(),
        source_color: ENCODE_COLOR,
    };
    let encoder = Encoder::OpenJph(HtOptions {
        lossless: true,
        ..Default::default()
    });
    const THREADS: usize = 8;
    let start = Barrier::new(THREADS);
    let files = std::thread::scope(|s| {
        let threads: Vec<_> = (0..THREADS)
            .map(|_| {
                s.spawn(|| {
                    start.wait();
                    encode_planar(&src, encoder).unwrap()
                })
            })
            .collect();
        threads
            .into_iter()
            .map(|t| t.join().unwrap())
            .collect::<Vec<_>>()
    });
    let serial = encode_planar(&src, encoder).unwrap();
    assert_eq!(decode_planar(&serial).unwrap().bytes, src.bytes);
    for file in files {
        assert!(
            file == serial,
            "first-use HTJ2K codestream differs from serial encoding"
        );
    }
}
