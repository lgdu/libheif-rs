// SPDX-License-Identifier: LGPL-3.0-or-later
use super::*;
use heif_heic::{HdrPrimaries, IsoHdrOptions, decode_iso_hdr_with_options as render};

fn options(stops: f64, target: HdrPrimaries) -> IsoHdrOptions {
    IsoHdrOptions {
        threads: 1,
        display_headroom_stops: Some(stops),
        output_primaries: Some(target),
    }
}

fn linear(code: u8) -> f64 {
    let s = f64::from(code) / 255.;
    if s <= 0.04045 {
        s / 12.92
    } else {
        ((s + 0.055) / 1.055).powf(2.4)
    }
}

fn check_display(file: &[u8], planes: [Vec<u8>; 3], colour: bool, red_max: f64) {
    let image = decode(file).unwrap();
    let (w, h) = (image.width as usize, image.height as usize);
    let original = decode_iso_hdr(file).unwrap();
    for stops in [0., 0.75, 1., 1.5, 8.] {
        let opts = options(stops, HdrPrimaries::Bt2020);
        let display = render(file, opts).unwrap();
        let cap = stops.min(1.5);
        assert_eq!(display.headroom, cap.exp2() as f32);
        assert_eq!(
            display.rgb16_le,
            render(file, IsoHdrOptions { threads: 4, ..opts })
                .unwrap()
                .rgb16_le
        );
        // Direct per-channel calculation before the colour conversion.
        let weight = cap / 1.5;
        for (i, px) in display.rgb16_le.chunks_exact(6).enumerate() {
            let [r, g, b] = std::array::from_fn(|c| {
                let v = linear(image.rgb[i * 3 + c]);
                if stops == 0. {
                    return v;
                }
                let p = interpolate(&planes[c], 112, 80, i % w, i / w, (w, h));
                let (gain, base, alt) = match if colour { c } else { 0 } {
                    0 => (-1. + (red_max + 1.) * p.powf(2. / 3.), 1. / 512., 3. / 128.),
                    1 => (-2. + 3. * p, -1. / 64., 1. / 256.),
                    _ => (0.25 + 2. * p * p, 1. / 32., -1. / 128.),
                };
                (v + base) * (weight * gain).exp2() - alt
            });
            // sRGB -> XYZ D65 -> BT.2020. The unclamped input includes
            // negative values and highlights above the output ceiling.
            let x = 0.4123907993 * r + 0.3575843394 * g + 0.1804807884 * b;
            let y = 0.2126390059 * r + 0.7151686788 * g + 0.0721923154 * b;
            let z = 0.0193308187 * r + 0.1191947798 * g + 0.9505321522 * b;
            let target = [
                1.716651188 * x - 0.355670784 * y - 0.253366281 * z,
                -0.666684352 * x + 1.616481237 * y + 0.015768546 * z,
                0.017639857 * x - 0.042770613 * y + 0.942103121 * z,
            ];
            for (word, value) in px.chunks_exact(2).zip(target) {
                let want = (value * 65535. / cap.exp2()).round() as u16;
                let got = u16::from_le_bytes([word[0], word[1]]);
                assert!(
                    got.abs_diff(want) <= 1,
                    "{stops} stops pixel {i}: {got} vs {want}"
                );
            }
        }
    }
    for stops in [1.5, 128.] {
        let result = render(file, options(stops, HdrPrimaries::Srgb)).unwrap();
        assert_eq!(result.rgb16_le, original.rgb16_le);
        assert_eq!(result.headroom, original.headroom);
    }
    assert_eq!(
        render(file, IsoHdrOptions::default()).unwrap().rgb16_le,
        original.rgb16_le
    );
}

#[test]
fn target_budget_and_d65_conversion_precede_output_clipping() {
    let tiles = base();
    let file = assemble(
        &tiles,
        &[mono(80, 112, 0)],
        true,
        Some((&iso_metadata(), IsoLayout::Half)),
    );
    let y = decode_iso_gain_map(&file).unwrap().samples;
    check_display(&file, std::array::from_fn(|_| y.clone()), false, 4.);
    let file = assemble(
        &tiles,
        &[colour_map(80, 112, Format::I444, 0)],
        true,
        Some((&colour_metadata(), IsoLayout::Half)),
    );
    let rgb = decode_iso_gain_map_rgb(&file).unwrap().rgb;
    let planes = std::array::from_fn(|i| rgb.iter().skip(i).step_by(3).copied().collect());
    check_display(&file, planes, true, 4.);
}

