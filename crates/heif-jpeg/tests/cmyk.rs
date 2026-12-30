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
