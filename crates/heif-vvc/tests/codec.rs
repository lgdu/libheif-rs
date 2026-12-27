// SPDX-License-Identifier: LGPL-3.0-or-later
use heif_pixels::{ENCODE_COLOR, PlanarInfo};
use heif_vvc::{DecoderBackend::*, *};

#[test]
fn decoder_selection_is_explicit() {
    assert!(matches!(
        decoder_info(Dav1d),
        Err(Error::BackendUnavailable(Dav1d))
    ));
    assert_eq!(decoder_info(Vvdec).is_ok(), cfg!(feature = "vvdec"));
    #[cfg(not(feature = "ffmpeg"))]
    assert!(matches!(
        decoder_info(Ffmpeg),
        Err(Error::BackendUnavailable(Ffmpeg))
    ));
    assert_eq!(decoder_info(Auto).ok(), available_decoders().next());
}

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

#[test]
fn reject_unavailable_encoder_and_invalid_options() {
    let img = image(Format::I420, 64, 64, 0);
    for backend in [EncoderBackend::Uvg266, EncoderBackend::Vvenc] {
        let options = EncoderOptions {
            backend,
            ..Default::default()
        };
        if !backend.available() {
            assert!(
                matches!(encode_planar(&img, options),Err(Error::EncoderUnavailable(b)) if b==backend)
            );
            continue;
        }
        for opts in [
            EncoderOptions {
                quality: 101,
                ..options
            },
            EncoderOptions {
                keyint: u32::MAX,
                ..options
            },
            EncoderOptions {
                lossless: true,
                ..options
            },
        ] {
            assert!(encode_planar(&img, opts).is_err());
        }
        assert!(encode_planar(&image(Format::I422, 64, 64, 0), options).is_err());
        let mut enc =
            SequenceEncoder::new(64, 64, 25, SequencePlays::Finite(1), ENCODE_COLOR, options)
                .unwrap();
        assert!(enc.push_frame(&img, 0).is_err());
        assert!(enc.push_frame(&image(Format::I420, 72, 64, 0), 1).is_err());
        let mut bad = image(Format::I420, 64, 64, 0);
        bad.bytes.pop();
        assert!(enc.push_frame(&bad, 1).is_err());
        assert!(enc.finish().is_err());
    }
}

// libheif tests/sequence_mixed_frame_size.cc, both VVC backends. A rejected
// input must not consume a timestamp or poison the native encoder.
#[cfg(any(feature = "vvenc", feature = "uvg266"))]
#[test]
fn fixed_size_rejections_preserve_the_original_stream() {
    #[cfg(feature = "uvg266")]
    let _guard = UVG_TEST.lock().unwrap_or_else(|e| e.into_inner());
    let solid = |w, h| {
        let mut frame = image(Format::I420, w, h, 0);
        frame.bytes.fill(128);
        frame
    };
    for backend in [EncoderBackend::Vvenc, EncoderBackend::Uvg266] {
        if !backend.available() {
            continue;
        }
        let opts = EncoderOptions {
            backend,
            ..Default::default()
        };
        let mut enc =
            SequenceEncoder::new(128, 64, 25000, SequencePlays::Finite(1), ENCODE_COLOR, opts)
                .unwrap();
        enc.push_frame(&solid(128, 64), 1000).unwrap();
        for (w, h) in [(64, 64), (128, 128), (64, 128)] {
            let err = enc.push_frame(&solid(w, h), 1000).unwrap_err();
            assert!(matches!(err, Error::Invalid(_)));
            assert!(err.to_string().contains("size of the first frame"));
        }
        enc.push_frame(&solid(128, 64), 1000).unwrap();
        let file = enc.finish().unwrap();
        let track = VvcTrack::parse(&file).unwrap();
        assert_eq!(track.samples().len(), 2);
        assert_eq!(track.presentation_duration(), 2000);
        for info in available_decoders() {
            let mut decoder = SequenceDecoder::with_backend(&file, 1, 1, info.backend).unwrap();
            for i in 0..2 {
                let f = decoder.next().unwrap().unwrap();
                assert_eq!(
                    (f.image.width, f.image.height, f.pts, f.duration),
                    (128, 64, i * 1000, 1000)
                );
            }
            assert!(decoder.next().is_none());
        }
    }
}