#[test]
fn bad_target_or_ambiguous_primaries_never_imply_srgb() {
    let mut file = assemble(
        &base(),
        &[mono(80, 112, 0)],
        true,
        Some((&iso_metadata(), IsoLayout::Half)),
    );
    for invalid in [-1., f64::INFINITY, f64::NEG_INFINITY, f64::NAN] {
        assert_eq!(
            render(&file, options(invalid, HdrPrimaries::Srgb)).unwrap_err(),
            DecodeError::Invalid("display headroom")
        );
    }
    for threads in [0, 65] {
        assert!(
            render(
                &file,
                IsoHdrOptions {
                    threads,
                    ..Default::default()
                }
            )
            .is_err()
        );
    }
    let at = file.windows(4).position(|b| b == b"nclx").unwrap() + 5;
    for (id, expected) in [
        (1, HdrPrimaries::Srgb),
        (9, HdrPrimaries::Bt2020),
        (12, HdrPrimaries::DisplayP3),
    ] {
        file[at] = id;
        let grid = ImageIndex::parse(&file).unwrap().grid().unwrap();
        assert_eq!(HdrPrimaries::from_grid(&grid).unwrap(), expected);
        for target in [
            HdrPrimaries::Srgb,
            HdrPrimaries::DisplayP3,
            HdrPrimaries::Bt2020,
        ] {
            let result = render(&file, options(1., target)).unwrap();
            assert_eq!(result.headroom, 2.);
        }
    }
    file[at] = 11;
    let cinema = ImageIndex::parse(&file).unwrap().grid().unwrap();
    let p = heif_heic::RgbPrimaries::from_grid(&cinema).unwrap();
    assert_eq!(p, heif_heic::RgbPrimaries::DCI_P3);
    assert!(HdrPrimaries::from_grid(&cinema).is_err());
    let red = p.convert_linear(HdrPrimaries::DisplayP3.into(), [1., 0., 0.]);
    assert!((red[0] - 0.94464538).abs() < 1e-8 && red[1] < 0.);
    assert_eq!(
        render(&file, options(1., HdrPrimaries::DisplayP3))
            .unwrap()
            .headroom,
        2.
    );
    for id in [0, 2, 10, 22] {
        file[at] = id;
        assert!(render(&file, options(1., HdrPrimaries::DisplayP3)).is_err());
    }
}

fn p3_profile() -> Vec<u8> {
    let mut data = vec![0; 328];
    data[0..4].copy_from_slice(&328u32.to_be_bytes());
    data[12..24].copy_from_slice(b"mntrRGB XYZ ");
    data[36..40].copy_from_slice(b"acsp");
    data[131] = 7;
    for (k, tag) in [
        b"rXYZ", b"gXYZ", b"bXYZ", b"wtpt", b"rTRC", b"gTRC", b"bTRC",
    ]
    .into_iter()
    .enumerate()
    {
        let start = 132 + 12 * k;
        let pos = 216 + 20 * k.min(4);
        data[start..start + 4].copy_from_slice(tag);
        data[start + 4..start + 8].copy_from_slice(&(pos as u32).to_be_bytes());
        data[start + 11] = if k < 4 { 20 } else { 32 };
    }
    for (d, xyz) in data[216..296].chunks_exact_mut(20).zip([
        [0.515119_f64, 0.241189, -0.001050],
        [0.291978, 0.692244, 0.041879],
        [0.157103, 0.066567, 0.784071],
        [0.9642, 1., 0.8249],
    ]) {
        d[..4].copy_from_slice(b"XYZ ");
        for (out, v) in d[8..].chunks_exact_mut(4).zip(xyz) {
            out.copy_from_slice(&((v * 65536.).round() as i32).to_be_bytes());
        }
    }
    data[296..300].copy_from_slice(b"para");
    data[305] = 3;
    for (d, c) in data[308..]
        .chunks_exact_mut(4)
        .zip([0x26666u32, 0xf2a7, 0xd59, 0x13d0, 0xa5b])
    {
        d.copy_from_slice(&c.to_be_bytes());
    }
    data
}

