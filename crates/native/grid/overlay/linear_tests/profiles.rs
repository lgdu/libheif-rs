// SPDX-License-Identifier: LGPL-3.0-or-later
//! Round-trip the actual profiled items, then use an independent linear
//! source-over formula for every pixel, including clipped placements.
use super::*;
use heif_core::{DerivedItem, RgbIccProfile, mux_overlay_graph_with_icc};

fn profile(reverse: bool) -> Vec<u8> {
    let mut raw = linear_profile()[..296].to_vec();
    raw[8..12].copy_from_slice(&[4, 0x30, 0, 0]);
    raw.copy_within(284..296, 68);
    let mut samples = b"curv\0\0\0\0\0\0\0\x05".to_vec();
    for value in [0u16, 64, 513, 65500, 65535] {
        samples.extend(value.to_be_bytes());
    }
    let mut piecewise = b"para\0\0\0\0\0\x03\0\0".to_vec();
    for value in [2i32, 1, 0] {
        piecewise.extend((value * 65536).to_be_bytes());
    }
    for _ in 0..2 {
        piecewise.extend(16384u32.to_be_bytes());
    }
    let gamma = b"curv\0\0\0\0\0\0\0\x01\x01\x80".to_vec();
    let mut tags = [samples, piecewise, gamma];
    if reverse {
        tags.reverse();
    }
    for (i, tag) in tags.into_iter().enumerate() {
        let p = 132 + (i + 4) * 12;
        let address = raw.len() as u32;
        raw[p + 4..p + 8].copy_from_slice(&address.to_be_bytes());
        raw[p + 8..p + 12].copy_from_slice(&(tag.len() as u32).to_be_bytes());
        raw.extend(tag);
        raw.resize(raw.len().next_multiple_of(4), 0);
    }
    let size = raw.len() as u32;
    raw[..4].copy_from_slice(&size.to_be_bytes());
    raw
}

fn straight([r, g, b, a]: [f64; 4], reverse: bool) -> [f64; 4] {
    let sample = |x: f64| {
        let knots = [0., 64., 513., 65500., 65535.];
        let at = 4. * x;
        let i = (at.floor() as usize).min(3);
        let t = at - i as f64;
        (knots[i] * (1. - t) + knots[i + 1] * t) / 65535.
    };
    let green = g * g.max(0.25);
    if reverse {
        [r * r.sqrt(), green, sample(b), a]
    } else {
        [sample(r), green, b * b.sqrt(), a]
    }
}

fn over(dst: [f64; 4], src: [f64; 4]) -> [f64; 4] {
    let weight = dst[3] * (1. - src[3]);
    let a = src[3] + weight;
    assert!(a > 0.);
    std::array::from_fn(|i| {
        if i == 3 {
            a
        } else {
            (src[i] * src[3] + dst[i] * weight) / a
        }
    })
}

fn source(i: usize, prem: bool) -> [u8; 4] {
    let a = ((i * 199 + 37) & 255) as u8;
    let mut rgb = [i * 217, i * 101 + 63, i * 57 + 117].map(|n| n as u8);
    if prem {
        rgb = rgb.map(|v| ((u16::from(v) * u16::from(a) + 127) / 255) as u8);
    }
    [rgb[0], rgb[1], rgb[2], a]
}

fn layer_files(prem: bool) -> (Vec<u8>, Vec<u8>) {
    let plane = |c: usize| (0..4096).map(|i| source(i, prem)[c]).collect::<Vec<u8>>();
    let mut rgb = encode(Format::I444, 64, [plane(1), plane(2), plane(0)].concat());
    tag(&mut rgb, 1, 2, 0, true);
    (rgb, encode(Format::I400, 64, plane(3)))
}

fn pixel(x: u32, y: u32, prem: bool) -> [f64; 4] {
    let [r, g, b, a] = source((64 * y + x) as usize, prem).map(f64::from);
    let scale = if prem { a.max(1.) } else { 255. };
    straight([r / scale, g / scale, b / scale, a / 255.], prem)
}

#[test]
fn p202_nested_icc_masks_round_trip_and_compose() {
    let (base, base_alpha) = layer_files(true);
    let (child, child_alpha) = layer_files(false);
    let identity = DerivedItem::Identity {
        input: 2,
        transforms: &[],
    };
    let graphs = [identity, DerivedItem::Coded(&child)];
    let masks = [identity, DerivedItem::Coded(&child_alpha)];
    let (outer, inner) = (profile(false), profile(true));
    let bg = [32768, 16384, 34567, 32768];
    let nested_bg = [49151, 16400, 32768, 8192];
    let root_layers = [layer(3, 2, -3), layer(2, 1, 2)];
    let nested_layers = [layer(4, -1, 3)];
    let items = [
        Canvas {
            size: (67, 66),
            background: bg,
            layers: &root_layers,
            transforms: &[],
        },
        Canvas {
            size: (64, 64),
            background: nested_bg,
            layers: &nested_layers,
            transforms: &[],
        },
        Coded(OverlayInput {
            color: &base,
            alpha: Some(&base_alpha),
            premultiplied: true,
        }),
        Derived(&graphs),
    ];
    let profiles = [(4, outer.as_slice()), (3, &inner), (1, &outer), (2, &inner)];
    let file = mux_overlay_graph_with_icc(&items, &[(4, &masks, false)], &profiles).unwrap();
    assert_eq!(file.windows(8).filter(|s| *s == b"colrprof").count(), 2);
    let decoder = OverlayDecoder::new(&file, true).unwrap();
    let rendered = decoder.compose_linear(HdrPrimaries::Srgb, 1., 1).unwrap();
    assert_eq!((rendered.width, rendered.height), (67, 66));
    let parallel = decoder.compose_linear(HdrPrimaries::Srgb, 1., 4).unwrap();
    assert!(rendered.rgba16_le == parallel.rgba16_le);
    let background = straight(bg.map(|v| f64::from(v) / 65535.), false);
    let upper = straight(nested_bg.map(|v| f64::from(v) / 65535.), true);
    for y in 0..66 {
        for x in 0..67 {
            let mut out = background;
            if (2..66).contains(&x) && y < 61 {
                out = over(out, pixel(x - 2, y + 3, true));
            }
            if (1..65).contains(&x) && y >= 2 {
                let mut src = upper;
                if x < 64 && y >= 5 {
                    src = over(src, pixel(x, y - 5, false));
                }
                out = over(out, src);
            }
            check(&rendered, x, y, out);
        }
    }
    if let Some(dir) = std::env::var_os("HEIF_P20_ICC_OUTPUT") {
        let dir = std::path::Path::new(&dir);
        let ext = if cfg!(heif_av1) { "avif" } else { "heic" };
        std::fs::write(dir.join(format!("nested.{ext}")), file).unwrap();
        for (id, profile) in profiles {
            std::fs::write(dir.join(format!("{ext}-{id}.icc")), profile).unwrap();
        }
    }
}

