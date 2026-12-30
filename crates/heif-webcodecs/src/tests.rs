// SPDX-License-Identifier: LGPL-3.0-or-later
use super::*;
use heif_core::{
    CttsVersion, Nclx, SequenceConfig, SequenceDescriptions, SequenceEdit, SequenceEditList,
    SequencePlays, SequenceWriter, SingleImage,
};

// Container fixtures only. Real slice payloads are tested by the browser suite.
const IDR: &[u8] = &[0, 0, 0, 3, 38, 1, 128];
const DELTA: &[u8] = &[0, 0, 0, 3, 2, 1, 128];

fn image() -> SingleImage<'static> {
    SingleImage::Heic {
        config: [
            1, 1, 0x60, 0, 0, 0, 0x90, 0, 0, 0, 0, 0, 120, 240, 0, 252, 253, 248, 248, 0, 0, 15, 3,
        ],
        parameters: [&[64, 1, 128], &[66, 1, 128], &[68, 1, 128]],
        nals: &[&[38, 1, 128]],
        padded_size: (48, 36),
    }
}

fn record() -> Vec<u8> {
    let file = image().mux(48, 36).unwrap();
    PrimaryItem::parse(&file)
        .unwrap()
        .hevc_config
        .unwrap()
        .to_vec()
}

fn writer(scale: u32) -> SequenceWriter {
    let color = Nclx {
        primaries: 1,
        transfer: 13,
        matrix: 6,
        full_range: true,
    };
    SequenceWriter::new(48, 36, scale, SequencePlays::Finite(2), color).unwrap()
}

#[test]
fn primary_borrows_the_configuration_and_access_unit() {
    let file = image().mux(47, 35).unwrap();
    let p = plan(&file, false).unwrap();
    let s = &p.segments[0];
    assert_eq!(s.codec, "hvc1.1.6.L120.90");
    assert_eq!(s.description, record());
    let canonical = prepared_plan(&file, false).unwrap();
    assert!(matches!(canonical.segments[0].description,Cow::Borrowed(h) if h==s.description));
    assert_eq!((s.width, s.height, s.crop), (48, 36, Some((47, 35))));
    let c = &s.chunks[0];
    assert!(matches!(&c.data, Cow::Borrowed(bytes) if *bytes == IDR));
    assert_eq!((c.key, c.timestamp, c.duration), (true, 0, 0));
    assert!(plan(&file, true).is_err());
}

#[test]
fn require_a_still_brand_even_when_the_payload_looks_like_hevc() {
    let mut file = image().mux(48, 36).unwrap();
    let end = u32::from_be_bytes(file[..4].try_into().unwrap()) as usize;
    file[8..end].fill(0);
    assert!(matches!(plan(&file, false), Err(Unsupported("HEIC brand"))));
}

#[test]
fn codec_string_uses_profile_space_and_preserves_interior_zeroes() {
    let mut h = record();
    h[1] = 0xa2;
    h[2..6].copy_from_slice(&[0x20, 0, 0, 1]);
    h[6..12].copy_from_slice(&[0x90, 0, 4, 0, 0, 0]);
    assert_eq!(codec(&h), "hvc1.B2.80000004.H120.90.00.04");
    h[6..12].fill(0);
    assert_eq!(codec(&h), "hvc1.B2.80000004.H120");
    h[21] = 2;
    assert!(HevcEntry::parse(&h).is_err());
    h[21] = 3;
    h[22] = 2;
    assert!(HevcEntry::parse(&h[..h.len() - 8]).is_err());
}

#[test]
fn refuse_non_square_pixels_shifted_and_fractional_crops() {
    let stretched = image().with_pixel_aspect_ratio(2, 1).mux(48, 36).unwrap();
    assert!(plan(&stretched, false).is_err());
    let mut file = image().mux(46, 34).unwrap();
    let start = file.windows(4).position(|b| b == b"clap").unwrap() + 4;
    file[start + 16..start + 20].fill(0);
    assert!(plan(&file, false).is_err());
    // An origin at +1/2 pixel would round to column zero in grid_crop.
    file[start + 16..start + 20].fill(255);
    assert!(plan(&file, false).is_err());
}

