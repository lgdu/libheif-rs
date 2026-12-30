// SPDX-License-Identifier: LGPL-3.0-or-later
#[allow(dead_code)]
#[path = "../../heif-core/tests/sequence/fixture.rs"]
mod fixture;

use heif_core::{AvifTrack, HeicTrack, SequencePlays, SequenceTrackKind};
use heif_heic::{Format, SequenceDecoder};

// Self-generated 16x16 uniform planes, encoded with x265 at QP 1,
// bframes=0, scenecut=0, keyint=30, repeat-headers=0, info=0.
// Each set is one IDR followed by two predictive pictures. No sample
// downloads or encoder are needed to run these tests.

const COLOR_CONFIG: &[u8] = &[
    1, 1, 96, 0, 0, 0, 144, 0, 0, 0, 0, 0, 30, 240, 0, 252, 253, 248, 248, 0, 0, 15, 3, 160, 0, 1,
    0, 24, 64, 1, 12, 1, 255, 255, 1, 96, 0, 0, 3, 0, 144, 0, 0, 3, 0, 0, 3, 0, 30, 146, 128, 144,
    161, 0, 1, 0, 38, 66, 1, 1, 1, 96, 0, 0, 3, 0, 144, 0, 0, 3, 0, 0, 3, 0, 30, 160, 136, 69, 150,
    74, 171, 202, 230, 128, 128, 0, 0, 3, 0, 128, 0, 0, 3, 0, 132, 162, 0, 1, 0, 6, 68, 1, 193,
    113, 161, 18,
];
const COLOR: [&[u8]; 3] = [
    &[
        0, 0, 0, 12, 40, 1, 175, 6, 184, 146, 41, 107, 159, 238, 18, 238,
    ],
    &[
        0, 0, 0, 15, 2, 1, 208, 9, 126, 16, 198, 12, 240, 81, 70, 123, 249, 141, 30,
    ],
    &[
        0, 0, 0, 17, 2, 1, 208, 17, 255, 212, 67, 6, 12, 208, 81, 70, 123, 252, 51, 175, 128,
    ],
];
const TEN_CONFIG: &[u8] = &[
    1, 2, 32, 0, 0, 0, 144, 0, 0, 0, 0, 0, 30, 240, 0, 252, 253, 250, 250, 0, 0, 15, 3, 160, 0, 1,
    0, 24, 64, 1, 12, 1, 255, 255, 2, 32, 0, 0, 3, 0, 144, 0, 0, 3, 0, 0, 3, 0, 30, 146, 128, 144,
    161, 0, 1, 0, 39, 66, 1, 1, 2, 32, 0, 0, 3, 0, 144, 0, 0, 3, 0, 0, 3, 0, 30, 160, 136, 68, 217,
    100, 170, 188, 174, 104, 8, 0, 0, 3, 0, 8, 0, 0, 3, 0, 8, 64, 162, 0, 1, 0, 6, 68, 1, 193, 113,
    161, 18,
];
const TEN: [&[u8]; 3] = [
    &[
        0, 0, 0, 13, 40, 1, 175, 6, 184, 146, 41, 107, 159, 243, 139, 183, 128,
    ],
    &[
        0, 0, 0, 16, 2, 1, 208, 9, 126, 16, 198, 12, 240, 81, 70, 123, 252, 68, 147, 128,
    ],
    &[
        0, 0, 0, 17, 2, 1, 208, 17, 255, 212, 67, 6, 12, 208, 81, 70, 123, 251, 144, 167, 128,
    ],
];
const AUX_CONFIG: &[u8] = &[
    1, 4, 8, 0, 0, 0, 159, 200, 0, 0, 0, 0, 30, 240, 0, 252, 252, 248, 248, 0, 0, 15, 3, 160, 0, 1,
    0, 23, 64, 1, 12, 1, 255, 255, 4, 8, 0, 0, 3, 0, 159, 200, 0, 0, 3, 0, 0, 30, 146, 128, 144,
    161, 0, 1, 0, 37, 66, 1, 1, 4, 8, 0, 0, 3, 0, 159, 200, 0, 0, 3, 0, 0, 30, 194, 33, 22, 89, 42,
    175, 43, 155, 2, 0, 0, 3, 0, 2, 0, 0, 3, 0, 2, 16, 162, 0, 1, 0, 6, 68, 1, 193, 113, 161, 18,
];
const AUX: [&[u8]; 3] = [
    &[0, 0, 0, 11, 40, 1, 174, 13, 112, 190, 99, 63, 233, 73, 119],
    &[
        0, 0, 0, 15, 2, 1, 208, 9, 124, 32, 193, 158, 122, 174, 53, 249, 171, 29, 128,
    ],
    &[
        0, 0, 0, 16, 2, 1, 208, 17, 255, 168, 129, 131, 52, 122, 174, 53, 250, 162, 141, 128,
    ],
];

