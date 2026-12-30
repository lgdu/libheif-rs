// SPDX-License-Identifier: LGPL-3.0-or-later
use heif_core::SingleImage;
use heif_jpeg::*;
use heif_pixels::ENCODE_COLOR;

// One 8x8 constant block per component. Only DC and EOB occur in this frame.
// Use a small fixed Huffman table and unit quantization, so its four ink
// values can be checked independently of any native JPEG encoder.
fn jpeg(ids: [u8; 4], adobe: Option<u8>, values: [u8; 4]) -> Vec<u8> {
    let mut out = vec![255, 216];
    let mut marker = |tag, payload: &[u8]| {
        out.extend([255, tag]);
        out.extend((payload.len() as u16 + 2).to_be_bytes());
        out.extend(payload);
    };
    if let Some(transform) = adobe {
        let mut app = *b"Adobe\0d\0\0\0\0\0";
        app[11] = transform;
        marker(238, &app);
    }
    let mut qt = [1; 65];
    qt[0] = 0;
    marker(219, &qt);
    let mut frame = vec![8, 0, 8, 0, 8, 4];
    let mut scan = vec![4];
    for id in ids {
        frame.extend([id, 17, 0]);
        scan.extend([id, 0]);
    }
    marker(192, &frame);
    let mut ht = vec![0; 17];
    ht[4] = 12;
    ht.extend(0..12);
    ht.extend([16, 1]);
    ht.extend([0; 16]);
    marker(196, &ht);
    scan.extend([0, 63, 0]);
    marker(218, &scan);
    let mut bits = String::new();
    for v in values {
        let dc = (i32::from(v) - 128) * 8;
        let len = (32 - dc.unsigned_abs().leading_zeros()) as usize;
        bits.push_str(&format!("{len:04b}"));
        if len != 0 {
            let v = if dc < 0 { (1 << len) - 1 + dc } else { dc };
            bits.push_str(&format!("{v:0len$b}"));
        }
        bits.push('0');
    }
    while bits.len() % 8 != 0 {
        bits.push('1');
    }
    for at in (0..bits.len()).step_by(8) {
        let b = u8::from_str_radix(&bits[at..at + 8], 2).unwrap();
        out.push(b);
        if b == 255 {
            out.push(0);
        }
    }
    out.extend([255, 217]);
    out
}

#[test]
fn cmyk_with_and_without_adobe_is_opaque_and_never_yuv() {
    for adobe in [true, false] {
        for (inks, expected) in [
            ([255, 127, 255, 220], [220, 110, 220]),
            ([255; 4], [255; 3]),
            ([255, 255, 255, 0], [0; 3]),
            ([0, 255, 255, 255], [0, 255, 255]),
        ] {
            let jpg = jpeg(*b"CMYK", adobe.then_some(0), inks);
            let (header, model) = inspect_color(&jpg).unwrap();
            assert_eq!(model, ColorModel::Cmyk { adobe });
            assert_eq!(header.format, Format::I444);
            let (prefix, packet) = jpg.split_at(header.scan);
            let bytes = SingleImage::Jpeg { prefix, packet }
                .mux_jpeg(8, 8, false, ENCODE_COLOR)
                .unwrap();
            for decoder in available_decoders() {
                let p = decode_planar_with_backend(&bytes, decoder.backend).unwrap();
                assert_eq!(p.format, Format::I444);
                assert_eq!(p.source_color.matrix, 0);
                assert!(p.source_color.full_range);
                let rgb = decode_with_backend(&bytes, decoder.backend).unwrap().rgb;
                assert_eq!(rgb.len(), 8 * 8 * 3);
                let allowed = u8::from(decoder.backend == DecoderBackend::Ffmpeg);
                for (i, v) in rgb.iter().enumerate() {
                    assert!(
                        u8::abs_diff(*v, expected[i % 3]) <= allowed,
                        "{:?} {inks:?} {i} {v}",
                        decoder.backend
                    );
                }
            }
        }
    }
}

