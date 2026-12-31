// SPDX-License-Identifier: LGPL-3.0-or-later
//! AVC configuration and packet tests. The byte fixtures reproduce the
//! assertions in libheif 1.23.7 tests/avc_box.cc and coded_picture_count.cc.
/*
  libheif AVC (H.264) unit tests

  MIT License

  Copyright (c) 2023 Brad Hards <bradh@frogmouth.net>

  Permission is hereby granted, free of charge, to any person obtaining a copy
  of this software and associated documentation files (the "Software"), to deal
  in the Software without restriction, including without limitation the rights
  to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
  copies of the Software, and to permit persons to whom the Software is
  furnished to do so, subject to the following conditions:

  The above copyright notice and this permission notice shall be included in all
  copies or substantial portions of the Software.

  THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
  IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
  FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
  AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
  LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
  OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
  SOFTWARE.
*/
use heif_core::{
    AvcEntry, AvcTrack, Boxes, CttsVersion, DecoderRun, FileType, ItemError, MixedTrack, Nclx,
    PrimaryItem, SequenceCodec, SequenceConfig, SequenceDecodeBudget, SequenceDescriptions,
    SequencePlays, SequenceWriter, SingleImage,
    avc::{self, Sps, configuration, pack},
};

const SPS: &[u8] = &[0x67, 0x42, 0xc0, 0x0a, 0xda, 0x10, 0x99];
const PPS: &[u8] = &[0x68, 0xe8, 0x43, 0x83, 0x92, 0xc8, 0xb0];
// Minimal slice prefixes for container tests only. Pixel tests use x264.
const IDR: &[u8] = &[0x65, 0x80];
const DELTA: &[u8] = &[0x41, 0x80];
const COLOR: Nclx = Nclx {
    primaries: 1,
    transfer: 13,
    matrix: 6,
    full_range: true,
};

#[test]
fn avcc_parameter_sets_and_record_preservation() {
    let bytes = [
        0, 0, 0, 0x34, b'a', b'v', b'c', b'C', 1, 0x42, 0x80, 0x1e, 0xff, 0xe1, 0, 0x1a, 0x67,
        0x64, 0x00, 0x28, 0xac, 0x72, 0x04, 0x40, 0x40, 0x04, 0x1a, 0x10, 0x00, 0x00, 0x03, 0x00,
        0x10, 0x00, 0x00, 0x03, 0x03, 0x20, 0xf1, 0x83, 0x18, 0x46, 0x01, 0x00, 0x07, 0x68, 0xe8,
        0x43, 0x83, 0x92, 0xc8, 0xb0,
    ];
    let mut boxes = Boxes::new(&bytes);
    let b = boxes.next().unwrap().unwrap();
    assert_eq!(&b.kind, b"avcC");
    assert!(boxes.next().is_none());
    let entry = AvcEntry::parse(b.payload).unwrap();
    assert_eq!(&entry.avc_config[..4], &[1, 66, 0x80, 30]);
    assert_eq!(entry.nal_length_size, 4);
    assert_eq!(entry.config_nals(), &[&bytes[16..42], PPS]);
    assert_eq!((entry.bit_depth(), entry.chroma()), (8, 1));
    assert_eq!(
        entry.to_string(),
        concat!(
            "Box: avcC -----\n",
            "size: 52   (header size: 8)\n",
            "configuration_version: 1\n",
            "AVCProfileIndication: 66 (Constrained Baseline)\n",
            "profile_compatibility: 128\n",
            "AVCLevelIndication: 30\n",
            "Chroma format: 4:2:0\n",
            "Bit depth luma: 8\n",
            "Bit depth chroma: 8\n",
            "SPS: 67 64 00 28 ac 72 04 40 40 04 1a 10 00 00 03 00 ",
            "10 00 00 03 03 20 f1 83 18 46 \n",
            "PPS: 68 e8 43 83 92 c8 b0 \n",
        )
    );
    let (w, h) = entry.dimensions();
    let packet = pack(&[IDR], 4).unwrap();
    let file = SingleImage::Avc {
        config: b.payload,
        packet: &packet,
    }
    .mux_avc(w, h, COLOR)
    .unwrap();
    assert!(file.windows(bytes.len()).any(|slice| slice == bytes));

    // libheif v1.23.7 tests/inband_coded_size_limit.cc uses the same
    // SPS in the sample instead of avcC. The two locations must be
    // checked against the same declared dimensions.
    let small = (64, 64);
    let config = configuration(SPS, PPS, 4).unwrap();
    let mut sps = 26u32.to_be_bytes().to_vec();
    sps.extend_from_slice(entry.config_nals()[0]);
    assert_eq!(avc::max_coded_size(&sps, 4).unwrap(), (1024, 512));
    assert!(matches!(
        AvcEntry::parse_picture(b.payload, &packet, small),
        Err(ItemError::Limit)
    ));
    assert!(matches!(
        AvcEntry::parse_picture(&config, &sps, small),
        Err(ItemError::Limit)
    ));
    // Disallowed in-band parameter sets remain invalid inside the budget.
    assert!(matches!(
        AvcEntry::parse_picture(&config, &sps, (w, h)),
        Err(ItemError::Invalid(_))
    ));
    assert!(AvcEntry::parse_picture(&config, &packet, small).unwrap().1);
}

