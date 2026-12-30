// SPDX-License-Identifier: LGPL-3.0-or-later
//! Verify interpolation in the ten-bit domain against independent f64 coordinates.
use super::*;
use crate::{
    GridEncodeOptions, GridEncoder, IsoHdrOptions, decode_iso_gain_map_rgb10_with_threads,
    decode_iso_hdr_rgba_with_options,
};

const W: u32 = 144;
const H: u32 = 132;
fn texture(w: u32, h: u32) -> Vec<u8> {
    (0..w * h * 3)
        .flat_map(|i| {
            let v = match i % 53 {
                0 => 0,
                1 => 1023,
                _ => (i * 197 + i / 91 * 13) % 1024,
            };
            (v as u16).to_le_bytes()
        })
        .collect()
}
fn gain10(bytes: &[u8], w: u32, h: u32) -> IsoRgb10Input<'_> {
    let mut metadata = gain(&[], w, h, false).metadata;
    metadata.channels = 3;
    metadata.gamma = [1., 0.5, 1.25];
    metadata.gain_map_min = [0., -0.125, -1.];
    metadata.gain_map_max = [2., 1.25, 1.5];
    metadata.base_offset = [0.; 3];
    IsoRgb10Input {
        width: w,
        height: h,
        rgb10_le: bytes,
        metadata,
    }
}

fn interpolate(i: u32, c: usize, input: IsoRgb10Input<'_>) -> f64 {
    let project = |x: u32, src: u32, dst: u32| {
        ((x as f64 + 0.5) * src as f64 / dst as f64 - 0.5).clamp(0., (src - 1) as f64)
    };
    let u = project(i % W, input.width, W);
    let v = project(i / W, input.height, H);
    let x = u as u32;
    let y = v as u32;
    let row = |r: u32| {
        let get = |k: u32| {
            let offset = 6 * (r * input.width + k) as usize + c * 2;
            f64::from(le(&input.rgb10_le[offset..]))
        };
        get(x) * (1. - u.fract()) + get((x + 1).min(input.width - 1)) * u.fract()
    };
    (row(y) * (1. - v.fract()) + row((y + 1).min(input.height - 1)) * v.fract()) / 1023.
}

fn check(file: &[u8], rgb: &[u8], alpha: &[u8], map: IsoRgb10Input<'_>) {
    let m = map.metadata;
    for threads in [1, 4] {
        let read = decode_iso_gain_map_rgb10_with_threads(file, threads).unwrap();
        assert_eq!((read.width, read.height), (map.width, map.height));
        assert!(read.rgb10_le == map.rgb10_le, "gain codes lost");
    }
    assert!(crate::decode_iso_gain_map_rgb(file).is_err());
    for stops in [0., 1., 2.] {
        let render = |threads| {
            decode_iso_hdr_rgba_with_options(
                file,
                IsoHdrOptions {
                    threads,
                    display_headroom_stops: Some(stops),
                    ..Default::default()
                },
            )
            .unwrap()
            .rgba16_le
        };
        let pixels = render(1);
        assert!(pixels == render(4));
        assert_eq!(pixels.len(), (W * H * 8) as usize);
        for (i, p) in pixels.chunks_exact(8).enumerate() {
            for c in 0..3 {
                let code = rgb[i * 3 + c] as f64 / 255.;
                let lin = if code <= 0.04045 {
                    code / 12.92
                } else {
                    ((code + 0.055) / 1.055).powf(2.4)
                };
                let weight = interpolate(i as u32, c, map).powf(1. / m.gamma[c]);
                let lg = m.gain_map_min[c] + (m.gain_map_max[c] - m.gain_map_min[c]) * weight;
                let expected =
                    (lin * (lg * stops / 2.).exp2() * 65535. / stops.exp2()).round() as u16;
                assert!(
                    le(&p[c * 2..]).abs_diff(expected) <= 1,
                    "pixel {i} channel {c}, {stops} stops"
                );
            }
            let code = le(&alpha[i * 2..]) as u32;
            assert_eq!(le(&p[6..]), ((code * 65535 + 511) / 1023) as u16);
        }
    }
}

fn save(label: &str, file: &[u8]) {
    if let Some(dir) = std::env::var_os("HEIF_P20_RGB10_OUTPUT") {
        let ext = if cfg!(heif_av1) { "avif" } else { "heic" };
        std::fs::write(
            std::path::Path::new(&dir).join(format!("{label}.{ext}")),
            file,
        )
        .unwrap();
    }
}