#[cfg(feature = "uvg266")]
static UVG_TEST: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[cfg(feature = "uvg266")]
#[test]
fn uvg266_reentry_is_rejected_until_release() {
    let _guard = UVG_TEST.lock().unwrap_or_else(|e| e.into_inner());
    let options = EncoderOptions {
        backend: EncoderBackend::Uvg266,
        ..Default::default()
    };
    let img = image(Format::I420, 128, 128, 0);
    let mut enc = SequenceEncoder::new(
        128,
        128,
        25,
        SequencePlays::Finite(1),
        ENCODE_COLOR,
        options,
    )
    .unwrap();
    enc.push_frame(&img, 1).unwrap();
    assert!(matches!(
        encode_planar(&img, options),
        Err(Error::EncoderBusy)
    ));
    assert_eq!(
        VvcTrack::parse(&enc.finish().unwrap())
            .unwrap()
            .samples()
            .len(),
        1
    );
    assert!(encode_planar(&img, options).is_ok());
}

#[cfg(any(feature = "uvg266", feature = "vvenc"))]
fn still(backend: EncoderBackend, fmt: Format, w: u32, h: u32) {
    let src = image(fmt, w, h, 0);
    let file = encode_planar(
        &src,
        EncoderOptions {
            backend,
            quality: 70,
            ..Default::default()
        },
    )
    .unwrap();
    let item = heif_core::PrimaryItem::parse(&file).unwrap();
    let cfg = item.vvc_config.unwrap();
    let entry = VvcEntry::parse(cfg).unwrap();
    assert!(entry.is_irap(&item.data).unwrap());
    assert_eq!(entry.bit_depth(), fmt.bit_depth());
    assert_eq!(entry.chroma(), fmt.chroma_id());
    let mut nals = Vec::new();
    let mut packet = item.data.as_ref();
    while !packet.is_empty() {
        let len = u32::from_be_bytes(packet[..4].try_into().unwrap()) as usize;
        nals.push(&packet[4..4 + len]);
        packet = &packet[4 + len..];
    }
    let short = heif_core::vvc::configuration(entry.config_nals(), 2).unwrap();
    let media = heif_core::vvc::pack(&nals, 2).unwrap();
    assert!(
        decode_packet(
            &short,
            &media[..media.len() - 1],
            entry.dimensions(),
            None,
            Auto
        )
        .is_err()
    );
    let mut reference = None;
    for info in available_decoders() {
        let out = decode_planar_with_backend(&file, info.backend)
            .unwrap_or_else(|e| panic!("{info:?} {fmt:?}: {e}"));
        assert_eq!((out.width, out.height, out.format), (w, h, fmt));
        assert_eq!(out.source_color, src.source_color);
        let padded = decode_packet(&short, &media, entry.dimensions(), None, info.backend).unwrap();
        assert!(
            padded
                .crop(0, item.width - w, 0, item.height - h)
                .unwrap()
                .bytes
                == out.bytes
        );
        assert!(reference.get_or_insert_with(|| out.bytes.clone()) == &out.bytes);
    }
}

#[cfg(feature = "uvg266")]
#[test]
fn uvg266_still_odd_size_and_prefixes() {
    let _guard = UVG_TEST.lock().unwrap_or_else(|e| e.into_inner());
    still(EncoderBackend::Uvg266, Format::I420, 127, 127);
    still(EncoderBackend::Uvg266, Format::I400, 128, 128);
}

#[cfg(feature = "vvenc")]
#[test]
fn vvenc_still_chroma_depth_and_prefixes() {
    for fmt in [Format::I420, Format::I420p10, Format::I400, Format::I400p10] {
        still(EncoderBackend::Vvenc, fmt, 127, 125);
    }
}