fn movie(packets: [&[u8]; 3], config: &[u8]) -> Vec<u8> {
    fixture::visual(packets, config, false, false, b"hvc1")
}

fn change(file: &mut [u8], old: &[u8; 4], new: &[u8; 4]) {
    let start = file.windows(4).position(|s| s == old).unwrap();
    file[start..start + 4].copy_from_slice(new);
}

#[test]
fn raw_samples_are_borrowed_and_separate_from_the_cover() {
    for wide in [false, true] {
        let file = fixture::visual(COLOR, COLOR_CONFIG, wide, false, b"hvc1");
        assert!(AvifTrack::parse(&file).is_err());
        assert!(heif_heic::decode_planar(&file).is_err());
        let t = HeicTrack::parse(&file).unwrap();
        assert_eq!((t.id, t.width, t.height), (2, 16, 16));
        assert_eq!(
            (t.movie_timescale, t.movie_duration, t.timescale, t.duration),
            (1000, 1000, 11, 11)
        );
        assert_eq!(t.kind, SequenceTrackKind::Picture);
        assert_eq!(t.hevc_config, COLOR_CONFIG);
        assert_eq!(t.nal_length_size, 4);
        assert_eq!(
            t.config_nals()
                .iter()
                .map(|nal| nal[0] >> 1)
                .collect::<Vec<_>>(),
            [32, 33, 34]
        );
        assert_eq!(t.samples().len(), 3);
        for (i, s) in t.samples().iter().enumerate() {
            assert!(file.as_ptr_range().contains(&s.bytes.as_ptr()));
            assert_eq!(s.bytes, COLOR[i]);
            assert_eq!(s.is_sync, i == 0);
            assert_eq!(t.nearest_sync_sample(i), Some(0));
            assert_eq!(t.sample_at_pts(s.pts), Some(i));
        }
        assert_eq!(t.frame_at_pts(11), None);
    }
}

#[test]
fn predictive_pictures_vfr_prefix_widths_and_terminal_drain() {
    for prefix in [1, 2, 4] {
        let mut config = COLOR_CONFIG.to_vec();
        config[21] = (config[21] & !3) | (prefix - 1);
        let packets = COLOR.map(|s| &s[4 - usize::from(prefix)..]);
        let file = movie(packets, &config);
        for threads in [1, 4] {
            let mut decoder = SequenceDecoder::with_threads(&file, threads).unwrap();
            assert_eq!((decoder.frame_count(), decoder.duration()), (3, 11));
            let mut frames = Vec::new();
            for (i, (pts, dt)) in [(0, 3), (3, 3), (6, 5)].into_iter().enumerate() {
                let f = decoder.next().unwrap().unwrap();
                assert_eq!((f.index, f.sample_index, f.play_index), (i, i, 0));
                assert_eq!((f.pts, f.duration), (pts, dt));
                assert!(f.alpha.is_none() && f.depth.is_none());
                frames.push(f.image);
            }
            assert!(decoder.next().is_none() && decoder.next().is_none());
            drop(decoder);
            for (image, value) in frames.iter().zip([60, 103, 180]) {
                assert_eq!(
                    (image.width, image.height, image.format),
                    (16, 16, Format::I420)
                );
                assert_eq!(image.bytes[..256], [value; 256]);
                assert_eq!(image.bytes[256..], [128; 128]);
            }
        }
    }
}

#[test]
fn preserves_ten_bit_words_and_synchronized_monochrome_auxiliaries() {
    let mut file = movie(TEN, TEN_CONFIG);
    let aux = movie(AUX, AUX_CONFIG);
    file = fixture::attach(file, 7, "urn:mpeg:hevc:2015:auxid:1", &aux);
    file = fixture::attach(file, 8, "urn:mpeg:hevc:2015:auxid:2", &aux);
    let dec = SequenceDecoder::new(&file).unwrap();
    assert_eq!(dec.track().alpha_track().unwrap().id, 7);
    assert_eq!(dec.track().depth_track().unwrap().id, 8);
    let frames = dec.collect::<Result<Vec<_>, _>>().unwrap();
    assert_eq!(frames.len(), 3);
    for (i, f) in frames.into_iter().enumerate() {
        assert_eq!(f.image.format, Format::I420p10);
        let luma = [131u16, 443, 712][i].to_le_bytes();
        assert_eq!(f.image.bytes[..512], luma.repeat(256));
        assert_eq!(f.image.bytes[512..], 512u16.to_le_bytes().repeat(128));
        for plane in [f.alpha.unwrap(), f.depth.unwrap()] {
            assert_eq!(plane.format, Format::I400);
            assert_eq!(plane.bytes, [[20, 70, 133][i]; 256]);
        }
    }
}

