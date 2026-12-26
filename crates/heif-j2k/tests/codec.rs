// SPDX-License-Identifier: LGPL-3.0-or-later
use heif_core::{DecoderBackend::*, PrimaryItem, jpeg2000};
use heif_j2k::{Format::*, *};
use heif_pixels::{ENCODE_COLOR, PlanarInfo};

fn image(width: u32, height: u32, format: Format) -> PlanarImage {
    let n = PlanarInfo::required_bytes(width, height, format).unwrap();
    let mut bytes = Vec::with_capacity(n);
    for i in 0..n / format.bytes_per_sample() {
        let v = ((i * 17 + i / 31 * 53 + 77) % (1 << format.bit_depth())) as u16;
        bytes.extend_from_slice(&v.to_le_bytes()[..format.bytes_per_sample()]);
    }
    PlanarImage {
        width,
        height,
        format,
        bytes,
        source_color: ENCODE_COLOR,
    }
}
fn lossless() -> Encoder<'static> {
    Encoder::OpenJpeg(EncodeMode::Lossless)
}
fn round_trip(encoder: Encoder<'_>) {
    for f in [
        I400, I400p10, I400p12, I420, I420p10, I420p12, I422, I422p10, I422p12, I444, I444p10,
        I444p12,
    ] {
        let src = image(65, 47, f);
        let bytes = encode_planar(&src, encoder).unwrap();
        let item = PrimaryItem::parse(&bytes).unwrap();
        assert_eq!(&item.kind, b"j2k1");
        assert_eq!(
            item.pixel_depths.unwrap(),
            vec![f.bit_depth(); f.plane_count()]
        );
        let info = Codestream::parse(&item.data).unwrap();
        assert!(info.reversible);
        assert_eq!(info.high_throughput, matches!(encoder, Encoder::OpenJph(_)));
        for backend in available_decoders() {
            let got = decode_planar_with_backend(&bytes, backend.backend);
            if info.high_throughput
                && backend.backend == Ffmpeg
                && backend
                    .version
                    .split('.')
                    .next()
                    .unwrap()
                    .parse::<u32>()
                    .unwrap()
                    < 61
            {
                assert!(got.is_err());
                continue;
            }
            let got = got.unwrap_or_else(|e| panic!("{info:?} {backend:?} {e}"));
            assert_eq!(got.format, src.format);
            assert_eq!(got.source_color, src.source_color);
            assert!(
                got.bytes == src.bytes,
                "{info:?} {backend:?} first mismatch {:?}",
                got.bytes.iter().zip(&src.bytes).position(|(a, b)| a != b)
            );
        }
    }
}
#[test]
fn part_one_lossless() {
    round_trip(lossless())
}

#[cfg(feature = "openjph")]
#[test]
fn high_throughput_lossless() {
    round_trip(Encoder::OpenJph(HtOptions {
        lossless: true,
        ..Default::default()
    }))
}

#[test]
fn reject_invalid_layout_mapping_and_markers() {
    let mut src = image(65, 47, I420p10);
    let bytes = encode_planar(&src, lossless()).unwrap();
    assert!(decode_planar_with_backend(&bytes, Dav1d).is_err());
    assert!(encode_packet(&src, Encoder::OpenJpeg(EncodeMode::Lossy(101))).is_err());
    src.bytes[1] = 255;
    assert!(encode_packet(&src, lossless()).is_err());
    src.bytes.pop();
    assert!(encode_packet(&src, lossless()).is_err());
    let packet = PrimaryItem::parse(&bytes).unwrap().data;
    let header = jpeg2000::header(false);
    for end in 0..packet.len() {
        assert!(Codestream::parse(&packet[..end]).is_err());
    }
    for (index, v) in [
        (6, 64),
        (42, 0x89),
        (43, 0),
        (45, 7),
        (47, 0),
        (24, 255),
        (8, 255),
    ] {
        let mut p = packet.to_vec();
        p[index] = v;
        assert!(Codestream::parse(&p).is_err(), "{index}");
    }
    assert!(decode_packet(&header, &packet, (64, 47), None, Auto).is_err());
    assert!(decode_packet(&jpeg2000::header(true), &packet, (65, 47), None, Auto).is_err());
    let mut duplicate = header.clone();
    duplicate.extend(&header);
    assert!(jpeg2000::components(&duplicate).is_err());
    let mut map = header;
    map.extend_from_slice(b"\0\0\0\x14cmap\0\0\0\0\0\x01\0\0\0\x02\0\0");
    assert_eq!(jpeg2000::components(&map).unwrap(), 3);
    map.pop();
    assert!(jpeg2000::components(&map).is_err());
}

#[test]
fn sample_local_configuration() {
    let mut seq = SequenceEncoder::new(
        65,
        47,
        1000,
        SequencePlays::Finite(2),
        ENCODE_COLOR,
        lossless(),
    )
    .unwrap();
    let a = image(65, 47, I420p12);
    let b = image(65, 47, I444);
    seq.push_frame(&a, 100).unwrap();
    assert!(seq.push_frame(&image(65, 47, I400), 10).is_err());
    seq.push_frame(&b, 250).unwrap();
    let file = seq.finish().unwrap();
    let track = Jpeg2000Track::parse(&file).unwrap();
    for (index, img) in [a, b].iter().enumerate() {
        assert_eq!(decode_sample(&track, index, Auto).unwrap().bytes, img.bytes);
    }
}