#[test]
fn ten_bit_gain_rgb_is_lossless_and_independent_of_tiling() {
    let rgb = (0..W * H * 3)
        .map(|i| (i * 73 + i / 71) as u8)
        .collect::<Vec<_>>();
    let alpha = texture(W, H / 3);
    let mask = IsoAlphaInput {
        samples: &alpha,
        bit_depth: 10,
        mode: AlphaMode::Straight,
    };
    let base = IsoBase::Sdr {
        width: W,
        height: H,
        rgb: &rgb,
    };
    for (name, w, h) in [
        ("equal", 144, 132),
        ("half", 72, 66),
        ("quarter", 36, 33),
        ("three-halves", 96, 88),
        ("fraction", 60, 55),
        ("larger", 192, 176),
        ("two-axes", 18, 264),
        ("edge-ratios", 288, 17),
    ] {
        if !cfg!(heif_av1) && (w > W || h > H) {
            continue;
        }
        let samples = texture(w, h);
        let input = gain10(&samples, w, h);
        let mut previous = None;
        for tiled in [false, true] {
            let layout = tiled.then_some(IsoGridOptions {
                gain_tile_size: (64, 64),
                alpha_tile_size: Some((64, 128)),
                base_transforms: &[],
                gain_transforms: &[],
            });
            let opts = IsoEncodeOptions {
                threads: 2,
                tile_size: tiled.then_some((128, 64)),
                ..lossless()
            };
            let data = encode_iso_gain_map_rgb10(
                base,
                input,
                Some(mask),
                opts,
                layout,
                if tiled { 2 } else { 1 },
                Default::default(),
            )
            .unwrap_or_else(|e| panic!("{name} tiled {tiled}: {e:?}"));
            save(
                &format!("{name}-{}", if tiled { "grid" } else { "flat" }),
                &data,
            );
            check(&data, &rgb, &alpha, input);
            #[cfg(heif_av1)]
            if std::env::var_os("HEIF_P20_RGB10_OUTPUT").is_some() {
                // libavif requires the same colour and alpha depth.
                // Supply a distinct eight-bit mask in the strict fixtures.
                let mask8 = (0..W * H).map(|i| (i * 17) as u8).collect::<Vec<_>>();
                let file = encode_iso_gain_map_rgb10(
                    base,
                    input,
                    Some(IsoAlphaInput {
                        samples: &mask8,
                        bit_depth: 8,
                        ..mask
                    }),
                    opts,
                    layout,
                    1,
                    Default::default(),
                )
                .unwrap();
                assert!(
                    decode_iso_gain_map_rgb10_with_threads(&file, 1)
                        .unwrap()
                        .rgb10_le
                        == samples
                );
                save(
                    &format!("strict-{name}-{}", if tiled { "grid" } else { "flat" }),
                    &file,
                );
            }
            let shown = decode_iso_hdr_rgba(&data).unwrap().rgba16_le;
            if let Some(expected) = previous.replace(shown.clone()) {
                assert!(expected == shown, "{name}");
            }
        }
    }
}

#[test]
fn ten_bit_layers_check_words_and_keep_rotated_low_bits() {
    let opts = GridEncodeOptions {
        tile_size: (64, 64),
        color: EncodeMode::Lossless,
        ..Default::default()
    };
    let mut b = GridEncoder::new(128, 128, opts).unwrap();
    let mut g = GridEncoder::new_rgb10(80, 80, opts).unwrap();
    assert!(GridEncoder::new_rgb10(80, 80, Default::default()).is_err());
    assert!(g.add_tile(1, 1, &[0; 16 * 16 * 6 - 1]).is_err());
    assert!(g.add_tile(1, 1, &[0, 4].repeat(16 * 16 * 3)).is_err());
    let data = texture(80, 80);
    for y in 0..2 {
        for x in 0..2 {
            b.add_tile(x, y, &[107, 83, 56].repeat(4096)).unwrap();
            let (w, h) = g.tile_dimensions(x, y).unwrap();
            let mut tile = Vec::new();
            for j in 0..h {
                let p = ((64 * y + j) * 80 + 64 * x) as usize * 6;
                tile.extend_from_slice(&data[p..p + 6 * w as usize]);
            }
            g.add_tile(x, y, &tile).unwrap();
        }
    }
    let m = gain10(&data, 80, 80).metadata;
    let encoded = b
        .layer(&[])
        .finish_iso(
            g.layer(&[GridTransform::Rotate(1)]),
            None,
            &m,
            lossless().alternate,
            Default::default(),
        )
        .unwrap();
    save("rotated", &encoded);
    #[cfg(heif_av1)]
    {
        let ops = [GridTransform::Rotate(1)];
        let paired = b
            .layer(&ops)
            .finish_iso(
                g.layer(&ops),
                None,
                &m,
                lossless().alternate,
                Default::default(),
            )
            .unwrap();
        save("strict-rotated", &paired);
        assert!(
            decode_iso_hdr(&paired).unwrap().rgb16_le == decode_iso_hdr(&encoded).unwrap().rgb16_le
        );
    }
    let map = decode_iso_gain_map_rgb10_with_threads(&encoded, 4).unwrap();
    for (i, triplet) in map.rgb10_le.chunks_exact(6).enumerate() {
        let source = 6 * ((i % 80) * 80 + 79 - i / 80);
        assert_eq!(triplet, &data[source..source + 6]);
    }
    assert!(
        decode_iso_hdr(&encoded).unwrap().rgb16_le
            == crate::decode_iso_hdr_with_threads(&encoded, 4)
                .unwrap()
                .rgb16_le
    );
}

