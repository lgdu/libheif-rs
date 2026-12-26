// SPDX-License-Identifier: LGPL-3.0-or-later
use heif_core::{PrimaryItem, SingleImage};
use heif_jpeg::*;
use heif_pixels::{ENCODE_COLOR, PlanarInfo};

fn picture(format: Format, w: u32, h: u32) -> PlanarImage {
    let n = PlanarInfo::required_bytes(w, h, format).unwrap();
    PlanarImage {
        format,
        width: w,
        height: h,
        source_color: ENCODE_COLOR,
        bytes: (0..n).map(|i| ((i * 17) ^ (i / 13)) as u8).collect(),
    }
}
#[test]
fn odd_color_gray_and_split_header() {
    for format in [Format::I400, Format::I420, Format::I422, Format::I444] {
        let input = picture(format, 65, 47);
        for quality in [0, 50, 100] {
            let file = encode_planar(&input, quality).unwrap();
            let item = PrimaryItem::parse(&file).unwrap();
            assert_eq!(item.kind, *b"jpeg");
            assert!(item.jpeg_config.is_none());
            let packet = item.data.as_ref();
            let h = inspect(packet).unwrap();
            assert_eq!(h.format, format);
            let (prefix, scan) = packet.split_at(h.scan);
            let split = SingleImage::Jpeg {
                prefix,
                packet: scan,
            }
            .mux_planar(65, 47, 8, format.chroma_id())
            .unwrap();
            assert_eq!(
                PrimaryItem::parse(&split).unwrap().jpeg_config,
                Some(prefix)
            );
            for info in available_decoders() {
                let a = decode_planar_with_backend(&file, info.backend).unwrap();
                let b = decode_planar_with_backend(&split, info.backend).unwrap();
                assert_eq!((a.width, a.height), (65, 47));
                assert!(a.bytes == b.bytes);
                assert_eq!(
                    a.format,
                    if info.backend == DecoderBackend::LibjpegTurbo && format != Format::I400 {
                        Format::I420
                    } else {
                        format
                    }
                );
                assert_eq!(
                    decode_with_backend(&file, info.backend).unwrap().rgb.len(),
                    65 * 47 * 3
                );
            }
        }
    }
}
#[test]
fn rgb_and_limits() {
    let image = encode(&vec![90; 65 * 63 * 3], 65, 63, 80).unwrap();
    let rgb = decode(&image).unwrap();
    assert!(rgb.rgb.iter().all(|&n| n.abs_diff(90) <= 1));
    assert!(encode(&[0; 2], 1, 1, 80).is_err());
    let mut p = picture(Format::I420, 15, 9);
    assert!(encode_planar(&p, 101).is_err());
    p.bytes.pop();
    assert!(encode_planar(&p, 80).is_err());
    assert!(encode_planar(&picture(Format::I420p10, 8, 8), 60).is_err());
    assert!(decoder_info(DecoderBackend::Dav1d).is_err());
    #[cfg(not(feature = "ffmpeg"))]
    assert!(matches!(
        decoder_info(DecoderBackend::Ffmpeg),
        Err(Error::BackendUnavailable(_))
    ));
}
#[test]
fn coded_size_each_sample() {
    let sof = |w: u16, h: u16| {
        let mut bytes = vec![255, 216, 255, 192, 0, 17, 8];
        bytes.extend_from_slice(&h.to_be_bytes());
        bytes.extend_from_slice(&w.to_be_bytes());
        bytes.extend_from_slice(&[3, 1, 0x22, 0, 2, 0x11, 1, 3, 0x11, 1, 255, 217]);
        bytes
    };
    assert!(coded_size(&[255, 216, 255, 217]).is_err());
    for (w, h) in [(64, 48), (320, 240)] {
        assert_eq!(coded_size(&sof(w, h)).unwrap(), (w.into(), h.into()));
        assert!(inspect(&sof(w, h)).is_err());
    }
    assert!(matches!(coded_size(&sof(65535, 65535)), Err(Error::Limit)));
}
#[test]
fn malformed_and_mismatched_samples() {
    let mut bytes = encode_packet(&picture(Format::I420, 16, 16), 75).unwrap();
    for i in 0..bytes.len() {
        assert!(inspect(&bytes[..i]).is_err());
    }
    for d in available_decoders() {
        assert!(decode_packet(&[], &bytes, (17, 16), None, d.backend).is_err());
        assert!(decode_packet(&bytes[..10], &bytes[11..], (16, 16), None, d.backend).is_err());
    }
    bytes.extend_from_slice(&[255, 216, 255, 217]);
    assert!(inspect(&bytes).is_err());
}
#[test]
fn timed_samples_are_independent() {
    let mut enc =
        SequenceEncoder::new(65, 47, 1000, SequencePlays::Finite(2), ENCODE_COLOR, 90).unwrap();
    let input = picture(Format::I420, 65, 47);
    assert!(enc.push_frame(&input, 0).is_err());
    for t in [100, 250, 400] {
        enc.push_frame(&input, t).unwrap();
    }
    let file = enc.finish().unwrap();
    let ccst = b"ccst\0\0\0\0\x80\0\0\0";
    assert!(file.windows(ccst.len()).any(|v| v == ccst));
    let track = JpegTrack::parse(&file).unwrap();
    assert_eq!(track.plays, SequencePlays::Finite(2));
    assert!(track.samples().iter().all(|s| s.is_sync));
    assert_eq!(
        track
            .samples()
            .iter()
            .map(|s| s.duration)
            .collect::<Vec<_>>(),
        [100, 250, 400]
    );
    for d in available_decoders() {
        let a = decode_sample(&track, 2, d.backend).unwrap();
        assert!(a.bytes == decode_sample(&track, 0, d.backend).unwrap().bytes);
        assert!(decode_sample(&track, 3, d.backend).is_err());
    }
}

