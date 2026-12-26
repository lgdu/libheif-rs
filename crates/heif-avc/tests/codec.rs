// SPDX-License-Identifier: LGPL-3.0-or-later
use heif_avc::{DecoderBackend::*, *};
#[cfg(feature = "x264")]
use heif_pixels::{ENCODE_COLOR, PlanarInfo};

#[test]
fn decoder_selection_is_explicit() {
    assert!(matches!(
        decoder_info(Dav1d),
        Err(Error::BackendUnavailable(Dav1d))
    ));
    assert_eq!(decoder_info(OpenH264).is_ok(), cfg!(feature = "openh264"));
    #[cfg(not(feature = "ffmpeg"))]
    assert!(matches!(
        decoder_info(Ffmpeg),
        Err(Error::BackendUnavailable(Ffmpeg))
    ));
    assert_eq!(decoder_info(Auto).ok(), available_decoders().next());
}

#[cfg(feature = "x264")]
fn image(format: Format, width: u32, height: u32, n: u32) -> PlanarImage {
    let len = PlanarInfo::required_bytes(width, height, format).unwrap();
    let mut bytes = Vec::with_capacity(len);
    for i in 0..len / format.bytes_per_sample() {
        let x = i as u32 % width;
        let y = i as u32 / width;
        let v = (3 * x + y * 6 + 11 * n + ((x + n) % 19) * y) % (1 << format.bit_depth());
        bytes.extend_from_slice(&v.to_le_bytes()[..format.bytes_per_sample()]);
    }
    PlanarImage {
        width,
        height,
        format,
        source_color: ENCODE_COLOR,
        bytes,
    }
}

#[cfg(all(feature = "x264", feature = "ffmpeg"))]
#[test]
fn ffmpeg_reconstructs_all_x264_lossless_layouts() {
    use Format::*;
    for format in [I400, I400p10, I420, I420p10, I422, I422p10, I444, I444p10] {
        let src = image(format, 82, 66, 0);
        let data = encode_planar(
            &src,
            EncoderOptions {
                lossless: true,
                ..Default::default()
            },
        )
        .unwrap_or_else(|e| panic!("{format:?}: {e}"));
        let out =
            decode_planar_with_backend(&data, Ffmpeg).unwrap_or_else(|e| panic!("{format:?}: {e}"));
        assert_eq!(out.format, format);
        assert_eq!(out.source_color, src.source_color);
        assert!(out.bytes == src.bytes, "{format:?}");
    }
}

#[cfg(feature = "x264")]
#[test]
fn validate_input_before_submission() {
    use Format::*;
    let src = image(I420, 80, 64, 0);
    for options in [
        EncoderOptions {
            keyint: 0,
            ..Default::default()
        },
        EncoderOptions {
            bframes: 17,
            ..Default::default()
        },
        EncoderOptions {
            quality: 101,
            ..Default::default()
        },
        EncoderOptions {
            preset: "bad",
            ..Default::default()
        },
        EncoderOptions {
            fps_den: 0,
            ..Default::default()
        },
    ] {
        assert!(encode_planar(&src, options).is_err());
    }
    assert!(encode_planar(&image(I420p12, 80, 64, 0), Default::default()).is_err());
    let mut enc = SequenceEncoder::new(
        80,
        64,
        1000,
        SequencePlays::Finite(1),
        ENCODE_COLOR,
        Default::default(),
    )
    .unwrap();
    assert!(enc.push_frame(&src, 0).is_err());
    enc.push_frame(&src, 7).unwrap();
    assert!(enc.push_frame(&image(I444, 80, 64, 1), 8).is_err());
    let mut bad = image(I420, 80, 64, 1);
    bad.bytes.pop();
    assert!(enc.push_frame(&bad, 10).is_err());
    let result = enc.finish().unwrap();
    assert_eq!(AvcTrack::parse(&result).unwrap().samples().len(), 1);
}

#[cfg(all(feature = "x264", any(feature = "openh264", feature = "ffmpeg")))]
#[test]
fn still_and_length_sizes() {
    let src = image(Format::I420, 82, 66, 0);
    let data = encode_planar(&src, Default::default()).unwrap();
    let item = heif_core::PrimaryItem::parse(&data).unwrap();
    let entry = AvcEntry::parse(item.avc_config.unwrap()).unwrap();
    assert!(entry.is_idr(&item.data).unwrap());
    assert_eq!(entry.dimensions(), (82, 66));
    let mut nals = Vec::new();
    let mut d = item.data.as_ref();
    while !d.is_empty() {
        let len = u32::from_be_bytes(d[..4].try_into().unwrap()) as usize;
        nals.push(&d[4..4 + len]);
        d = &d[4 + len..];
    }
    let params = entry.config_nals();
    let short = heif_core::avc::configuration(params[0], params[1], 2).unwrap();
    let mut media = heif_core::avc::pack(&nals, 2).unwrap();
    let reference = decode_planar(&data).unwrap();
    for info in available_decoders() {
        let out = decode_packet(&short, &media, (82, 66), None, info.backend).unwrap();
        assert!(reference.bytes == out.bytes);
        assert!(decode_packet(&short, &media, (82, 80), None, info.backend).is_err());
    }
    media.pop();
    assert!(decode_packet(&short, &media, (82, 66), None, Auto).is_err());
}