#[test]
fn invalid_chroma_format() {
    let mut bad = [0x20; 24];
    bad[1] = 0x2c;
    bad[4] = 0;
    bad[7] = 0;
    assert!(matches!(Sps::parse(&bad), Err(ItemError::Invalid(_))));
    bad[0] = 0x67;
    assert!(matches!(Sps::parse(&bad), Err(ItemError::Invalid(_))));
}

#[test]
fn invalid_scaling_list_code() {
    let mut bad = vec![0x67, 0x64, 0, 0x1f, 0xad, 0x80, 0, 0, 0, 0x3f];
    bad.extend([255; 40]);
    assert!(matches!(Sps::parse(&bad), Err(ItemError::Invalid(_))));
    // Escape the forbidden prefix as well to exercise the scaling-list
    // parser independently of the preceding EBSP check.
    bad.insert(8, 3);
    assert!(matches!(Sps::parse(&bad), Err(ItemError::Invalid(_))));
}

#[test]
fn sps_crop_units() {
    let main = [
        0x67, 0x4d, 0x40, 0x0b, 0xec, 0xc1, 0x42, 0xbc, 0xd3, 0x42, 0, 0, 3, 0, 0x32, 0, 0, 3, 0,
        4, 0x1e, 0x28, 0x53, 0x34,
    ];
    let high = [
        0x67, 0x64, 0x00, 0x1f, 0x91, 0x96, 0x82, 0x85, 0x79, 0xa6, 0x40,
    ];
    let interlaced = [0x67, 0x4d, 0x40, 0x1e, 0xda, 0x0a, 0x29, 0xcd, 0x68];
    for (nal, chroma, size, fields) in [
        (&main[..], 1, (150, 150), false),
        (&high[..], 3, (155, 155), false),
        (&interlaced[..], 1, (150, 152), true),
    ] {
        let info = Sps::parse(nal).unwrap();
        assert_eq!(info.coded, (160, 160));
        assert_eq!(info.visible, size);
        assert_eq!(info.interlaced, fields);
        assert_eq!(info.chroma, chroma);
        let config = configuration(nal, PPS, 4).unwrap();
        let entry = AvcEntry::parse(&config).unwrap();
        assert_eq!(entry.coded_dimensions(), info.coded);
        assert_eq!(entry.dimensions(), size);
    }
    let mut legacy = configuration(&high, PPS, 4).unwrap();
    let n = legacy.len();
    assert_eq!(&legacy[n - 4..], &[255, 248, 248, 0]);
    legacy[n - 4..].copy_from_slice(&[3, 0, 0, 0]);
    assert_eq!(AvcEntry::parse(&legacy).unwrap().chroma(), 3);
    legacy[n - 4] = 1;
    assert!(AvcEntry::parse(&legacy).is_err());
    legacy.truncate(n - 4);
    assert_eq!(AvcEntry::parse(&legacy).unwrap().chroma(), 3);
}