#[test]
fn abbreviated_image_uses_only_its_own_tables() {
    let bytes = encode_packet(&picture(Format::I420, 128, 128), 92).unwrap();
    assert!(bytes.len() > 4096); // also exercise the growing destination
    let mut tables = bytes[..2].to_vec();
    let mut image = tables.clone();
    let mut pos = 2;
    while pos < inspect(&bytes).unwrap().scan {
        let len = 2 + usize::from(u16::from_be_bytes([bytes[pos + 2], bytes[pos + 3]]));
        let dest = if matches!(bytes[pos + 1], 0xdb | 0xc4) {
            &mut tables
        } else {
            &mut image
        };
        dest.extend_from_slice(&bytes[pos..pos + len]);
        pos += len;
    }
    tables.extend_from_slice(&[255, 217]);
    image.extend_from_slice(&bytes[pos..]);
    for d in available_decoders() {
        let read = |p: &[u8], b: &[u8]| decode_packet(p, b, (128, 128), None, d.backend).unwrap();
        assert!(read(&tables, &image).bytes == read(&[], &bytes).bytes);
    }
}

#[test]
fn budget_applies_to_each_sof_before_dispatch() {
    for (width, exceeds) in [(256, false), (257, true)] {
        let data = encode_packet(&picture(Format::I420, width, 256), 75).unwrap();
        let start = inspect(&data).unwrap().scan;
        if exceeds {
            assert!(matches!(
                decode_packet(&[], &data[..start], (64, 64), None, DecoderBackend::Auto),
                Err(Error::Limit)
            ));
        }
        for split in [0, start] {
            let (prefix, sample) = data.split_at(split);
            let result = decode_packet(prefix, sample, (64, 64), None, DecoderBackend::Auto);
            if exceeds {
                assert!(matches!(result, Err(Error::Limit)));
            } else {
                assert!(matches!(
                    result,
                    Err(Error::Invalid("JPEG coded size mismatch"))
                ));
            }
        }
    }
}

// libheif 1.23.7 tests/inband_coded_size_limit.cc, JPEG case.
#[test]
#[ignore = "requires original libheif 1.23.7 inputs"]
fn upstream_p1110_jpeg_coded_size() {
    let root = std::path::PathBuf::from(std::env::var_os("P1110_FIXTURES").unwrap());
    let file = std::fs::read(root.join("inband_coded_size_limit/004.heif")).unwrap();
    let item = PrimaryItem::parse(&file).unwrap();
    assert_eq!(item.kind, *b"jpeg");
    assert_eq!((item.width, item.height), (64, 64));
    assert_eq!(coded_size(&item.data).unwrap(), (8000, 8000));
    for backend in [
        DecoderBackend::Auto,
        DecoderBackend::LibjpegTurbo,
        DecoderBackend::Ffmpeg,
    ] {
        assert!(matches!(
            decode_planar_with_backend(&file, backend),
            Err(Error::Limit)
        ));
    }
}