#[cfg(all(feature = "x264", any(feature = "openh264", feature = "ffmpeg")))]
#[test]
fn vfr_reordering_drain_loops_and_seeks() {
    let durations = [7, 19, 12, 14, 9, 23, 40, 1, 17, 5, 8, 15];
    let opts = EncoderOptions {
        keyint: 6,
        bframes: 2,
        ..Default::default()
    };
    let mut enc =
        SequenceEncoder::new(96, 64, 1000, SequencePlays::Finite(2), ENCODE_COLOR, opts).unwrap();
    for (i, &duration) in durations.iter().enumerate() {
        enc.push_frame(&image(Format::I420, 96, 64, i as u32), duration)
            .unwrap();
    }
    let bytes = enc.finish().unwrap();
    let track = AvcTrack::parse(&bytes).unwrap();
    assert!(track.has_composition_offsets());
    assert_eq!(track.idr_restart(10).unwrap(), 6);
    let mut reference = vec![];
    for info in available_decoders() {
        let mut seq = SequenceDecoder::with_backend(&bytes, 2, 2, info.backend).unwrap();
        if info.backend == OpenH264 && !cfg!(feature = "ffmpeg") {
            assert!(matches!(
                seq.next(),
                Some(Err(Error::UnverifiedReconstruction))
            ));
            continue;
        }
        let out = seq
            .by_ref()
            .collect::<Result<Vec<_>, _>>()
            .unwrap_or_else(|e| panic!("{info:?}: {e}"));
        assert_eq!(out.len(), 24);
        assert!(seq.next().is_none());
        let mut pts = 0;
        for (i, f) in out.iter().enumerate() {
            assert_eq!(f.play_index, i as u32 / 12);
            assert_eq!(f.index, i % 12);
            assert_eq!(f.pts, pts);
            assert_eq!(f.duration, durations[f.index]);
            assert_eq!(track.output_index(f.sample_index), Some(f.index));
            pts += u64::from(f.duration);
            if reference.len() == f.index {
                reference.push(f.image.bytes.clone());
            }
            assert!(reference[f.index] == f.image.bytes, "{info:?} frame {i}");
        }
        for (i, frame) in out.iter().enumerate().rev() {
            let a = seq.seek_frame(i as u64).unwrap();
            assert_eq!((a.sample_index, a.pts), (frame.sample_index, frame.pts));
            assert!(frame.image.bytes == a.image.bytes);
            let b = seq
                .seek_timestamp(frame.pts + u64::from(frame.duration) - 1)
                .unwrap();
            assert!(frame.image.bytes == b.image.bytes);
            assert_eq!(
                seq.next().transpose().unwrap().map(|x| x.pts),
                out.get(i + 1).map(|x| x.pts)
            );
        }
        assert!(seq.seek_timestamp(pts).is_err());
        assert!(seq.seek_frame(24).is_err());
    }
}

#[cfg(all(feature = "x264", feature = "ffmpeg"))]
#[test]
fn clap_preserves_odd_and_small_lossless_stills() {
    for format in [
        Format::I400,
        Format::I420,
        Format::I420p10,
        Format::I422,
        Format::I444p10,
    ] {
        for (w, h) in [(65, 47), (1, 3), (99, 74)] {
            let src = image(format, w, h, 0);
            let data = encode_planar(
                &src,
                EncoderOptions {
                    lossless: true,
                    ..Default::default()
                },
            )
            .unwrap();
            let item = heif_core::PrimaryItem::parse(&data).unwrap();
            let clap = item.clean_aperture.unwrap();
            assert_eq!(
                heif_core::grid_crop(item.width, item.height, clap).unwrap(),
                (0, 0, w, h)
            );
            let out = decode_planar_with_backend(&data, Ffmpeg).unwrap();
            assert_eq!((out.width, out.height, out.format), (w, h, format));
            assert!(out.bytes == src.bytes);
        }
    }
}