#[test]
fn conflicting_or_unknown_four_channel_signals_are_not_accepted() {
    for (ids, tag) in [
        (*b"RGBA", None),
        ([1, 2, 3, 4], None),
        (*b"CMYK", Some(1)),
        (*b"CMYK", Some(2)),
    ] {
        assert!(inspect(&jpeg(ids, tag, [127; 4])).is_err());
    }
    let mut duplicate = jpeg(*b"CMYK", Some(0), [127; 4]);
    duplicate.splice(2..2, duplicate[2..18].to_vec());
    assert!(inspect(&duplicate).is_err());
    let ycck = jpeg([1, 2, 3, 4], Some(2), [0, 128, 128, 255]);
    assert_eq!(inspect_color(&ycck).unwrap().1, ColorModel::Ycck);
    let p = decode_packet(&[], &ycck, (8, 8), None, DecoderBackend::LibjpegTurbo).unwrap();
    assert_eq!(p.bytes, [255; 192]);
    #[cfg(feature = "ffmpeg")]
    {
        let p = decode_packet(&[], &ycck, (8, 8), None, DecoderBackend::Ffmpeg).unwrap();
        assert_eq!(p.source_color.matrix, 6);
        assert!(p.source_color.full_range);
        assert!(p.bytes[..64].iter().all(|&v| v >= 253));
        assert!(p.bytes[64..].iter().all(|&v| v.abs_diff(128) <= 1));
    }
}

fn attach(jpeg: &[u8], parts: &[(u8, u8, &[u8])]) -> Vec<u8> {
    let mut data = jpeg[..2].to_vec();
    for &(index, count, bytes) in parts {
        data.extend([255, 226]);
        data.extend(((bytes.len() + 16) as u16).to_be_bytes());
        data.extend(b"ICC_PROFILE\0");
        data.extend([index, count]);
        data.extend(bytes);
    }
    data.extend(&jpeg[2..]);
    data
}

#[test]
fn device_plates_need_explicit_polarity_without_app14() {
    let samples = [1, 42, 213, 250];
    for adobe in [None, Some(0)] {
        let bytes = jpeg(*b"CMYK", adobe, samples);
        for (polarity, expected) in [
            (CmykPolarity::Coverage, samples),
            (CmykPolarity::Inverted, samples.map(|x| 255 - x)),
        ] {
            let picture = decode_cmyk_packet(&[], &bytes, (8, 8), polarity).unwrap();
            assert_eq!(picture.inks, expected.repeat(64));
            assert!(picture.to_srgb(Default::default()).is_err());
        }
        let marked = decode_cmyk_packet(&[], &bytes, (8, 8), CmykPolarity::RequireAdobe);
        assert_eq!(marked.is_ok(), adobe.is_some());
    }
}

#[test]
fn reorder_app2_across_jpgc_and_reject_incomplete_numbering() {
    let plain = jpeg(*b"CMYK", Some(0), [7, 21, 35, 49]);
    let bytes = attach(&plain, &[(2, 2, b"def"), (1, 2, b"abc")]);
    let (left, right) = bytes.split_at(2 + 18 + 3);
    let (w, h) = (8, 8);
    let picture = decode_cmyk_packet(left, right, (w, h), CmykPolarity::RequireAdobe).unwrap();
    assert_eq!(picture.icc_profile.as_deref().unwrap(), b"abcdef");
    assert!(picture.to_srgb(InkIntent::RelativeColorimetric).is_err());
    let file = SingleImage::Jpeg {
        prefix: left,
        packet: right,
    }
    .mux_jpeg(w, h, false, ENCODE_COLOR)
    .unwrap();
    let second = decode_cmyk(&file, CmykPolarity::RequireAdobe).unwrap();
    assert_eq!(second.inks, picture.inks);
    assert_eq!(second.icc_profile, picture.icc_profile);
    for parts in [
        vec![(1, 2, &b"a"[..])],
        vec![(1, 2, b"a"), (1, 2, b"b")],
        vec![(1, 2, b"a"), (2, 3, b"b")],
        vec![(0, 1, b"a")],
        vec![(2, 1, b"a")],
        vec![(1, 1, b"")],
    ] {
        let bad = attach(&plain, &parts);
        assert!(decode_cmyk_packet(&[], &bad, (w, h), Default::default()).is_err());
        assert!(inspect_color(&bad).is_ok());
    }
}

fn classic_ink() -> Vec<u8> {
    // The two CLUT faces map K from white to black, preserving the L*
    // endpoints. Push C, M and Y through three independent ramps.
    let mut tag = b"mft1\0\0\0\0\x04\x03\x02\0".to_vec();
    for i in 0..9 {
        tag.extend((if i % 4 == 0 { 65536u32 } else { 0 }).to_be_bytes());
    }
    for _ in 0..4 {
        tag.extend(0..=255);
    }
    for i in 0..16 {
        tag.extend([
            255 - ((i & 1) * 128) - ((i >> 3) * 127),
            128 + (i >> 2 & 1) * 50,
            128 - (i >> 1 & 1) * 60,
        ]);
    }
    for _ in 0..3 {
        tag.extend(0..=255);
    }
    let mut bytes = vec![0; 144];
    bytes[8] = 2;
    bytes[12..24].copy_from_slice(b"prtrCMYKLab ");
    bytes[36..40].copy_from_slice(b"acsp");
    bytes[131] = 1;
    bytes[132..136].copy_from_slice(b"A2B0");
    bytes[139] = 144;
    bytes[140..144].copy_from_slice(&(tag.len() as u32).to_be_bytes());
    bytes.extend(tag);
    let n = bytes.len() as u32;
    bytes[..4].copy_from_slice(&n.to_be_bytes());
    bytes
}

