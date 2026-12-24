// SPDX-License-Identifier: LGPL-3.0-or-later
//! Synthetic overlays with RGB codes in distinct D65 colour spaces.
use heif_avif::{Format, PlanarImage};
use heif_core::{Nclx, OverlayInput, OverlayLayer, mux_overlay};
use std::{env, fs};

const W: u32 = 96;
const H: u32 = 64;

fn image(bits: u8, mono: bool, seed: u32, prem: bool) -> PlanarImage {
    use Format::*;
    let format = if mono {
        [I400, I400p10, I400p12]
    } else {
        [I444, I444p10, I444p12]
    }[usize::from((bits - 8) / 2)];
    let max = (1u32 << bits) - 1;
    let bytes = (0..W * H * format.plane_count() as u32)
        .flat_map(|i| {
            let (x, y) = (i % W, (i / W) % H);
            let a = match x % 17 {
                0 => 0,
                1 => max,
                _ => (43 * x + 19 * y) & max,
            };
            let c = ((59 * x + 27 * y + seed) ^ (i * 153)) & max;
            let v = if mono {
                a
            } else if prem {
                (c * a + max / 2) / max
            } else {
                c
            };
            (v as u16)
                .to_le_bytes()
                .into_iter()
                .take(format.bytes_per_sample())
        })
        .collect();
    PlanarImage {
        width: W,
        height: H,
        format,
        bytes,
        source_color: Nclx {
            primaries: 1,
            transfer: 13,
            matrix: 6,
            full_range: true,
        },
    }
}

fn fixtures(
    bits: u8,
    mode: u8,
    signals: &[String],
    encode: impl Fn(PlanarImage) -> Vec<u8>,
) -> Vec<u8> {
    let make = |layer: usize| {
        // The synthetic codes represent G,B,R in the declared transfer.
        // Change only the test container's NCLX override, before muxing.
        let mut data = encode(image(
            bits,
            false,
            if layer == 0 { 123 } else { 311 },
            layer == 1 && mode == 2,
        ));
        let start = data.windows(4).position(|v| v == b"nclx").unwrap() + 4;
        let prim: u8 = signals[2 * layer].parse().unwrap();
        let trc: u8 = signals[2 * layer + 1].parse().unwrap();
        data[start..start + 7].copy_from_slice(&[0, prim, 0, trc, 0, 0, 128]);
        fs::write(format!("source{layer}.heif"), &data).unwrap();
        data
    };
    let (a, b) = (make(0), make(1));
    let mask = encode(image(bits, true, 0, false));
    fs::write("mask.heif", &mask).unwrap();
    mux_overlay(
        (117, 79),
        [5250, 23310, 48533, 32256],
        &[
            OverlayInput {
                color: &a,
                alpha: None,
                premultiplied: false,
            },
            OverlayInput {
                color: &b,
                alpha: (mode != 0).then_some(&mask),
                premultiplied: mode == 2,
            },
        ],
        &[
            OverlayLayer {
                id: 2,
                x: -9,
                y: 12,
            },
            OverlayLayer {
                id: 3,
                x: 35,
                y: -4,
            },
        ],
        &[],
    )
    .unwrap()
}

macro_rules! probe {
    ($codec:ident,$args:ident) => {{
        use c::HdrPrimaries::*;
        use $codec as c;
        let file = fixtures(
            $args[2].parse().unwrap(),
            $args[3].parse().unwrap(),
            &$args[4..],
            |img| c::encode_planar(&img, c::EncodeMode::Lossless).unwrap(),
        );
        fs::write("overlay.heif", &file).unwrap();
        let decoder = c::OverlayDecoder::new(&file, true).unwrap();
        for (target, id) in [(Srgb, 1), (DisplayP3, 12), (Bt2020, 9)] {
            let image = decoder.compose_linear(target, 4., 1).unwrap();
            assert_eq!((image.width, image.height, image.headroom), (117, 79, 4.));
            assert!(image.rgba16_le == decoder.compose_linear(target, 4., 4).unwrap().rgba16_le);
            fs::write(format!("linear-{id}.rust"), image.rgba16_le).unwrap();
        }
    }};
}
fn main() {
    let args: Vec<_> = env::args().collect();
    match args[1].as_str() {
        "heic" => probe!(heif_heic, args),
        "avif" => probe!(heif_avif, args),
        _ => panic!("codec"),
    }
}