#[cfg(any(feature = "uvg266", feature = "vvenc"))]
fn sequence(backend: EncoderBackend, gop: Gop, fmt: Format) {
    let durations = [40, 70, 31, 94, 9, 23, 40, 11, 37, 5, 8, 15];
    let opts = EncoderOptions {
        backend,
        gop,
        quality: 70,
        ..Default::default()
    };
    let mut enc =
        SequenceEncoder::new(128, 128, 1000, SequencePlays::Finite(2), ENCODE_COLOR, opts).unwrap();
    for (i, &duration) in durations.iter().enumerate() {
        enc.push_frame(&image(fmt, 128, 128, i as u32), duration)
            .unwrap();
    }
    let file = enc.finish().unwrap();
    let track = VvcTrack::parse(&file).unwrap();
    assert_eq!(track.samples().len(), durations.len());
    assert_eq!(
        track.has_composition_offsets(),
        gop == Gop::Unrestricted && backend == EncoderBackend::Vvenc
    );
    let mut first = Vec::new();
    for info in available_decoders() {
        let mut seq = SequenceDecoder::with_backend(&file, 2, 2, info.backend).unwrap();
        let frames = seq
            .by_ref()
            .collect::<Result<Vec<_>, _>>()
            .unwrap_or_else(|e| panic!("{info:?} {fmt:?} {gop:?}: {e}"));
        assert_eq!(frames.len(), 2 * durations.len());
        assert!(seq.next().is_none());
        let mut pts = 0;
        for (i, f) in frames.iter().enumerate() {
            assert_eq!(f.play_index as usize, i / durations.len());
            assert_eq!(f.index, i % durations.len());
            assert_eq!(f.pts, pts);
            assert_eq!(f.duration, durations[f.index]);
            assert_eq!(track.output_index(f.sample_index), Some(f.index));
            assert_eq!(f.image.format, fmt);
            pts += u64::from(f.duration);
            if first.len() == f.index {
                first.push(f.image.bytes.clone());
            }
            assert!(first[f.index] == f.image.bytes, "{info:?} frame {i}");
        }
        for i in [23, 1, 10, 12, 0] {
            let f = &frames[i];
            let a = seq.seek_frame(i as u64).unwrap();
            assert_eq!((a.sample_index, a.pts), (f.sample_index, f.pts));
            assert!(a.image.bytes == f.image.bytes);
            let b = seq
                .seek_timestamp(f.pts + u64::from(f.duration) - 1)
                .unwrap();
            assert!(b.image.bytes == f.image.bytes);
            assert_eq!(
                seq.next().transpose().unwrap().map(|x| x.pts),
                frames.get(i + 1).map(|x| x.pts)
            );
        }
        assert!(seq.seek_frame(24).is_err());
        assert!(seq.seek_timestamp(pts).is_err());
    }
}

#[cfg(feature = "uvg266")]
#[test]
fn uvg266_low_delay_timing_loops_and_seeks() {
    let _guard = UVG_TEST.lock().unwrap_or_else(|e| e.into_inner());
    sequence(EncoderBackend::Uvg266, Gop::LowDelay, Format::I420);
}

#[cfg(feature = "vvenc")]
#[test]
fn vvenc_reordered_timing_loops_and_seeks() {
    sequence(EncoderBackend::Vvenc, Gop::Unrestricted, Format::I420p10);
}

#[cfg(all(feature = "vvdec", any(feature = "vvenc", feature = "uvg266")))]
#[test]
fn vvdec_32_threads_48_frames_and_eof() {
    // libheif tests/sequence_vvc_decoder_latency.cc uses 48 solid grey RGB
    // images. Give the encoder their native 4:2:0 equivalent directly.
    #[cfg(all(feature = "uvg266", not(feature = "vvenc")))]
    let _guard = UVG_TEST.lock().unwrap_or_else(|e| e.into_inner());
    let opts = EncoderOptions {
        gop: Gop::Unrestricted,
        ..Default::default()
    };
    let mut enc =
        SequenceEncoder::new(64, 64, 25, SequencePlays::Finite(1), ENCODE_COLOR, opts).unwrap();
    for i in 0..48 {
        let mut src = image(Format::I420, 64, 64, 0);
        src.bytes[..4096].fill(i * 5);
        src.bytes[4096..].fill(128);
        enc.push_frame(&src, 1).unwrap();
    }
    let file = enc.finish().unwrap();
    let mut decoder = SequenceDecoder::with_backend(&file, 32, 1, Vvdec).unwrap();
    for i in 0..48 {
        let f = decoder.next().unwrap().unwrap();
        assert_eq!((f.index, f.pts, f.duration), (i, i as u64, 1));
        assert!(f.image.bytes[0].abs_diff(i as u8 * 5) < 8);
    }
    assert!(decoder.next().is_none());
}