#[test]
fn one_complete_single_layer_picture_per_sample() {
    let config = record();
    let entry = HevcEntry::parse(&config).unwrap();
    assert!(
        entry
            .is_irap(&[IDR, &[0, 0, 0, 3, 38, 1, 0]].concat())
            .unwrap()
    );
    assert!(!entry.is_irap(DELTA).unwrap());
    for bad in [
        vec![],
        IDR[..6].to_vec(),
        [IDR, IDR].concat(),
        vec![0, 0, 0, 3, 38, 1, 0],   // continuation without first slice
        vec![0, 0, 0, 3, 38, 9, 128], // another layer
        vec![0, 0, 0, 3, 38, 0, 128], // zero temporal_id_plus1
        [IDR, &[0, 0, 0, 3, 2, 1, 0]].concat(), // inconsistent slice kind
        [&[0, 0, 0, 3, 64, 1, 128], IDR].concat(), // in-band VPS
    ] {
        assert!(entry.is_irap(&bad).is_err());
    }
    for size in [1, 2, 4] {
        let mut config = record();
        config[21] = size - 1;
        let e = HevcEntry::parse(&config).unwrap();
        assert!(e.is_irap(&IDR[4 - usize::from(size)..]).unwrap());
    }
}

#[test]
fn one_pass_keeps_b_pictures_in_decode_order_with_vfr_display_times() {
    for version in [CttsVersion::V0, CttsVersion::V1] {
        let mut w = writer(12_288);
        w.set_ctts_version(version);
        w.push_sample_at(IDR, 1024, true, 0).unwrap();
        w.push_sample_at(DELTA, 2048, false, 2).unwrap();
        w.push_sample_at(DELTA, 1024, false, 1).unwrap();
        let file = w.finish(SequenceConfig::Heic(&record()), None).unwrap();
        let p = plan(&file, true).unwrap();
        let times: Vec<_> = p.segments[0]
            .chunks
            .iter()
            .map(|c| (c.key, c.timestamp, c.duration))
            .collect();
        assert_eq!(
            times,
            [
                (true, 0, 83_333),
                (false, 166_667, 166_666),
                (false, 83_333, 83_334)
            ]
        );
    }
}

#[test]
fn description_switch_requires_real_random_access_even_if_stss_claims_sync() {
    let make = |middle: &[u8]| {
        let mut w = writer(1000);
        for bytes in [IDR, middle, IDR] {
            w.push_sample(bytes, 20, true).unwrap();
        }
        let h = record();
        w.finish_with_descriptions(
            SequenceDescriptions {
                configs: &[
                    SequenceConfig::Heic(&h),
                    SequenceConfig::HeicSized(&h, 24, 18),
                ],
                indices: &[1, 2, 1],
            },
            None,
            None,
        )
        .unwrap()
    };
    let file = make(IDR);
    let p = plan(&file, true).unwrap();
    let sizes: Vec<_> = p
        .segments
        .iter()
        .map(|s| (s.width, s.height, s.chunks[0].timestamp))
        .collect();
    assert_eq!(sizes, [(48, 36, 0), (24, 18, 20_000), (48, 36, 40_000)]);
    assert!(plan(&make(DELTA), true).is_err());
    assert!(matches!(
        HeicTrack::parse_with_limits(
            &file,
            SequenceLimits {
                max_sequence_frames: 2,
                ..LIMITS
            }
        ),
        Err(Limit)
    ));
}

#[test]
fn do_not_discard_auxiliary_or_decode_only_samples() {
    let mut w = writer(1000);
    w.push_sample(IDR, 10, true).unwrap();
    w.push_alpha(IDR, true).unwrap();
    let mut mono = record();
    mono[16] &= !3;
    let file = w
        .finish(
            SequenceConfig::Heic(&record()),
            Some(SequenceConfig::Heic(&mono)),
        )
        .unwrap();
    assert!(matches!(
        plan(&file, true),
        Err(Unsupported("HEVC auxiliary track"))
    ));
    let mut w = writer(1000);
    w.push_non_output_sample(IDR, 10, true).unwrap();
    w.push_sample(DELTA, 10, false).unwrap();
    let file = w.finish(SequenceConfig::Heic(&record()), None).unwrap();
    assert!(matches!(
        plan(&file, true),
        Err(Unsupported("HEVC edits or decode-only samples"))
    ));
}