#[test]
fn edits_preroll_from_idr_clip_at_both_ends_and_restart_per_pass() {
    let file = movie(COLOR, COLOR_CONFIG);
    for wide in [false, true] {
        let edited = fixture::edits(file.clone(), &[(2, -1), (5, 4), (1, 0), (2, 8)], wide, 3);
        let dec = SequenceDecoder::with_playback(&edited, 1, 2).unwrap();
        assert_eq!(dec.track().plays, SequencePlays::Finite(3));
        assert_eq!((dec.duration(), dec.frame_count()), (10, 4));
        let frames = dec.collect::<Result<Vec<_>, _>>().unwrap();
        assert_eq!(frames.len(), 8);
        for (n, f) in frames.iter().enumerate() {
            let (sample, pts, dt) = [(1, 2, 2), (2, 4, 3), (0, 7, 1), (2, 8, 2)][n % 4];
            assert_eq!(
                (f.play_index as usize, f.index, f.sample_index),
                (n / 4, n % 4, sample)
            );
            assert_eq!((f.pts, f.duration), (pts + 10 * (n / 4) as u64, dt));
            assert_eq!(f.image.bytes[0], [60, 103, 180][sample]);
        }
    }
}

#[test]
fn hev1_video_rejects_partial_parameter_replacement() {
    let make = |packets, config: &[u8]| {
        let mut file = movie(packets, config);
        change(&mut file, b"hvc1", b"hev1");
        change(&mut file, b"pict", b"vide");
        file
    };
    let file = make(COLOR, COLOR_CONFIG);
    let mut decoder = SequenceDecoder::with_track(&file, 2, 1, 1).unwrap();
    for _ in 0..3 {
        decoder.next().unwrap().unwrap();
    }
    assert!(decoder.next().is_none());
    assert!(HeicTrack::parse_track(&make(COLOR, &COLOR_CONFIG[..23]), 2).is_err());
    let with_sps = [&[0, 0, 0, 3, 66, 1, 128][..], COLOR[1]].concat();
    assert!(
        HeicTrack::parse_track(&make([COLOR[0], &with_sps, COLOR[2]], COLOR_CONFIG), 2).is_err()
    );
}

#[test]
fn malformed_or_ambiguous_sample_entries_are_rejected() {
    let original = movie(COLOR, COLOR_CONFIG);
    for (from, to) in [
        (b"hvc1", b"hev1"),
        (b"hvcC", b"av1C"),
        (b"stss", b"ctts"),
        (b"pict", b"junk"),
    ] {
        let mut file = original.clone();
        change(&mut file, from, to);
        assert!(HeicTrack::parse(&file).is_err());
    }
    let mut file = original.clone();
    change(&mut file, b"msf1", b"mif1");
    assert!(HeicTrack::parse(&file).is_ok());
    change(&mut file, b"hevc", b"heic");
    assert!(HeicTrack::parse(&file).is_err());
    for (pos, value) in [
        (0, 0),
        (21, 2),
        (22, 2),
        (23, 0xA1),
        (26, 255),
        (28, 0),
        (29, 0),
    ] {
        let mut config = COLOR_CONFIG.to_vec();
        config[pos] = value;
        assert!(HeicTrack::parse(&movie(COLOR, &config)).is_err());
    }
    for n in 0..COLOR_CONFIG.len() {
        assert!(HeicTrack::parse(&movie(COLOR, &COLOR_CONFIG[..n])).is_err());
    }
    let mut config = COLOR_CONFIG.to_vec();
    config[17] |= 2;
    config[18] |= 2;
    assert!(SequenceDecoder::new(&movie(COLOR, &config)).is_err());
    assert!(SequenceDecoder::with_threads(&original, 0).is_err());
    assert!(SequenceDecoder::with_threads(&original, 65).is_err());
    assert!(SequenceDecoder::with_playback(&original, 1, 0).is_err());
}