#[test]
fn interlace_capable_entry_accepts_frames_but_not_individual_fields() {
    let sps = [0x67, 0x4d, 0x40, 0x1e, 0xda, 0x0a, 0x29, 0xcd, 0x68];
    let config = configuration(&sps, PPS, 4).unwrap();
    let entry = AvcEntry::parse(&config).unwrap();
    assert!(entry.interlaced());
    // first_mb=0, slice_type=P, pps=0, frame_num=0 (4 bits), field_pic_flag.
    let full = pack(&[&[0x41, 0xe0, 0x80]], 4).unwrap();
    assert!(!entry.is_idr(&full).unwrap());
    for flag in [0x40, 0xc0] {
        let field = pack(&[&[0x41, 0xe1, flag]], 4).unwrap();
        assert!(matches!(
            entry.is_idr(&field),
            Err(ItemError::Unsupported("separate AVC field picture"))
        ));
        assert!(entry.annex_b(&field, true).is_err());
        assert!(AvcEntry::parse_picture(&config, &field, entry.dimensions()).is_err());
    }
}

#[test]
fn reject_bad_ordinary_or_subset_sps_after_valid_sps() {
    let mut bad = [
        0x67, 0x42, 0xc0, 0x0a, 0xda, 0x10, 0x9c, 0x90, 0x00, 0x20, 0x01, 0, 0, 3, 0, 1, 0xff,
        0xff, 0, 1,
    ];
    let valid = [0x67, 0x42, 0xc0, 0x0a, 0xda, 0x10, 0x9c, 0x9d];
    let mut data = vec![0, 0, 0, valid.len() as u8];
    data.extend(valid);
    assert_eq!(avc::max_coded_size(&data, 4).unwrap(), (64, 64));
    data.extend([0, 0, 0, bad.len() as u8]);
    for header in [0x67, 0x6f] {
        bad[0] = header;
        data.extend(bad);
        assert!(matches!(
            avc::max_coded_size(&data, 4),
            Err(ItemError::Invalid(_))
        ));
        data.truncate(data.len() - bad.len());
    }
}

#[test]
fn count_slices_and_reject_incomplete_or_embedded_prefixes() {
    assert_eq!(
        avc::picture_count(&[2, 0x42, 0x80, 5, 0x74, 1, 2, 3, 0x80], 1).unwrap(),
        2
    );
    assert!(avc::picture_count(&[4, 0x74, 1, 2, 3], 1).is_err());
    for tail in 0..=2 {
        assert!(avc::picture_count(&[6, 0x65, 0x80, 0, 0, tail, 0x80], 1).is_err());
    }
    let mut data = pack(&[IDR, &[0x65, 0x40]], 4).unwrap();
    assert_eq!(avc::picture_count(&data, 4).unwrap(), 1);
    data.extend(pack(&[IDR], 4).unwrap());
    assert_eq!(avc::picture_count(&data, 4).unwrap(), 2);
    let config = configuration(SPS, PPS, 4).unwrap();
    let entry = AvcEntry::parse(&config).unwrap();
    assert!(entry.is_idr(&data).is_err());
    for bad in [
        &[0, 0, 0, 7, 0x65, 0x80, 0, 0, 1, 0x65, 0x80][..],
        &[0, 0, 0, 12, 0x65, 0x80],
    ] {
        assert!(avc::picture_count(bad, 4).is_err());
        assert!(entry.annex_b(bad, true).is_err());
    }
}