#[test]
fn inks_use_four_axes_and_no_implicit_intent_fallback() {
    let profile = classic_ink();
    // Test the table directly. Black adaptation has separate coverage.
    let lut =
        InkProfile::parse_with_black_point(&profile, InkIntent::Perceptual, InkBlackPoint::None)
            .unwrap();
    for i in 0..4 {
        let mut input = [0; 4];
        input[i] = 255;
        let black = lut.xyz_d50([0; 4]);
        let other = lut.xyz_d50(input);
        input[i] = 122;
        let mid = lut.xyz_d50(input);
        assert!(black.iter().zip(other).any(|(a, b)| (a - b).abs() > 0.1));
        for j in 0..3 {
            assert!(
                mid[j] >= black[j].min(other[j]) - 1e-9 && mid[j] <= black[j].max(other[j]) + 1e-9
            );
        }
    }
    assert_eq!(
        lut.to_srgb(&[0, 0, 0, 0, 255, 0, 0, 255]).unwrap(),
        [255, 255, 255, 0, 0, 0]
    );
    assert!(lut.linear_srgb([0, 255, 0, 0])[0] > 1.);
    assert!(InkProfile::parse(&profile, InkIntent::Saturation).is_err());
    assert!(lut.to_srgb(&[1, 2, 3]).is_err());
    for i in [0, 36, 139, 143, 152, 154, 155, 156] {
        let mut bad = profile.clone();
        bad[i] ^= 1;
        assert!(InkProfile::parse(&bad, Default::default()).is_err());
    }
}

#[test]
fn fixed_length_cmyk_record_requires_true_eoi_and_space_padding_only() {
    let bytes = jpeg(*b"CMYK", Some(0), [255, 255, 255, 255]);
    let decode = |v: &[u8]| decode_cmyk_packet(&[], v, (8, 8), Default::default());
    let padded = [&bytes[..], &[32; 10535]].concat();
    assert_eq!(decode(&padded).unwrap().inks, [0; 256]);
    for bad in [
        [&bytes[..], &[32, 255, 216]].concat(),
        [&bytes[..bytes.len() - 2], &[32; 10]].concat(),
        [&bytes[..], &[0, 1, 2]].concat(),
    ] {
        assert!(decode(&bad).is_err());
    }
}

#[test]
fn v2_ink_black_modes_change_rendering_only() {
    let mut profile = classic_ink();
    // Give the four-ink patch a moderate L* with a small blue bias.
    // The v2 table is 48 header bytes and four 256-code input ramps.
    let index = 144 + 48 + 4 * 256 + 15 * 3;
    profile[index..index + 3].copy_from_slice(&[54, 129, 126]);
    let full = [255; 4];
    let intent = InkIntent::Perceptual;
    let device = InkProfile::parse(&profile, intent).unwrap();
    let gray =
        InkProfile::parse_with_black_point(&profile, intent, InkBlackPoint::Neutral).unwrap();
    let raw = InkProfile::parse_with_black_point(&profile, intent, InkBlackPoint::None).unwrap();
    for point in [full, [70, 100, 128, 219], [0; 4]] {
        assert_eq!(device.xyz_d50(point), gray.xyz_d50(point));
        assert_eq!(device.xyz_d50(point), raw.xyz_d50(point));
    }
    assert_eq!(device.to_srgb(&full).unwrap(), [0; 3]);
    let g = gray.to_srgb(&full).unwrap();
    assert!(g[2] > g[1] && g[2] > 0);
    assert!(raw.to_srgb(&full).unwrap().iter().all(|&v| v > 35));
    assert_eq!(device.to_srgb(&[0; 4]).unwrap(), [255; 3]);
    profile[132..136].copy_from_slice(b"A2B1");
    let relative = InkProfile::parse(&profile, InkIntent::RelativeColorimetric).unwrap();
    assert!(relative.to_srgb(&full).unwrap().iter().all(|&v| v > 35));
}