#[test]
fn icc_matrix_requires_complete_colourants_and_unambiguous_nclx() {
    let file = assemble(
        &base(),
        &[mono(80, 112, 0)],
        true,
        Some((&iso_metadata(), IsoLayout::Half)),
    );
    let check = |icc: &[u8], id| {
        let mut g = ImageIndex::parse(&file).unwrap().grid().unwrap();
        g.icc_profile = Some(icc);
        g.color.as_mut().unwrap().primaries = id;
        HdrPrimaries::from_grid(&g)
    };
    let icc = p3_profile();
    for id in [2, 12] {
        assert_eq!(check(&icc, id).unwrap(), HdrPrimaries::DisplayP3);
    }
    assert_eq!(
        check(&icc, 1).unwrap_err(),
        DecodeError::Invalid("conflicting ICC and NCLX primaries")
    );
    let mut shifted = icc.clone();
    shifted.insert(296, 0);
    shifted[..4].copy_from_slice(&329u32.to_be_bytes());
    for pos in [184, 196, 208] {
        shifted[pos..pos + 4].copy_from_slice(&297u32.to_be_bytes());
    }
    assert!(check(&shifted, 2).is_err());
    for n in 0..icc.len() {
        assert!(check(&icc[..n], 2).is_err());
    }
    for n in [
        12, 16, 20, 36, 131, 132, 139, 143, 216, 225, 259, 277, 296, 309,
    ] {
        let mut other = icc.clone();
        other[n] ^= 1;
        assert!(check(&other, 2).is_err(), "offset {n}");
    }
}

#[test]
fn cancellation_of_large_equal_offsets_preserves_the_base() {
    let mut fields = iso_metadata();
    for start in [22usize, 30, 46, 54] {
        let n = if start < 46 { 0i32 } else { 1 << 24 };
        fields[start..start + 4].copy_from_slice(&n.to_be_bytes());
        fields[start + 4..start + 8].copy_from_slice(&1u32.to_be_bytes());
    }
    let tiles = base();
    let maps = [mono(80, 112, 0)];
    for colour in [false, true] {
        if colour {
            fields[5] |= 0x80;
            fields.extend_from_within(22..62);
            fields.extend_from_within(22..62);
        }
        let file = assemble(&tiles, &maps, true, Some((&fields, IsoLayout::Half)));
        let base = decode(&file).unwrap();
        for target in [HdrPrimaries::Srgb, HdrPrimaries::DisplayP3] {
            let opts = options(1., target);
            let output = render(&file, opts).unwrap();
            let reference = render(&file, options(0., target)).unwrap();
            assert_eq!(output.rgb16_le.len(), base.rgb.len() * 2);
            for ((word, code), sdr) in output
                .rgb16_le
                .chunks_exact(2)
                .zip(&base.rgb)
                .zip(reference.rgb16_le.chunks_exact(2))
            {
                let actual = u16::from_le_bytes([word[0], word[1]]);
                let expected = if target == HdrPrimaries::Srgb {
                    (linear(*code) * 32767.5).round() as u16
                } else {
                    u16::from_le_bytes([sdr[0], sdr[1]]) / 2
                };
                assert!(actual.abs_diff(expected) <= 1, "{actual} vs {expected}");
            }
        }
    }
}

#[test]
fn steep_curves_preserve_per_channel_gamma_and_interpolation() {
    let tiles = base();
    for colour in [false, true] {
        let mut fields = if colour {
            colour_metadata()
        } else {
            iso_metadata()
        };
        fields[30..34].copy_from_slice(&10i32.to_be_bytes());
        let gain = if colour {
            colour_map(80, 112, Format::I444, 0)
        } else {
            mono(80, 112, 0)
        };
        let file = assemble(&tiles, &[gain], true, Some((&fields, IsoLayout::Half)));
        let planes = if colour {
            let rgb = decode_iso_gain_map_rgb(&file).unwrap().rgb;
            std::array::from_fn(|i| rgb.iter().skip(i).step_by(3).copied().collect())
        } else {
            let y = decode_iso_gain_map(&file).unwrap().samples;
            std::array::from_fn(|_| y.clone())
        };
        check_display(&file, planes, colour, 10.);
    }
}