#[test]
fn unsupported_timelines_do_not_silently_become_plain_playback() {
    let mut w = writer(1000);
    w.push_sample(IDR, 20, true).unwrap();
    w.push_sample(IDR, 20, true).unwrap();
    let reverse = SequenceEdit::reverse(40, 40, 65536).unwrap();
    w.set_edits(SequenceEditList::new(1000, &[reverse], None).unwrap());
    let file = w.finish(SequenceConfig::Heic(&record()), None).unwrap();
    assert!(matches!(
        plan(&file, true),
        Err(Unsupported("HEVC edit list"))
    ));
    let mut w = writer(3_000_000);
    w.push_sample(IDR, 1, true).unwrap();
    let file = w.finish(SequenceConfig::Heic(&record()), None).unwrap();
    assert!(matches!(
        plan(&file, true),
        Err(Unsupported("sub-microsecond HEVC frame"))
    ));
    assert_eq!(micros(u64::MAX, 1), Err(Limit));
}

#[test]
#[ignore = "requires HEIC_WASM and Node.js"]
fn wasm_bridge() {
    // Exercise the same byte offsets and 64-bit timestamps as the browser.
    // No actual codec is needed for the synthetic slices.
    let still = image().mux(47, 35).unwrap();
    let mut w = writer(1);
    w.push_sample(IDR, 5_000, true).unwrap();
    w.push_sample(DELTA, 1, false).unwrap();
    let movie = w.finish(SequenceConfig::Heic(&record()), None).unwrap();
    let status = std::process::Command::new("node")
        .args([
            "--input-type=module",
            "--eval",
            r#"
            import assert from 'node:assert/strict';
            import { readFileSync } from 'node:fs';
            import { createHeicReader } from './webcodecs.mjs';
            const reader = await createHeicReader(readFileSync(process.env.HEIC_WASM));
            const input = i => Uint8Array.from(JSON.parse(process.argv[i]));
            const [s] = reader.demux(input(1));
            const [m] = reader.demux(input(2), { movie: true });
            assert.deepEqual(s.crop, { width: 47, height: 35 });
            assert.equal(s.config.codec, 'hvc1.1.6.L120.90');
            assert.deepEqual(s.config.description, input(3));
            assert.deepEqual(s.chunks[0].data, input(4));
            assert.deepEqual(m.chunks[1].data, input(5));
            assert.deepEqual(m.chunks.map(c => [c.type,c.timestamp,c.duration]),
                [['key',0,5000000000], ['delta',5000000000,1000000]]);
        "#,
        ])
        .args([still.as_slice(), &movie, &record(), IDR, DELTA].map(|b| format!("{b:?}")))
        .status()
        .unwrap();
    assert!(status.success());
}

#[test]
fn prepared_hev1_updates_borrow_slices_and_reconstruct_their_record() {
    use heif_core::{PlayerExportOptions, VisualHandler};
    // The SPS and IDR header from the self-generated 16x16 P10 test sequence.
    let sps: &[u8] = &[
        66, 1, 1, 1, 96, 0, 0, 3, 0, 144, 0, 0, 3, 0, 0, 3, 0, 30, 160, 136, 69, 150, 74, 171, 202,
        230, 128, 128, 0, 0, 3, 0, 128, 0, 0, 3, 0, 132,
    ];
    let mut h = record()[..23].to_vec();
    h[12] = 30;
    for nal in [&[64, 1, 12][..], sps, &[68, 1, 193]] {
        h.extend([0x80 | (nal[0] >> 1), 0, 1, 0, nal.len() as u8]);
        h.extend(nal);
    }
    let key = &[0, 0, 0, 3, 40, 1, 175];
    let mut w =
        SequenceWriter::with_optional_color(16, 16, 25, SequencePlays::Finite(1), None).unwrap();
    w.push_sample(key, 1, true).unwrap();
    w.push_sample(DELTA, 1, false).unwrap();
    let file = w.finish(SequenceConfig::Heic(&h), None).unwrap();
    let track = HeicTrack::parse(&file).unwrap();
    let out = track
        .export_for_player_in_band(PlayerExportOptions {
            handler: VisualHandler::Video,
            ..Default::default()
        })
        .unwrap();
    assert!(matches!(plan(&out.bytes, true), Err(Unsupported(_))));
    let p = prepared_plan(&out.bytes, true).unwrap();
    let seg = &p.segments[0];
    assert!(matches!(&seg.description,Cow::Owned(v) if *v==h));
    assert!(matches!(seg.chunks[0].data,Cow::Borrowed(b) if b==key));
    assert_eq!(&*seg.chunks[1].data, DELTA);
    assert_eq!(seg.chunks[1].timestamp, 40000);
}
