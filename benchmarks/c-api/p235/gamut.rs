// SPDX-License-Identifier: LGPL-3.0-or-later
//! Exercise public colour APIs without depending on the implementation's conversion constants.
use heif_core::{ImageIndex, IsoGainMapMetadata, Nclx, mux_iso_gain_map};
use std::{env, fs};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args = env::args().collect::<Vec<_>>();
    let codec = &args[1];
    macro_rules! test {
        ($lib:ident) => {{
            use $lib::{HdrPrimaries as H, RgbPrimaries as P};
            match args[2].as_str() {
                "matrix" => {
                    assert!(P::from_cicp(10).is_none());
                    assert!(P::from_cicp(2).is_none());
                    assert!(P::DISPLAY_P3.linearize(17, [0.; 3]).is_err());
                    for x in [f64::NAN, f64::INFINITY, -0.1, 1.01] {
                        assert!(P::DCI_P3.linearize(17, [x; 3]).is_err());
                    }
                    let mut values = Vec::new();
                    for a in [P::DCI_P3, P::DISPLAY_P3, P::SRGB, P::BT2020] {
                        for b in [P::DCI_P3, P::DISPLAY_P3, P::SRGB, P::BT2020] {
                            for rgb in [
                                [1., 0., 0.],
                                [0., 1., 0.],
                                [0., 0., 1.],
                                [1.; 3],
                                [-0.4, 0.75, 1.6],
                            ] {
                                let converted = a.convert_linear(b, rgb);
                                let back = b.convert_linear(a, converted);
                                assert!(
                                    rgb.into_iter().zip(back).all(|(v, w)| (v - w).abs() < 1e-9)
                                );
                                values.extend(converted);
                            }
                        }
                    }
                    for val in fs::read("codes.rgb")?.chunks_exact(6) {
                        let rgb = [0, 2, 4]
                            .map(|i| u16::from_le_bytes([val[i], val[i + 1]]) as f64 / 65535.);
                        for t in [8, 13, 17] {
                            let l = P::DCI_P3.linearize(t, rgb)?;
                            values.extend(P::DCI_P3.convert_linear(P::BT2020, l));
                        }
                    }
                    fs::write(
                        "gamut.f64",
                        values
                            .into_iter()
                            .flat_map(f64::to_le_bytes)
                            .collect::<Vec<_>>(),
                    )?;
                }
                op => {
                    let data = fs::read(&args[3])?;
                    let index = ImageIndex::parse(&data)?;
                    let grid = index.iso_primary_grid()?;
                    if op == "conflict" {
                        assert!(P::from_grid(&grid).is_err());
                        assert!($lib::decode_icc_bt2020_with_threads(&data, 1).is_err());
                        return Ok(());
                    }
                    let p = P::from_grid(&grid)?;
                    assert_eq!(p.cicp(), args[4].parse::<u16>()?);
                    assert_eq!(H::from_grid(&grid).ok(), p.d65());
                    if op == "icc" {
                        let render = $lib::decode_icc_bt2020_with_threads(&data, 1)?;
                        let parallel = $lib::decode_icc_bt2020_with_threads(&data, 4)?;
                        assert!(render.rgb16_le == parallel.rgb16_le);
                        fs::write("icc.rgb", render.rgb16_le)?;
                    } else if p == P::DCI_P3 {
                        // A unit gain, zero offsets and 1 stop headroom at full weight:
                        // normalizing the output by 2 cancels the gain factor of 2.
                        let meta = IsoGainMapMetadata {
                            base_hdr_headroom: 0.,
                            alternate_hdr_headroom: 1.,
                            use_base_colour_space: false,
                            channels: 1,
                            gain_map_min: [1.; 3],
                            gain_map_max: [1.; 3],
                            gamma: [1.; 3],
                            base_offset: [0.; 3],
                            alternate_offset: [0.; 3],
                        };
                        let gain = fs::read(format!("g8.{codec}"))?;
                        let nclx = Nclx {
                            primaries: 11,
                            transfer: 17,
                            matrix: 6,
                            full_range: true,
                        };
                        let bytes = mux_iso_gain_map(&data, &gain, &meta, nclx)?;
                        let map = ImageIndex::parse(&bytes)?.iso_gain_map()?.unwrap();
                        assert_eq!(P::from_tmap(&map)?, p);
                        assert!(H::from_tmap(&map).is_err());
                        for threads in [1, 4] {
                            for stops in [0, 1] {
                                let hdr = $lib::decode_iso_hdr_with_options(
                                    &bytes,
                                    $lib::IsoHdrOptions {
                                        threads,
                                        display_headroom_stops: Some(stops as f64),
                                        output_primaries: Some(H::Bt2020),
                                    },
                                )?;
                                assert_eq!(hdr.headroom, 1. + stops as f32);
                                fs::write(format!("hdr-{threads}-{stops}.rgb"), hdr.rgb16_le)?;
                            }
                        }
                    }
                }
            }
        }};
    }
    match codec.as_str() {
        "heic" => test!(heif_heic),
        "avif" => test!(heif_avif),
        _ => unreachable!(),
    }
    Ok(())
}