#[cfg(all(feature = "x264", feature = "ffmpeg", feature = "openh264"))]
#[test]
fn never_deliver_divergent_openh264_b_subpartitions() {
    let opts = EncoderOptions {
        keyint: 6,
        bframes: 2,
        b_subpartitions: true,
        ..Default::default()
    };
    let mut enc =
        SequenceEncoder::new(96, 64, 1000, SequencePlays::Finite(1), ENCODE_COLOR, opts).unwrap();
    for n in 0..12 {
        enc.push_frame(&image(Format::I420, 96, 64, n), 20).unwrap();
    }
    let data = enc.finish().unwrap();
    let mut actual = SequenceDecoder::with_backend(&data, 1, 1, OpenH264).unwrap();
    let mut reference = SequenceDecoder::with_backend(&data, 1, 1, Ffmpeg).unwrap();
    assert!(actual.track().has_composition_offsets());
    for i in 0..12 {
        let expected = reference.next().unwrap().unwrap();
        // OpenH264 2.6.0 returns wrong pixels on this pattern. Permit
        // matching pixels if a later decoder has corrected the problem.
        match actual.next().unwrap() {
            Ok(f) => assert!(f.image.bytes == expected.image.bytes),
            Err(Error::UnverifiedReconstruction) => {
                assert_ne!(i, 0);
                assert!(actual.next().is_none());
                let recovered = actual.seek_frame(6).unwrap();
                assert!(recovered.image.bytes == reference.seek_frame(6).unwrap().image.bytes);
                return;
            }
            Err(e) => panic!("unexpected decoder failure: {e}"),
        }
    }
}

#[cfg(all(feature = "x264", feature = "ffmpeg"))]
#[test]
fn independent_runs_change_dimensions_and_depth() {
    use heif_core::{SequenceConfig, SequenceDescriptions, SequenceWriter};
    let build = |width, format| {
        let mut enc = SequenceEncoder::new(
            width,
            64,
            1000,
            SequencePlays::Finite(1),
            ENCODE_COLOR,
            EncoderOptions {
                bframes: 2,
                ..Default::default()
            },
        )
        .unwrap();
        for n in 0..5 {
            enc.push_frame(&image(format, width.into(), 64, n), 10 + n)
                .unwrap();
        }
        enc.finish().unwrap()
    };
    let a = build(96, Format::I420);
    let b = build(80, Format::I420p10);
    let t1 = AvcTrack::parse(&a).unwrap();
    let t2 = AvcTrack::parse(&b).unwrap();
    let mut writer =
        SequenceWriter::new(96, 64, 1000, SequencePlays::Finite(1), ENCODE_COLOR).unwrap();
    let mut indices = vec![];
    for (base, idx, t) in [(0, 1, &t1), (5, 2, &t2), (10, 1, &t1)] {
        assert!(t.has_composition_offsets());
        for (i, sample) in t.samples().iter().enumerate() {
            writer
                .push_sample_at(
                    sample.bytes,
                    sample.duration,
                    sample.is_sync,
                    base + t.output_index(i).unwrap(),
                )
                .unwrap();
            indices.push(idx);
        }
    }
    let configs = [
        SequenceConfig::Avc(t1.sample_entry(0).unwrap().avc_config),
        SequenceConfig::Avc(t2.sample_entry(0).unwrap().avc_config).with_dimensions(80, 64),
    ];
    let bytes = writer
        .finish_with_descriptions(
            SequenceDescriptions {
                configs: &configs,
                indices: &indices,
            },
            None,
            None,
        )
        .unwrap();
    let decode = |data| {
        SequenceDecoder::with_backend(data, 1, 1, Ffmpeg)
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap()
    };
    let first = decode(&a);
    let second = decode(&b);
    let mut seq = SequenceDecoder::with_backend(&bytes, 1, 1, Ffmpeg).unwrap();
    let expected: Vec<_> = first.iter().chain(&second).chain(&first).collect();
    for exp in &expected {
        let f = seq.next().unwrap().unwrap();
        assert_eq!(
            (f.duration, f.image.width, f.image.format),
            (exp.duration, exp.image.width, exp.image.format)
        );
        assert!(f.image.bytes == exp.image.bytes);
    }
    assert!(seq.next().is_none());
    for i in [11, 4, 5, 9, 0, 14] {
        assert!(seq.seek_frame(i).unwrap().image.bytes == expected[i as usize].image.bytes);
    }
}

// libheif 1.23.7 tests/inband_coded_size_limit.cc, AVC case.
#[test]
#[ignore = "requires original libheif 1.23.7 inputs"]
fn upstream_p1110_avc_coded_size() {
    let root = std::path::PathBuf::from(std::env::var_os("P1110_FIXTURES").unwrap());
    let file = std::fs::read(root.join("inband_coded_size_limit/003.heif")).unwrap();
    let item = heif_core::PrimaryItem::parse(&file).unwrap();
    assert_eq!(item.kind, *b"avc1");
    assert_eq!((item.width, item.height), (64, 64));
    assert_eq!(item.avc_config.unwrap()[5] & 31, 0);
    assert_eq!(
        heif_core::avc::max_coded_size(&item.data, 4).unwrap(),
        (1024, 512)
    );
    for backend in [Auto, OpenH264, Ffmpeg] {
        assert!(matches!(
            decode_planar_with_backend(&file, backend),
            Err(Error::Container(heif_core::ItemError::Limit))
        ));
    }
}