#[test]
fn identity_over_rgb10_grid_decodes_in_the_gain_coordinate_space() {
    use heif_core::DerivedItem::{Coded, Grid, Identity};
    let base = crate::encode_lossless(&[53, 79, 101].repeat(128 * 128), 128, 128).unwrap();
    let samples = texture(64, 64);
    let gain = encode_input(
        Input::Rgb10(&samples),
        64,
        64,
        EncodeMode::Lossless,
        1,
        None,
    )
    .unwrap();
    let graph = [
        Identity {
            input: 2,
            transforms: &[GridTransform::Rotate(2)],
        },
        Grid {
            size: (96, 96),
            inputs: &[3, 3, 3, 3],
            transforms: &[],
        },
        Coded(&gain),
    ];
    let file = heif_core::mux_derived_with_graphs(
        &[Coded(&base)],
        None,
        Some((
            &graph,
            &gain10(&samples, 64, 64).metadata,
            lossless().alternate,
        )),
    )
    .unwrap();
    let map = decode_iso_gain_map_rgb10_with_threads(&file, 4).unwrap();
    assert_eq!((map.width, map.height), (96, 96));
    for (i, pixel) in map.rgb10_le.chunks_exact(6).enumerate() {
        let x = (95 - i % 96) % 64;
        let y = (95 - i / 96) % 64;
        let pos = (y * 64 + x) * 6;
        assert_eq!(pixel, &samples[pos..pos + 6]);
    }
    assert!(
        decode_iso_hdr(&file).unwrap().rgb16_le
            == crate::decode_iso_hdr_with_threads(&file, 4)
                .unwrap()
                .rgb16_le
    );
}

#[test]
fn pq_and_hlg_reverse_use_the_actual_gain_depth() {
    let image = HdrImage {
        width: 128,
        height: 128,
        headroom: 4.,
        rgb16_le: 12000u16.to_le_bytes().repeat(128 * 128 * 3),
    };
    let samples = texture(64, 64);
    let mut map = gain10(&samples, 64, 64);
    map.metadata.base_hdr_headroom = 2.;
    map.metadata.alternate_hdr_headroom = 0.;
    map.metadata.use_base_colour_space = false;
    let opts = IsoEncodeOptions {
        alternate: Nclx {
            transfer: 13,
            ..lossless().alternate
        },
        ..lossless()
    };
    for transfer in [HdrTransfer::Pq, HdrTransfer::Hlg] {
        let base = IsoBase::Hdr {
            image: &image,
            source: HdrPrimaries::Bt2020,
            transfer,
        };
        let file =
            encode_iso_gain_map_rgb10(base, map, None, opts, None, 1, Default::default()).unwrap();
        assert_eq!(
            decode_iso_gain_map_rgb10_with_threads(&file, 1)
                .unwrap()
                .rgb10_le,
            samples
        );
        let a = decode_iso_hdr(&file).unwrap();
        assert_eq!(a.headroom, 1.);
        assert!(
            a.rgb16_le
                == crate::decode_iso_hdr_with_threads(&file, 4)
                    .unwrap()
                    .rgb16_le
        );
        assert!(a.rgb16_le.chunks_exact(6).any(|p| p != &a.rgb16_le[..6]));
    }
}

#[test]
fn no_implicit_downconversion_or_invalid_words() {
    let base = IsoBase::Sdr {
        width: 4,
        height: 2,
        rgb: &[99; 24],
    };
    let samples = texture(4, 2);
    let mut input = gain10(&samples, 4, 2);
    let run = |input, opts| {
        encode_iso_gain_map_rgb10(base, input, None, opts, None, 1, Default::default())
    };
    assert!(
        run(
            input,
            IsoEncodeOptions {
                gain: EncodeMode::Lossy(90),
                ..lossless()
            }
        )
        .is_err()
    );
    input.metadata.channels = 1;
    assert!(run(input, lossless()).is_err());
    input.metadata.channels = 3;
    input.rgb10_le = &samples[..47];
    assert!(run(input, lossless()).is_err());
    input.rgb10_le = &[255; 48];
    assert!(run(input, lossless()).is_err());
}

#[path = "p223.rs"]
mod p223;