// Columns are unit RGB colourants in XYZ D65. Solve for target RGB
// directly in XYZ space instead of using the compositor's RGB matrices.
fn xyz(primaries: HdrPrimaries) -> [[f64; 3]; 3] {
    match primaries {
        HdrPrimaries::Srgb => [
            [0.4123907993, 0.2126390059, 0.0193308187],
            [0.3575843394, 0.7151686788, 0.1191947798],
            [0.1804807884, 0.0721923154, 0.9505321522],
        ],
        HdrPrimaries::DisplayP3 => [
            [0.4865709486, 0.2289745641, 0.],
            [0.2656676932, 0.6917385218, 0.0451133819],
            [0.1982172852, 0.0792869141, 1.0439443689],
        ],
        HdrPrimaries::Bt2020 => [
            [0.6369580483, 0.2627002120, 0.],
            [0.1446169036, 0.6779980715, 0.0280726930],
            [0.1688809752, 0.0593017165, 1.0609850577],
        ],
    }
}
fn determinant([a, b, c]: [[f64; 3]; 3]) -> f64 {
    a[0] * (b[1] * c[2] - b[2] * c[1])
        + a[1] * (b[2] * c[0] - b[0] * c[2])
        + a[2] * (b[0] * c[1] - b[1] * c[0])
}
#[test]
fn d65_outputs_match_xyz_for_each_input_and_target() {
    use HdrPrimaries::*;
    let mut file = assemble(
        &base(),
        &[mono(80, 112, 0)],
        true,
        Some((&iso_metadata(), IsoLayout::Half)),
    );
    let at = file.windows(4).position(|s| s == b"nclx").unwrap() + 5;
    for (id, source) in [(1, Srgb), (12, DisplayP3), (9, Bt2020)] {
        file[at] = id;
        let base = decode(&file).unwrap();
        let [red, green, blue] = xyz(source);
        for target in [Srgb, DisplayP3, Bt2020] {
            let result = render(&file, options(0., target)).unwrap();
            let matrix = xyz(target);
            let det = determinant(matrix);
            for (rgb, px) in base
                .rgb
                .chunks_exact(3)
                .zip(result.rgb16_le.chunks_exact(6))
            {
                let xyz = std::array::from_fn(|i| {
                    red[i] * linear(rgb[0]) + green[i] * linear(rgb[1]) + blue[i] * linear(rgb[2])
                });
                for (c, word) in px.chunks_exact(2).enumerate() {
                    let mut replaced = matrix;
                    replaced[c] = xyz;
                    let expected = (determinant(replaced) / det * 65535.).round() as u16;
                    let got = u16::from_le_bytes([word[0], word[1]]);
                    assert!(
                        got.abs_diff(expected) <= 1,
                        "{source:?} to {target:?} channel {c}: {got} vs {expected}"
                    );
                }
            }
        }
    }
}

fn profiled(icc: &[u8]) -> Vec<u8> {
    assemble_profile(
        &base(),
        &[colour_map(80, 112, Format::I444, 0)],
        true,
        Some((&colour_metadata(), IsoLayout::Half)),
        Some(icc),
    )
}