#[test]
fn never_exposes_a_stale_picture_after_a_bad_access_unit() {
    let both = [COLOR[0], COLOR[1]].concat();
    let mut slice = COLOR[0].to_vec();
    slice[6] &= 0x7f;
    for bad in [
        COLOR[1],
        &COLOR[0][..8],
        &both,
        &slice,
        &[0, 0, 0, 3, 70, 1, 128],
        &[0, 0, 0, 3, 66, 1, 128],
        &[0, 0, 0, 3, 40, 9, 128],
    ] {
        let file = movie([bad, COLOR[1], COLOR[2]], COLOR_CONFIG);
        let mut dec = SequenceDecoder::new(&file).unwrap();
        assert!(dec.next().unwrap().is_err());
        assert!(dec.next().is_none());
    }
    let mut file = movie([COLOR[0], COLOR[1], &COLOR[2][..8]], COLOR_CONFIG);
    fixture::repeat(&mut file, 2000);
    let mut dec = SequenceDecoder::with_playback(&file, 1, 2).unwrap();
    let mut count = 0;
    while let Ok(frame) = dec.next().expect("must report the truncated sample") {
        assert_eq!(frame.index, count);
        count += 1;
    }
    assert!(count < 3);
    assert!(dec.next().is_none());
    // An edit ending at the second picture must not consume the bad third.
    let cut = fixture::edits(file, &[(6, 0)], false, 1);
    let frames = SequenceDecoder::new(&cut)
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    assert_eq!(frames.len(), 2);
    assert_eq!(frames[1].image.bytes[0], 103);
}

#[path = "sequence/reorder.rs"]
mod reorder;
#[path = "sequence/seek.rs"]
mod seek;

fn hev1_movie(packets: &[&[u8]], config: &[u8]) -> Vec<u8> {
    let mut writer =
        heif_core::SequenceWriter::with_optional_color(16, 16, 25, SequencePlays::Finite(1), None)
            .unwrap();
    for packet in packets {
        writer.push_sample(packet, 1, true).unwrap();
    }
    let mut file = writer
        .finish(heif_core::SequenceConfig::Heic(config), None)
        .unwrap();
    change(&mut file, b"hvc1", b"hev1");
    change(&mut file, b"pict", b"vide");
    file
}

fn with_sets(config: &[u8], packet: &[u8], width: usize) -> Vec<u8> {
    let mut out = Vec::new();
    for unit in heif_core::HevcEntry::parse(config).unwrap().config_nals() {
        out.extend_from_slice(&(unit.len() as u32).to_be_bytes()[4 - width..]);
        out.extend_from_slice(unit);
    }
    out.extend_from_slice(&packet[4 - width..]);
    out
}

#[test]
fn complete_hev1_sets_short_lengths_and_delimiters_round_trip() {
    use heif_core::{PlayerExportOptions, VisualHandler};
    for width in [1, 2, 4] {
        let mut config = COLOR_CONFIG.to_vec();
        config[21] = (config[21] & !3) | (width as u8 - 1);
        let aud = &[0, 0, 0, 3, 70, 1, 0x10][4 - width..];
        let packet = with_sets(&config, COLOR[0], width);
        let wrapped = [aud, packet.as_slice()].concat();
        let file = hev1_movie(&[&wrapped, &packet], &config);
        let track = HeicTrack::parse_track(&file, 0).unwrap();
        let opts = PlayerExportOptions {
            handler: VisualHandler::Video,
            ..Default::default()
        };
        assert!(track.export_for_player_in_band(Default::default()).is_err());
        let inline = track.export_for_player_in_band(opts).unwrap();
        let parsed = HeicTrack::parse_track(&inline.bytes, 0).unwrap();
        assert_eq!(parsed.samples()[0].bytes, wrapped);
        assert_eq!(parsed.samples()[1].bytes, packet);
        assert_eq!(inline.media_bytes, wrapped.len() + packet.len());
        let normal = parsed.export_for_player(Default::default()).unwrap();
        let flat = HeicTrack::parse(&normal.bytes).unwrap();
        assert_eq!(
            flat.samples()[0].bytes,
            [aud, &COLOR[0][4 - width..]].concat()
        );
        assert_eq!(flat.samples()[1].bytes, &COLOR[0][4 - width..]);
        for bytes in [&file, &inline.bytes, &normal.bytes] {
            let mut decoder = SequenceDecoder::with_track(bytes, 0, 1, 1).unwrap();
            for _ in 0..2 {
                assert_eq!(decoder.next().unwrap().unwrap().image.bytes[0], 60);
            }
            assert!(decoder.next().is_none());
        }
    }
}