#[cfg(all(feature = "vvenc", any(feature = "vvdec", feature = "ffmpeg")))]
#[test]
fn vvenc_description_switch_restarts_reordered_runs() {
    use heif_core::{SequenceConfig, SequenceDescriptions, SequenceWriter};
    let build = |width, format| {
        let mut enc = SequenceEncoder::new(
            width,
            64,
            1000,
            SequencePlays::Finite(1),
            ENCODE_COLOR,
            EncoderOptions {
                gop: Gop::Unrestricted,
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
    let a = build(128, Format::I420);
    let b = build(64, Format::I420p10);
    let t1 = VvcTrack::parse(&a).unwrap();
    let t2 = VvcTrack::parse(&b).unwrap();
    let mut writer =
        SequenceWriter::new(128, 64, 1000, SequencePlays::Finite(1), ENCODE_COLOR).unwrap();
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
        SequenceConfig::Vvc(t1.sample_entry(0).unwrap().vvc_config),
        SequenceConfig::Vvc(t2.sample_entry(0).unwrap().vvc_config).with_dimensions(64, 64),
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
    for info in available_decoders() {
        let decode = |data| {
            SequenceDecoder::with_backend(data, 1, 1, info.backend)
                .unwrap()
                .collect::<Result<Vec<_>, _>>()
                .unwrap()
        };
        let first = decode(&a);
        let second = decode(&b);
        let mut seq = SequenceDecoder::with_backend(&bytes, 1, 1, info.backend).unwrap();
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
}

#[cfg(feature = "vvenc")]
#[test]
fn vvenc_low_delay_nonstandard_clock() {
    // 1009/40 fps has no integer tick count at VVenC's default 27 MHz.
    let mut enc = SequenceEncoder::new(
        128,
        64,
        1009,
        SequencePlays::Finite(1),
        ENCODE_COLOR,
        EncoderOptions {
            gop: Gop::LowDelay,
            ..Default::default()
        },
    )
    .unwrap();
    let first = image(Format::I420, 128, 64, 0);
    for outside in [1, 1010] {
        assert!(matches!(
            enc.push_frame(&first, outside),
            Err(Error::Unsupported("encoder frame rate"))
        ));
    }
    for (i, dt) in [40, 33, 47].into_iter().enumerate() {
        enc.push_frame(&image(Format::I420, 128, 64, i as u32), dt)
            .unwrap();
    }
    let file = enc.finish().unwrap();
    let track = VvcTrack::parse(&file).unwrap();
    assert!(!track.has_composition_offsets());
    assert_eq!(
        (track.timescale, track.presentation_duration()),
        (1009, 120)
    );
    for info in available_decoders() {
        let mut decoder = SequenceDecoder::with_backend(&file, 1, 1, info.backend).unwrap();
        for (pts, duration) in [(0, 40), (40, 33), (73, 47)] {
            let frame = decoder.next().unwrap().unwrap();
            assert_eq!((frame.pts, frame.duration), (pts, duration));
        }
        assert!(decoder.next().is_none());
    }
}

// The same 64x64 flat I420 frame encoded with VVenC 1.14 (intra, QP 19),
// once without VUI, once with full-range BT.709. The picture is identical.
// Keep both parameter sets here so standalone decoder builds also test CICP.
#[cfg(any(feature = "vvdec", feature = "ffmpeg"))]
#[test]
fn native_colour_without_colr_and_explicit_override() {
    use heif_core::{Nclx, vvc};
    let mut sps = vec![
        0, 121, 0, 13, 2, 16, 128, 0, 128, 130, 4, 18, 160, 62, 155, 116, 200, 210, 41, 55, 156,
        38, 202, 198, 8, 16, 78, 10, 191, 244, 187, 47, 243, 146, 0, 0, 3, 0, 2, 0, 0, 3, 0, 50,
    ];
    let pps = [0, 129, 0, 0, 65, 2, 8, 152, 12, 251, 130];
    let packet = vvc::pack(
        &[&[0, 65, 196, 0, 192, 16, 82, 94, 253, 173, 37, 96, 128]],
        4,
    )
    .unwrap();
    let mut decode = |suffix: &[u8], signal: Option<Nclx>| {
        sps.truncate(44);
        sps.extend_from_slice(suffix);
        let config = vvc::configuration(&[&sps, &pps], 4).unwrap();
        for info in available_decoders() {
            let expected = match (signal, info.backend) {
                (Some(c), _) => c,
                (None, Ffmpeg) => Nclx {
                    primaries: 2,
                    transfer: 2,
                    matrix: 2,
                    full_range: false,
                },
                _ => ENCODE_COLOR,
            };
            let raw = decode_packet(&config, &packet, (64, 64), None, info.backend).unwrap();
            assert_eq!(raw.source_color, expected, "{info:?}");
            let tagged =
                decode_packet(&config, &packet, (64, 64), Some(ENCODE_COLOR), info.backend)
                    .unwrap();
            assert_eq!(tagged.source_color, ENCODE_COLOR);
            assert!(raw.bytes == tagged.bytes);
        }
    };
    decode(&[98], None);
    let bt709 = Nclx {
        primaries: 1,
        transfer: 1,
        matrix: 1,
        full_range: true,
    };
    decode(&[105, 128, 188, 5, 1, 1, 1, 160, 64], Some(bt709));
    // Clear only vui_video_full_range_flag.
    decode(
        &[105, 128, 188, 5, 1, 1, 1, 32, 64],
        Some(Nclx {
            full_range: false,
            ..bt709
        }),
    );
}

#[cfg(all(feature = "vvenc", any(feature = "vvdec", feature = "ffmpeg")))]
#[test]
fn short_prefix_sequence_switch_decodes_real_slices() {
    use heif_core::{SequenceConfig, SequenceDescriptions, SequenceWriter, vvc};
    let mut encoder = SequenceEncoder::new(
        64,
        64,
        1000,
        SequencePlays::Finite(1),
        ENCODE_COLOR,
        EncoderOptions {
            backend: EncoderBackend::Vvenc,
            ..Default::default()
        },
    )
    .unwrap();
    let mut plane = image(Format::I420, 64, 64, 0);
    plane.bytes.fill(128);
    plane.bytes[..64 * 64].fill(76);
    encoder.push_frame(&plane, 40).unwrap();
    let file = encoder.finish().unwrap();
    let track = VvcTrack::parse(&file).unwrap();
    let entry = track.sample_entry(0).unwrap();
    let mut packet = track.samples()[0].bytes;
    let mut units = Vec::new();
    while !packet.is_empty() {
        let length = u32::from_be_bytes(packet[..4].try_into().unwrap()) as usize;
        let unit = &packet[4..4 + length];
        // Discard only optional encoder-identification SEI. The actual
        // coded slices, picture headers and parameter sets stay intact.
        if !matches!(unit[1] >> 3, 23 | 24) {
            units.push(unit);
        }
        packet = &packet[4 + length..];
    }
    let sizes = [1, 2, 4];
    let configs = sizes.map(|n| vvc::configuration(entry.config_nals(), n).unwrap());
    let entries = configs.each_ref().map(|c| SequenceConfig::Vvc(c));
    let mut mux =
        SequenceWriter::new(64, 64, 1000, SequencePlays::Finite(1), ENCODE_COLOR).unwrap();
    let indices = [1, 2, 3, 1];
    for &i in &indices {
        let packet = vvc::pack(&units, sizes[i as usize - 1]).unwrap();
        mux.push_sample(&packet, 40, true).unwrap();
    }
    let output = mux
        .finish_with_descriptions(
            SequenceDescriptions {
                configs: &entries,
                indices: &indices,
            },
            None,
            None,
        )
        .unwrap();
    for info in available_decoders() {
        let mut reference = SequenceDecoder::with_backend(&file, 1, 1, info.backend).unwrap();
        let expected = reference.next().unwrap().unwrap();
        let frames = SequenceDecoder::with_backend(&output, 1, 1, info.backend)
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        assert_eq!(frames.len(), 4);
        for (i, f) in frames.iter().enumerate() {
            assert_eq!((f.pts, f.duration), (40 * i as u64, 40));
            assert_eq!(f.image.bytes, expected.image.bytes);
        }
    }
}