#[test]
fn distinct_matrix_curves_drive_primary_and_iso_gain_in_display_order() {
    let mut p = p3_profile();
    p.truncate(296);
    // R identity, G gamma 2, B three knots with a slope change.
    for (i, knots) in [&[][..], &[512u16], &[0, 16384, 65535]]
        .into_iter()
        .enumerate()
    {
        let tag = 180 + 12 * i;
        let start = p.len() as u32;
        p[tag + 4..tag + 8].copy_from_slice(&start.to_be_bytes());
        p[tag + 11] = (12 + 2 * knots.len()) as u8;
        p.extend(b"curv\0\0\0\0");
        p.extend((knots.len() as u32).to_be_bytes());
        for k in knots {
            p.extend(k.to_be_bytes());
        }
        p.resize(p.len().next_multiple_of(4), 0);
    }
    let len = p.len() as u32;
    p[..4].copy_from_slice(&len.to_be_bytes());
    let mut file = profiled(&p);
    let image = decode(&file).unwrap();
    let raw = heif_heic::decode_icc_bt2020_with_threads(&file, 3).unwrap();
    let src = render(&file, options(0., HdrPrimaries::DisplayP3)).unwrap();
    let to2020 = render(&file, options(0., HdrPrimaries::Bt2020)).unwrap();
    assert_eq!(raw.rgb16_le, to2020.rgb16_le);
    assert_eq!(raw.headroom, 1.);
    for (rgb, words) in image.rgb.chunks_exact(3).zip(src.rgb16_le.chunks_exact(6)) {
        let [r, g, b] = [0, 1, 2].map(|i| f64::from(rgb[i]) / 255.);
        let blue = if b < 0.5 {
            32768. * b
        } else {
            16384. + (b * 2. - 1.) * 49151.
        };
        for (v, d) in [r * 65535., g * g * 65535., blue]
            .into_iter()
            .zip(words.chunks_exact(2))
        {
            assert_eq!(u16::from_le_bytes([d[0], d[1]]), v.round() as u16);
        }
    }
    let o = options(1., HdrPrimaries::Bt2020);
    let hdr = render(&file, o).unwrap();
    assert_ne!(raw.rgb16_le, hdr.rgb16_le);
    assert_eq!(
        hdr.rgb16_le,
        render(&file, IsoHdrOptions { threads: 4, ..o })
            .unwrap()
            .rgb16_le
    );
    let off = file.windows(4).position(|v| v == b"nclx").unwrap();
    for code in [13, 16, 18] {
        file[off + 7] = code;
        assert!(heif_heic::decode_icc_bt2020_with_threads(&file, 1).is_err());
        assert!(render(&file, o).is_err());
    }
    p[316..320].copy_from_slice(&0u32.to_be_bytes());
    assert!(render(&profiled(&p), o).is_err());
}

#[test]
fn grid_lut_is_applied_before_clipping_and_never_used_as_iso_primaries() {
    let mut p = vec![0; 144 + 52];
    p[12..24].copy_from_slice(b"mntrRGB XYZ ");
    p[36..40].copy_from_slice(b"acsp");
    p[131] = 1;
    p[132..136].copy_from_slice(b"A2B0");
    p[139] = 144;
    p[144..148].copy_from_slice(b"mft2");
    p[152..155].copy_from_slice(&[3, 3, 2]);
    for i in [157, 173, 189] {
        p[i] = 1;
    }
    p[193] = 2;
    p[195] = 2;
    for _ in 0..3 {
        p.extend([0, 0, 255, 255]);
    }
    for i in 0..8 {
        // X grows with R, Y with G, Z with B.
        for mask in [4, 2, 1] {
            p.extend(if i & mask != 0 { [128, 0] } else { [0, 0] });
        }
    }
    for _ in 0..3 {
        p.extend([0, 0, 255, 255]);
    }
    let len = p.len() as u32;
    p[..4].copy_from_slice(&len.to_be_bytes());
    p[140..144].copy_from_slice(&(len - 144).to_be_bytes());
    let file = profiled(&p);
    let lut = heif_heic::IccLut::from_profile(&p).unwrap();
    let image = decode(&file).unwrap();
    let out = heif_heic::decode_icc_bt2020_with_threads(&file, 4).unwrap();
    assert_eq!(out.rgb16_le.len(), 2 * image.rgb.len());
    for (rgb, words) in image.rgb.chunks_exact(3).zip(out.rgb16_le.chunks_exact(6)) {
        let expected = lut.linear_bt2020([0, 1, 2].map(|i| u16::from(rgb[i]) * 257));
        for (word, v) in words.chunks_exact(2).zip(expected) {
            assert_eq!(
                u16::from_le_bytes([word[0], word[1]]),
                (v * 65535.).round() as u16
            );
        }
    }
    assert!(decode_iso_hdr(&file).is_err());
}