#[test]
fn p202_nested_icc_lut_and_unassociated_codes() {
    use crate::hdr::IccLut;
    // G, B and R represent the three ICC input coordinates. Vary L* along
    // the neutral axis for Lab8, then exercise the 16-bit XYZ transform.
    let plane = |c: usize| {
        (0..4096)
            .map(|i| [128, 128, i as u8, (11 * i) as u8][c])
            .collect::<Vec<u8>>()
    };
    let mut rgb = encode(Format::I444, 64, [plane(0), plane(1), plane(2)].concat());
    let alpha = encode(Format::I400, 64, plane(3));
    tag(&mut rgb, 2, 2, 0, true);
    let layers = [layer(2, 0, 0)];
    let items = [
        Canvas {
            size: (64, 64),
            background: [0; 4],
            layers: &layers,
            transforms: &[],
        },
        Coded(OverlayInput {
            color: &rgb,
            alpha: Some(&alpha),
            premultiplied: false,
        }),
    ];
    for wide in [false, true] {
        let mut icc = IccLut::identity_profile(wide);
        if !wide {
            icc[20..24].copy_from_slice(b"Lab ");
        }
        let lut = IccLut::from_profile(&icc).unwrap();
        let file = mux_overlay_graph_with_icc(&items, &[], &[(2, &icc)]).unwrap();
        let decoder = OverlayDecoder::new(&file, true).unwrap();
        let one = decoder.compose_linear(HdrPrimaries::Bt2020, 1., 1).unwrap();
        let four = decoder.compose_linear(HdrPrimaries::Bt2020, 1., 4).unwrap();
        assert!(one.rgba16_le == four.rgba16_le);
        for i in 0..4096 {
            let a = f64::from((11 * i) as u8) / 255.;
            let l = i as u8;
            let [r, g, b] = if a == 0. {
                [0.; 3]
            } else if wide {
                lut.linear_bt2020([u16::from(l) * 257, 128 * 257, 128 * 257])
            } else {
                let lightness = f64::from(l) * 100. / 255.;
                let y = if lightness > 8. {
                    ((lightness + 16.) / 116.).powi(3)
                } else {
                    lightness * 27. / 24389.
                };
                [y; 3]
            };
            check(&one, i % 64, i / 64, [r, g, b, a]);
        }
        let mut conflict = file;
        tag(&mut conflict, 1, 2, 0, true);
        let decoder = OverlayDecoder::new(&conflict, true).unwrap();
        assert!(matches!(
            decoder.compose_linear(HdrPrimaries::Srgb, 1., 1),
            Err(Unsupported("explicit NCLX with ICC LUT"))
        ));
    }
}

#[test]
fn p202_icc_target_and_directory_validation() {
    let file = encode(Format::I444, 8, vec![0; 192]);
    let layers = [layer(2, 0, 0)];
    let graph = [
        Canvas {
            size: (8, 8),
            background: [0; 4],
            layers: &layers,
            transforms: &[],
        },
        single(&file),
    ];
    let write = |profiles: &[(u32, &[u8])]| mux_overlay_graph_with_icc(&graph, &[], profiles);
    let valid = profile(false);
    let mut invalid = valid.clone();
    invalid[136..140].copy_from_slice(&220u32.to_be_bytes()); // partial tag overlap
    assert!(RgbIccProfile::parse(&invalid).is_none());
    for (id, bytes) in [(0, &valid), (3, &valid), (1, &invalid)] {
        assert!(write(&[(id, bytes)]).is_err());
    }
    assert!(write(&[(1, &valid), (1, &valid)]).is_err());
    // A custom input transfer cannot silently override explicit NCLX sRGB.
    let conflicting = write(&[(2, &valid)]).unwrap();
    let decoder = OverlayDecoder::new(&conflicting, true).unwrap();
    assert!(matches!(
        decoder.compose_linear(HdrPrimaries::Srgb, 1., 1),
        Err(Invalid(_))
    ));
    assert!(write(&[]).unwrap() == mux_overlay_graph(&graph).unwrap());
}