#[test]
fn length_prefix_still_item_and_annex_b() {
    for size in [1, 2, 4] {
        let config = configuration(SPS, PPS, size).unwrap();
        let entry = AvcEntry::parse(&config).unwrap();
        let packet = pack(&[IDR], size).unwrap();
        let file = SingleImage::Avc {
            config: &config,
            packet: &packet,
        }
        .mux_avc(64, 64, COLOR)
        .unwrap();
        assert_eq!(FileType::parse(&file).unwrap().major_brand, *b"avci");
        let item = PrimaryItem::parse(&file).unwrap();
        assert_eq!(item.kind, *b"avc1");
        assert_eq!(item.avc_config, Some(config.as_slice()));
        assert_eq!(item.pixel_depths, Some(&[8u8; 3][..]));
        assert_eq!(item.data.as_ref(), packet);
        let start = &[0, 0, 0, 1][..];
        assert_eq!(
            entry.annex_b(&packet, true).unwrap(),
            [start, SPS, start, PPS, start, IDR].concat()
        );
        assert_eq!(
            entry.annex_b(&packet, false).unwrap(),
            [start, IDR].concat()
        );
        for n in 0..config.len() {
            assert!(AvcEntry::parse(&config[..n]).is_err());
        }
        for n in 0..packet.len() {
            assert!(entry.is_idr(&packet[..n]).is_err());
        }
        let mut bad = packet.clone();
        bad[0] = 0xff;
        assert!(entry.annex_b(&bad, false).is_err());
        for b in [0x67, 0x68, 0x6f, 0xe5] {
            let mut bad = packet.clone();
            bad[size] = b;
            assert!(entry.annex_b(&bad, false).is_err());
        }
        let mut bad = config.clone();
        bad[4] = 0xfe;
        assert!(AvcEntry::parse(&bad).is_err());
        assert!(pack(&[IDR, DELTA], size).is_err());
        assert!(
            SingleImage::Avc {
                config: &config,
                packet: &packet
            }
            .mux(63, 64)
            .is_err()
        );
        assert!(
            SingleImage::Avc {
                config: &config,
                packet: &pack(&[DELTA], size).unwrap()
            }
            .mux(64, 64)
            .is_err()
        );
    }
    assert!(pack(&[IDR], 3).is_err());
    assert!(pack(&[&[0x65; 256]], 1).is_err());
    assert!(configuration(SPS, PPS, 3).is_err());
}

fn writer() -> SequenceWriter {
    SequenceWriter::new(64, 64, 1000, SequencePlays::Finite(2), COLOR).unwrap()
}

#[test]
fn reordered_track_vfr_and_sync_fallback() {
    let config = configuration(SPS, PPS, 4).unwrap();
    let key = pack(&[IDR], 4).unwrap();
    let dependent = pack(&[DELTA], 4).unwrap();
    for version in [CttsVersion::V0, CttsVersion::V1] {
        let mut w = writer();
        w.set_ctts_version(version);
        for i in [0, 3, 1, 2, 4] {
            let sync = i == 0 || i == 4;
            w.push_sample_at(
                if sync { &key } else { &dependent },
                (i as u32 + 1) * 10,
                sync,
                i,
            )
            .unwrap();
        }
        let mut data = w.finish(SequenceConfig::Avc(&config), None).unwrap();
        assert_eq!(FileType::parse(&data).unwrap().major_brand, *b"avcs");
        let track = AvcTrack::parse(&data).unwrap();
        assert_eq!(track.plays, SequencePlays::Finite(2));
        assert_eq!(track.duration, 150);
        for (i, slot) in [0, 3, 1, 2, 4].into_iter().enumerate() {
            let sample = &track.samples()[i];
            assert_eq!(sample.duration, 10 * (slot as u32 + 1));
            assert_eq!(sample.pts, (slot * (slot + 1) * 5) as u64);
            assert_eq!(track.sample_at_pts(sample.pts), Some(i));
            assert_eq!(track.idr_restart(i).unwrap(), if i == 4 { 4 } else { 0 });
        }
        let offset = track.samples()[4].bytes.as_ptr().addr() - data.as_ptr().addr();
        data[offset + 4] = 0x41;
        let false_sync = AvcTrack::parse_track(&data, 0).unwrap();
        assert_eq!(false_sync.nearest_sync_sample(4), Some(4));
        assert_eq!(false_sync.idr_restart(4).unwrap(), 0);
    }
    let mut w = writer();
    w.push_sample(&dependent, 1, true).unwrap();
    assert!(w.finish(SequenceConfig::Avc(&config), None).is_err());
}

