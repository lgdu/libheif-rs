// SPDX-License-Identifier: LGPL-3.0-or-later
//! Container tests use minimal syntax prefixes only. Native workers exercise
//! full pictures. The SPS scanner and picture counts follow libheif 1.23.7
//! tests/vvc_sps.cc and tests/coded_picture_count.cc.
/*
  libheif VVC SPS parsing unit tests

  MIT License

  Copyright (c) 2026 Dirk Farin <dirk.farin@gmail.com>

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
    CttsVersion, DecoderRun, FileType, HevcEntry, ItemError, MixedTrack, Nclx, PrimaryItem,
    SequenceCodec, SequenceConfig, SequenceDecodeBudget, SequenceDescriptions, SequencePlays,
    SequenceWriter, SingleImage, VvcEntry, VvcTrack, avc,
    vvc::{self, Sps, configuration, pack},
};

// Parameter-set headers from a 64×64 8-bit uvg266 encode. Two sublayers,
// one subprofile, and several emulation prevention bytes.
const SPS: &[u8] = &[
    0, 0x79, 0, 0x2b, 2, 0x69, 0, 0, 3, 1, 0, 0, 3, 0, 0, 3, 0, 0x82, 4, 0x13, 0x88, 2, 4, 0x6d,
    0x82, 0x13, 0x62, 0x88, 0x54, 0x30, 0x40, 6, 0x81, 4, 0, 0x10, 0, 0, 3, 0, 0x10, 0, 0, 3, 1,
    0x91, 0x88,
];
const PPS: &[u8] = &[0, 0x81, 0, 0, 0x41, 2, 8, 0x98, 9, 0x26, 0x20];
const IDR: &[u8] = &[0, 0x41, 0xc0];
const CRA: &[u8] = &[0, 0x49, 0xc0];
const DELTA: &[u8] = &[0, 1, 0x80];
const COLOR: Nclx = Nclx {
    primaries: 1,
    transfer: 13,
    matrix: 6,
    full_range: true,
};

fn stream(nals: &[&[u8]]) -> Vec<u8> {
    let mut out = Vec::new();
    for nal in nals {
        out.extend((nal.len() as u32).to_be_bytes());
        out.extend_from_slice(nal);
    }
    out
}

#[test]
fn vvc_sps_scan_every_parameter_set() {
    // Upstream's two SPS fixtures have no profile-tier-level. The second
    // declares a UVLC width with 21 leading zeros.
    let valid = &[0, 0x79, 0, 8, 0, 0x82, 12, 0x48];
    let bad = &[0, 0x79, 0, 8, 0, 0, 1];
    assert_eq!(vvc::max_coded_size(&stream(&[valid]), 4).unwrap(), (64, 48));
    assert!(matches!(
        vvc::max_coded_size(&stream(&[valid, bad]), 4),
        Err(ItemError::Invalid(_))
    ));
    // Also pass the malformed width in escaped form to the bit reader.
    let escaped = &[0, 0x79, 0, 8, 0, 0, 3, 1];
    assert!(Sps::parse(escaped).is_err());
    let pps = &[0, 0x81, 0, 0, 0x41, 6, 0x20];
    let cfg = configuration(&[valid, pps], 4).unwrap();
    assert_eq!(cfg[4] & 1, 0);
    assert_eq!(VvcEntry::parse(&cfg).unwrap().dimensions(), (64, 48));
}

#[test]
fn coded_picture_count_distinguishes_slices_from_pictures() {
    let hevc = stream(&[&[0x28, 1, 0x80], &[0x28, 1, 0], &[0x28, 1, 0x80]]);
    let avc = stream(&[&[0x65, 0x80], &[0x65, 0x40], &[0x65, 0x80]]);
    let vvc = stream(&[&[0, 0x99, 0], &[0, 0x39, 0], &[0, 0x39, 0x80]]);
    assert_eq!(HevcEntry::picture_count(&hevc, 4).unwrap(), 2);
    assert_eq!(avc::picture_count(&avc, 4).unwrap(), 2);
    assert_eq!(vvc::picture_count(&vvc, 4).unwrap(), 2);
    assert!(HevcEntry::picture_count(&stream(&[&[0x28, 1]]), 4).is_err());
    assert!(vvc::picture_count(&stream(&[&[0, 0x39]]), 4).is_err());
}

#[test]
fn crop_units_and_coded_pixel_budget() {
    // 64×64, conformance window [0, 1, 1, 2], 10 bits.
    for (c, size) in [(0, (63, 61)), (1, (62, 58)), (2, (62, 61)), (3, (63, 61))] {
        let mut cropped = [0, 0x79, 0, 0, 0, 0x82, 4, 0x1d, 0x26, 0x60];
        cropped[3] = (c << 3) | 2;
        let info = Sps::parse(&cropped).unwrap();
        assert_eq!((info.visible, info.coded, info.depth), (size, (64, 64), 10));
    }
    assert!(Sps::parse(&[0, 0x79, 0, 8, 0, 0x82, 4, 0x1c, 0x10, 0xe6]).is_err());
    assert!(matches!(
        Sps::parse(&[0, 0x79, 0, 8, 0, 0, 0x80, 2, 0, 8, 0, 0x48]),
        Err(ItemError::Limit)
    ));
}

#[test]
fn full_box_and_parameter_arrays() {
    let cfg = configuration(&[SPS, PPS], 4).unwrap();
    assert_eq!(
        &cfg[..13],
        &[0, 0, 0, 0, 0xff, 0, 0x21, 31, 1, 2, 0x69, 0, 0]
    );
    let e = VvcEntry::parse(&cfg).unwrap();
    assert_eq!(e.config_nals(), &[SPS, PPS]);
    assert_eq!(e.coded_dimensions(), (64, 64));
    assert_eq!((e.bit_depth(), e.chroma()), (8, 1));
    for n in 0..cfg.len() {
        assert!(VvcEntry::parse(&cfg[..n]).is_err());
    }
    for (i, val) in [
        (0, 1),
        (3, 1),
        (4, 0xfd),
        (6, 0x20),
        (7, 0x5f),
        (8, 0),
        (12, 1),
        (19, 0x10),
        (25, 0x90),
    ] {
        let mut malformed = cfg.clone();
        malformed[i] = val;
        assert!(VvcEntry::parse(&malformed).is_err(), "field {i}");
    }
    assert!(configuration(&[SPS], 4).is_err());
    assert!(configuration(&[SPS, PPS, PPS], 4).is_err());
    let mut bad_pps = PPS.to_vec();
    bad_pps[3] = 0x40; // missing SPS ID 1
    assert!(configuration(&[SPS, &bad_pps], 4).is_err());
    let mut bad_sps = SPS.to_vec();
    bad_sps[2] = 1;
    assert!(configuration(&[&bad_sps, PPS], 4).is_err());
    let with_vps = configuration(&[&[0, 0x71, 0x10], &bad_sps, PPS], 4).unwrap();
    assert_eq!(VvcEntry::parse(&with_vps).unwrap().config_nals().len(), 3);
    let dci = &[0, 0x69, 0x80];
    let opi = &[0, 0x61, 0x80];
    let more = configuration(&[opi, dci, SPS, PPS], 4).unwrap();
    assert_eq!(
        VvcEntry::parse(&more).unwrap().config_nals(),
        &[&opi[..], &dci[..], SPS, PPS]
    );
}

#[test]
fn constraint_bytes_and_sublayer_levels_survive_repacking() {
    // Two sublayers. The SPS signals general_constraints_info with eight
    // additional bits and a separate level for the lower sublayer.
    let sps = [
        0, 0x79, 0, 0x2b, 2, 0x69, 0x20, 0, 0, 3, 0, 0, 3, 0, 0, 3, 0, 0, 3, 2, 0, 0, 0x80, 0x30,
        0, 0, 0x82, 4, 0x13, 0x88, 2, 4, 0x6d,
    ];
    let config = configuration(&[&sps, PPS], 4).unwrap();
    assert_eq!(config[8], 12);
    assert_eq!(&config[11..23], &[0x20, 0, 0, 0, 0, 0, 0, 0, 0, 2, 0, 0]);
    assert_eq!(&config[23..26], &[0x80, 0x30, 0]);
    assert_eq!(VvcEntry::parse(&config).unwrap().dimensions(), (64, 64));
    let mut truncated = sps;
    truncated[19] = 0x3f;
    assert!(Sps::parse(&truncated).is_err());
}

#[test]
fn framed_access_units_and_annex_b() {
    for size in [1, 2, 4] {
        let cfg = configuration(&[SPS, PPS], size).unwrap();
        let e = VvcEntry::parse(&cfg).unwrap();
        let bytes = pack(&[IDR], size).unwrap();
        let start = &[0, 0, 0, 1][..];
        assert_eq!(
            e.annex_b(&bytes, true).unwrap(),
            [start, SPS, start, PPS, start, IDR].concat()
        );
        assert_eq!(e.annex_b(&bytes, false).unwrap(), [start, IDR].concat());
        for n in 0..bytes.len() {
            assert!(e.annex_b(&bytes[..n], true).is_err());
        }
        assert!(e.is_idr(&bytes).unwrap());
        let clean = pack(&[CRA], size).unwrap();
        assert!(e.is_irap(&clean).unwrap());
        assert!(!e.is_idr(&clean).unwrap());
        assert!(!e.is_irap(&pack(&[DELTA], size).unwrap()).unwrap());
        let ph = &[0, 0x99, 0x80][..];
        let slice = &[0, 0x39, 0x40][..];
        let multi = pack(&[ph, slice, slice], size).unwrap();
        assert!(e.is_idr(&multi).unwrap());
        for bad in [
            vec![SPS, IDR],
            vec![PPS, IDR],
            vec![ph],
            vec![slice],
            vec![ph, IDR],
            vec![IDR, IDR],
            vec![IDR, slice],
            vec![&[0, 0x40, 0x80][..]],
            vec![&[0, 0x41, 0x80, 0, 0, 1][..]],
        ] {
            assert!(pack(&bad, size).is_err());
        }
        let mut invalid = pack(&[IDR], size).unwrap();
        invalid[size + 1] = 0x79;
        assert!(e.annex_b(&invalid, false).is_err());
    }
    assert!(configuration(&[SPS, PPS], 3).is_err());
    assert!(pack(&[IDR], 3).is_err());
    assert!(pack(&[&[0x41; 256]], 1).is_err());
}

#[test]
fn vvic_item_and_odd_clap() {
    let config = configuration(&[SPS, PPS], 4).unwrap();
    let packet = pack(&[CRA], 4).unwrap();
    let image = || SingleImage::Vvc {
        config: &config,
        packet: &packet,
    };
    let file = image().mux_vvc(64, 64, COLOR).unwrap();
    assert_eq!(FileType::parse(&file).unwrap().major_brand, *b"vvic");
    let item = PrimaryItem::parse(&file).unwrap();
    assert_eq!(item.kind, *b"vvc1");
    assert_eq!(item.vvc_config, Some(config.as_slice()));
    assert_eq!(item.pixel_depths, Some(&[8u8; 3][..]));
    assert_eq!(item.color, Some(COLOR));
    assert_eq!(item.data.as_ref(), packet);
    let padded = image().mux_vvc_cropped(63, 47, COLOR).unwrap();
    let item = PrimaryItem::parse(&padded).unwrap();
    assert_eq!(
        heif_core::grid_crop(64, 64, item.clean_aperture.unwrap()).unwrap(),
        (0, 0, 63, 47)
    );
    assert!(image().mux_vvc(63, 47, COLOR).is_err());
    assert!(image().mux_vvc_cropped(65, 47, COLOR).is_err());
    assert!(
        SingleImage::Vvc {
            config: &config,
            packet: &pack(&[DELTA], 4).unwrap()
        }
        .mux(64, 64)
        .is_err()
    );
}

fn writer() -> SequenceWriter {
    SequenceWriter::new(64, 64, 1000, SequencePlays::Finite(2), COLOR).unwrap()
}

#[test]
fn reordered_track_vfr_and_sync_fallback() {
    let config = configuration(&[SPS, PPS], 4).unwrap();
    let key = pack(&[CRA], 4).unwrap();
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
        let mut data = w.finish(SequenceConfig::Vvc(&config), None).unwrap();
        assert_eq!(FileType::parse(&data).unwrap().major_brand, *b"vvis");
        let track = VvcTrack::parse(&data).unwrap();
        assert_eq!(track.plays, SequencePlays::Finite(2));
        assert_eq!(track.duration, 150);
        for (i, slot) in [0, 3, 1, 2, 4].into_iter().enumerate() {
            let sample = &track.samples()[i];
            assert_eq!(sample.duration, 10 * (slot as u32 + 1));
            assert_eq!(sample.pts, (slot * (slot + 1) * 5) as u64);
            assert_eq!(track.sample_at_pts(sample.pts), Some(i));
            assert_eq!(track.irap_restart(i).unwrap(), if i == 4 { 4 } else { 0 });
        }
        let offset = track.samples()[4].bytes.as_ptr().addr() - data.as_ptr().addr();
        data[offset + 5] = 1;
        let false_sync = VvcTrack::parse_track(&data, 0).unwrap();
        assert_eq!(false_sync.nearest_sync_sample(4), Some(4));
        assert_eq!(false_sync.irap_restart(4).unwrap(), 0);
    }
    let mut w = writer();
    w.push_sample(&dependent, 1, true).unwrap();
    assert!(w.finish(SequenceConfig::Vvc(&config), None).is_err());
}

#[test]
fn irap_with_leading_radl_restarts_only_at_description_boundary() {
    let config = configuration(&[SPS, PPS], 4).unwrap();
    let idr_w_radl = &[0, 0x39, 0xc0];
    let key = pack(&[idr_w_radl], 4).unwrap();
    let radl = pack(&[&[0, 0x11, 0x80]], 4).unwrap();
    let mut w = writer();
    for i in [2, 0, 1, 5, 3, 4, 8, 6, 7] {
        let sync = i % 3 == 2;
        w.push_sample_at(if sync { &key } else { &radl }, 100, sync, i)
            .unwrap();
    }
    let file = w
        .finish_with_descriptions(
            SequenceDescriptions {
                configs: &[SequenceConfig::Vvc(&config); 2],
                indices: &[1, 1, 1, 1, 1, 1, 2, 2, 2],
            },
            None,
            None,
        )
        .unwrap();
    let t = VvcTrack::parse(&file).unwrap();
    assert_eq!(t.output_index(0), Some(2));
    assert_eq!(t.irap_restart(2).unwrap(), 0);
    assert_eq!(t.irap_restart(5).unwrap(), 0);
    assert_eq!(t.output_index(6), Some(8));
    assert_eq!(t.irap_restart(8).unwrap(), 6);
}

#[test]
fn switch_prefix_width_between_idr_samples() {
    let mut w = writer();
    let a = configuration(&[SPS, PPS], 1).unwrap();
    let b = configuration(&[SPS, PPS], 4).unwrap();
    w.push_sample(&pack(&[IDR], 1).unwrap(), 30, true).unwrap();
    w.push_sample(&pack(&[IDR], 4).unwrap(), 40, true).unwrap();
    let file = w
        .finish_with_descriptions(
            SequenceDescriptions {
                configs: &[SequenceConfig::Vvc(&a), SequenceConfig::Vvc(&b)],
                indices: &[1, 2],
            },
            None,
            None,
        )
        .unwrap();
    let track = VvcTrack::parse(&file).unwrap();
    assert_eq!(track.irap_restart(1).unwrap(), 1);
    let mixed = MixedTrack::parse(&file).unwrap();
    for (i, n) in [1, 4].into_iter().enumerate() {
        let DecoderRun::Vvc(run) = mixed.decoder_run(i).unwrap() else {
            panic!()
        };
        assert_eq!(run.nal_length_size, n);
        assert_eq!(run.samples().len(), 1);
    }
}

#[test]
fn vvc_work_debt_allows_decoder_lookahead() {
    let mut budget = SequenceDecodeBudget::default();
    for _ in 0..64 {
        budget.submit(SequenceCodec::Vvc).unwrap();
    }
    budget.submit(SequenceCodec::Avc).unwrap();
    budget.received(SequenceCodec::Vvc);
    budget.submit(SequenceCodec::Vvc).unwrap();
    budget.submit(SequenceCodec::Vvc).unwrap();
    assert!(budget.submit(SequenceCodec::Vvc).is_err());
}