#[test]
fn hev1_idr_without_repeated_sets_needs_the_previous_fragment() {
    use heif_core::{FragmentWindow, SequenceMovie};
    let mut level = COLOR_CONFIG.to_vec();
    // Raise general_level_idc in both parameter sets. No new IDs.
    for v in &mut level {
        if *v == 30 {
            *v = 60;
        }
    }
    let next = with_sets(&level, COLOR[0], 4);
    let back = with_sets(COLOR_CONFIG, COLOR[0], 4);
    let file = hev1_movie(&[COLOR[0], &next, COLOR[0], &back], COLOR_CONFIG);
    let m = SequenceMovie::parse(&file).unwrap();
    let track = m.heic_track(0).unwrap();
    assert_eq!(track.description_count(), 1);
    assert_eq!(track.description_range(2), Some(1..3));
    assert_eq!(
        track
            .sample_entry(2)
            .unwrap()
            .decoder_configuration()
            .unwrap()[12],
        60
    );
    assert_eq!(
        track
            .sample_entry(3)
            .unwrap()
            .decoder_configuration()
            .unwrap()[12],
        30
    );
    assert_eq!(track.samples()[1].bytes, next);
    let sync = m.to_sync_fragmented(1).unwrap();
    let mut safe = FragmentWindow::new(sync.len());
    let mut at = 0;
    for count in [1, 2, 1] {
        at += safe.push(&sync[at..]).unwrap();
        assert_eq!(safe.visual_group(0).unwrap().1.frame_count(), count);
        safe.discard_group().unwrap();
    }
    assert_eq!(at, sync.len());
    let raw = m.to_fragmented(1).unwrap();
    let mut window = FragmentWindow::new(raw.len());
    let mut at = window.push(&raw).unwrap();
    window.discard_group().unwrap();
    at += window.push(&raw[at..]).unwrap();
    let bookmark = window.visual_checkpoint(0).unwrap();
    window.discard_group().unwrap();
    let late = window.checkpoint().unwrap();
    window.push(&raw[at..]).unwrap();
    assert!(window.visual_group(0).is_err());
    window.restore(&late).unwrap();
    window.push(&raw[at..]).unwrap();
    assert!(window.visual_checkpoint(0).is_err());
    window
        .restore_visual(&bookmark, &mut std::io::Cursor::new(&raw))
        .unwrap();
    window.extend_group(&raw[at..]).unwrap();
    let (base, group) = window.visual_group(0).unwrap();
    assert_eq!((base, group.frame_count()), (1, 2));
}

#[test]
fn hev1_switch_requires_linked_sets_sync_idr_and_a_matching_format() {
    let key = with_sets(COLOR_CONFIG, COLOR[0], 4);
    let mut mismatch = key.clone();
    mismatch[6] ^= 0x10; // VPS id no longer matches the SPS.
    for packet in [
        mismatch,
        // The first IDR slice uses PPS 0. A subsequent non-first slice
        // using PPS 1 cannot share that parameter prefix.
        [key.as_slice(), &[0, 0, 0, 3, COLOR[0][4], 1, 0x10]].concat(),
        with_sets(TEN_CONFIG, TEN[0], 4),
        with_sets(COLOR_CONFIG, COLOR[1], 4),
        [COLOR[0], &key[..key.len() - COLOR[0].len()]].concat(),
    ] {
        let bad = hev1_movie(&[&packet], COLOR_CONFIG);
        assert!(HeicTrack::parse_track(&bad, 0).is_err());
    }
    // An otherwise complete change cannot be hidden inside a predicted run.
    let mut file = movie([COLOR[0], &key, COLOR[2]], COLOR_CONFIG);
    change(&mut file, b"hvc1", b"hev1");
    change(&mut file, b"pict", b"vide");
    assert!(HeicTrack::parse_track(&file, 2).is_err());
}

#[test]
fn refuse_to_export_unlinked_hvc1_as_an_independent_update() {
    use heif_core::{PlayerExportOptions, VisualHandler};
    let mut config = COLOR_CONFIG.to_vec();
    config[30] ^= 0x10; // mismatching VPS id
    let file = movie(COLOR, &config);
    if let Ok(track) = HeicTrack::parse_track(&file, 2) {
        assert!(
            track
                .export_for_player_in_band(PlayerExportOptions {
                    handler: VisualHandler::Video,
                    ..Default::default()
                })
                .is_err()
        );
    }
}