#[cfg(feature = "openjph")]
#[test]
fn ht_coding_options() {
    let src = image(128, 96, I444p10);
    let opt = HtOptions {
        lossless: true,
        progression: Progression::Rlcp,
        decompositions: 3,
        block: (32, 32),
        tile: Some((64, 48)),
        tlm: true,
        tile_parts: TileParts::Resolution,
        comment: Some("HEIF-RS"),
    };
    assert!(matches!(
        encode_packet(
            &src,
            Encoder::OpenJph(HtOptions {
                decompositions: 0,
                ..opt
            })
        ),
        Err(Error::Container(heif_core::ItemError::Unsupported(_)))
    ));
    let packet = encode_packet(&src, Encoder::OpenJph(opt)).unwrap();
    let info = Codestream::parse(&packet).unwrap();
    assert_eq!(
        (
            info.tile_width,
            info.tile_height,
            info.block_size,
            info.levels,
            info.progression
        ),
        (64, 48, (32, 32), 3, 1)
    );
    assert!(packet.windows(7).any(|p| p == b"HEIF-RS"));
    assert!(packet.windows(2).any(|p| p == [0xff, 0x55]));
    assert!(
        decode_packet(&jpeg2000::header(false), &packet, (128, 96), None, Auto)
            .unwrap()
            .bytes
            == src.bytes
    );
    for bad in [
        HtOptions {
            block: (3, 4),
            ..opt
        },
        HtOptions {
            comment: Some("a\0b"),
            ..opt
        },
        HtOptions {
            tile: Some((0, 1)),
            ..opt
        },
        HtOptions {
            decompositions: 33,
            ..opt
        },
    ] {
        assert!(encode_packet(&src, Encoder::OpenJph(bad)).is_err());
    }
}

#[cfg(all(feature = "openjph", feature = "ffmpeg"))]
#[test]
fn never_return_incorrect_reversible_ht_pixels() {
    // FFmpeg 7.1.5 reports success on this stream despite a bad cleanup
    // segment. A fixed implementation may instead return the exact samples.
    let mut src = image(96, 64, I400);
    for (i, v) in src.bytes.iter_mut().enumerate() {
        let (x, y) = (i % 96, i / 96);
        *v = (x * 17 + y * 11 + (x * y % 29) * 3) as u8;
    }
    let bytes = encode_planar(
        &src,
        Encoder::OpenJph(HtOptions {
            lossless: true,
            ..Default::default()
        }),
    )
    .unwrap();
    assert_eq!(decode_planar(&bytes).unwrap().bytes, src.bytes);
    match decode_planar_with_backend(&bytes, Ffmpeg) {
        Ok(out) => assert!(out.bytes == src.bytes),
        Err(
            Error::UnverifiedReconstruction
            | Error::Decode(Ffmpeg)
            | Error::Container(heif_core::ItemError::Unsupported(_)),
        ) => {}
        Err(e) => panic!("{e}"),
    }
}

#[test]
fn siz_sampling_limits_and_capability_lengths() {
    let data = encode_packet(&image(96, 64, I420), lossless()).unwrap();
    for (pos, val) in [
        (1, 0x4e),
        (3, 0x50),
        (5, 46),
        (5, 48),
        (41, 0),
        (41, 2),
        (41, 4),
        (41, 255),
        (43, 2),
        (46, 3),
        (47, 1),
        (49, 1),
        (50, 1),
    ] {
        let mut p = data.clone();
        p[pos] = val;
        assert!(Codestream::parse(&p).is_err(), "{pos}");
    }
    for marker in [
        &[0xff, 0x50, 0, 5, 0, 0, 0][..],
        &[0xff, 0x50, 0, 6, 0, 2, 0, 0],
        &[0xff, 0x50, 0, 8, 0, 0, 0, 0, 0, 0],
    ] {
        let mut p = data.clone();
        p.splice(51..51, marker.iter().copied());
        assert!(Codestream::parse(&p).is_err());
    }
    let mut other = data.clone();
    other.splice(51..51, [0xff, 0x50, 0, 10, 0, 0, 0, 3, 0, 1, 0, 2]);
    assert!(!Codestream::parse(&other).unwrap().high_throughput);
    let mut gap = data.clone();
    gap.splice(2..2, [0, 0]);
    assert!(Codestream::parse(&gap).is_err());
    let mut many = data;
    many[24..32].copy_from_slice(&[0, 0, 0, 1, 0, 0, 0, 1]);
    assert_eq!(Codestream::parse(&many), Err(heif_core::ItemError::Limit));
}

#[test]
fn explicit_unavailable_backend_never_changes_selection() {
    assert!(matches!(
        Encoder::default(),
        Encoder::OpenJpeg(EncodeMode::Lossless)
    ));
    assert_eq!(decoder_info(Auto).unwrap().backend, OpenJpeg);
    assert!(matches!(
        decoder_info(Libde265),
        Err(Error::BackendUnavailable(Libde265))
    ));
    #[cfg(not(feature = "ffmpeg"))]
    assert!(matches!(
        decoder_info(Ffmpeg),
        Err(Error::BackendUnavailable(Ffmpeg))
    ));
    #[cfg(not(feature = "openjph"))]
    assert!(matches!(
        encode_packet(&image(64, 64, I400), Encoder::OpenJph(HtOptions::default())),
        Err(Error::Container(heif_core::ItemError::Unsupported(_)))
    ));
}