#[test]
fn switch_prefix_width_between_idr_samples() {
    let mut w = writer();
    let a = configuration(SPS, PPS, 1).unwrap();
    let b = configuration(SPS, PPS, 4).unwrap();
    w.push_sample(&pack(&[IDR], 1).unwrap(), 30, true).unwrap();
    w.push_sample(&pack(&[IDR], 4).unwrap(), 40, true).unwrap();
    let file = w
        .finish_with_descriptions(
            SequenceDescriptions {
                configs: &[SequenceConfig::Avc(&a), SequenceConfig::Avc(&b)],
                indices: &[1, 2],
            },
            None,
            None,
        )
        .unwrap();
    let track = AvcTrack::parse(&file).unwrap();
    assert_eq!(track.idr_restart(1).unwrap(), 1);
    let mixed = MixedTrack::parse(&file).unwrap();
    for (i, n) in [1, 4].into_iter().enumerate() {
        let DecoderRun::Avc(run) = mixed.decoder_run(i).unwrap() else {
            panic!()
        };
        assert_eq!(run.nal_length_size, n);
        assert_eq!(run.samples().len(), 1);
    }
}

#[test]
fn avc_has_an_independent_pending_packet_limit() {
    let mut budget = SequenceDecodeBudget::default();
    for _ in 0..32 {
        budget.submit(SequenceCodec::Avc).unwrap();
    }
    budget.submit(SequenceCodec::Hevc).unwrap();
    assert!(budget.submit(SequenceCodec::Avc).is_err());
}

#[test]
fn top_left_odd_aperture_requires_explicit_crop() {
    let config = configuration(SPS, PPS, 4).unwrap();
    let packet = pack(&[IDR], 4).unwrap();
    let image = || SingleImage::Avc {
        config: &config,
        packet: &packet,
    };
    let data = image().mux_avc_cropped(63, 47, COLOR).unwrap();
    let item = PrimaryItem::parse(&data).unwrap();
    assert!(item.has_transform && !item.has_orientation);
    assert_eq!((item.width, item.height), (64, 64));
    assert_eq!(
        heif_core::grid_crop(item.width, item.height, item.clean_aperture.unwrap()).unwrap(),
        (0, 0, 63, 47)
    );
    assert!(image().mux_avc_cropped(65, 47, COLOR).is_err());
    assert!(image().mux_avc(63, 47, COLOR).is_err());
}

#[test]
fn initial_idr_leading_pictures_are_local_to_the_description() {
    let config = configuration(SPS, PPS, 4).unwrap();
    let key = pack(&[IDR], 4).unwrap();
    let dependent = pack(&[DELTA], 4).unwrap();
    let make = |indices: &[u32], order: [usize; 4]| {
        let mut w = writer();
        for (i, rank) in order.into_iter().enumerate() {
            let idr = i % 2 == 0;
            w.push_sample_at(if idr { &key } else { &dependent }, 10, idr, rank)
                .unwrap();
        }
        w.finish_with_descriptions(
            SequenceDescriptions {
                configs: &[SequenceConfig::Avc(&config); 2],
                indices,
            },
            None,
            None,
        )
    };
    let switches = &[1, 1, 2, 2];
    let data = make(switches, [1, 0, 3, 2]).unwrap();
    let track = AvcTrack::parse(&data).unwrap();
    assert_eq!(track.idr_restart(3), Ok(2));
    assert_eq!(track.output_index(2), Some(3));
    assert_eq!(track.output_index(3), Some(2));
    let DecoderRun::Avc(run) = MixedTrack::parse(&data).unwrap().decoder_run(3).unwrap() else {
        panic!()
    };
    assert_eq!(run.idr_restart(1), Ok(0));
    let offset = track.samples()[2].bytes.as_ptr().addr() - data.as_ptr().addr();
    let mut wrong = data.clone();
    wrong[offset + 4] = 0x41;
    assert!(AvcTrack::parse(&wrong).is_err());
    assert!(MixedTrack::parse(&wrong).is_err());
    for invalid in [make(switches, [0, 2, 3, 1]), make(&[1; 4], [0, 1, 3, 2])] {
        assert!(matches!(
            invalid,
            Err(ItemError::Invalid(
                "reordering across AVC/VVC random access point"
            ))
        ));
    }
}
