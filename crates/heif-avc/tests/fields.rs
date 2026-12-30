// SPDX-License-Identifier: LGPL-3.0-or-later
//! Hand-coded 16x32 interlaced AVC. Each field has exactly one I_PCM
//! macroblock, so expected Y/Cb/Cr bytes do not depend on an encoder.
#![cfg(feature = "ffmpeg")]

use heif_avc::{AvcEntry, DecoderBackend::Ffmpeg, Field, FieldOrder, SequenceDecoder};
use heif_core::{
    SequenceConfig, SequenceEdit, SequenceEditList, SequencePlays, SequenceWriter, SingleImage,
    avc::{configuration, pack},
};
use heif_pixels::ENCODE_COLOR;

fn bits(s: &str) -> Vec<u8> {
    let mut v = Vec::new();
    for chunk in s.as_bytes().chunks(8) {
        v.push(
            chunk
                .iter()
                .enumerate()
                .fold(0, |v, (i, &c)| v | ((c - b'0') << (7 - i))),
        );
    }
    v
}
fn raster(bottom: bool) -> Vec<u8> {
    let d = if bottom { 103 } else { 0 };
    [vec![12 + d; 256], vec![45 + d; 64], vec![102 + d; 64]].concat()
}
fn sample(first: bool, bottom: bool, num: u8, size: usize) -> Vec<u8> {
    // first_mb=0, I, PPS 0. Explicit frame_num, field_pic_flag and parity.
    let mut header = format!("10111{num:04b}1{}", u8::from(bottom));
    // idr_pic_id, POC, reference marking, zero QP delta.
    header.push_str(if first { "10000001" } else { "000101" });
    // mb_type 25 + zero alignment for the PCM block.
    header.push_str("000011010");
    let mut nal = vec![if first { 0x65 } else { 0x41 }];
    nal.extend(bits(&header));
    nal.extend(raster(bottom));
    nal.push(0x80);
    pack(&[&nal], size).unwrap()
}

fn config(size: usize) -> Vec<u8> {
    let mut sps = vec![0x67, 77, 0, 30];
    // SPS 0, 4-bit frame_num and POC, two references. One map unit
    // in each dimension. No MBAFF, cropping or VUI.
    sps.extend(bits("1111011011001001"));
    let mut pps = vec![0x68];
    pps.extend(bits("11001110001110001"));
    configuration(&sps, &pps, size).unwrap()
}

fn movie(
    config: &[u8],
    packets: &[(&[u8], bool)],
    edit: Option<usize>,
) -> Result<Vec<u8>, heif_core::ItemError> {
    let mut w = SequenceWriter::new(16, 32, 50, SequencePlays::Finite(2), ENCODE_COLOR)?;
    for &(v, key) in packets {
        w.push_sample(v, 1, key)?;
    }
    if let Some(start) = edit {
        w.set_edits(SequenceEditList::new(
            50,
            &[SequenceEdit {
                media_time: Some(start as u64),
                duration: 1,
                rate: 1 << 16,
            }],
            None,
        )?);
    }
    w.finish(SequenceConfig::Avc(config), None)
}

fn woven() -> Vec<u8> {
    let mut out = Vec::new();
    let (a, b) = (raster(false), raster(true));
    for (range, stride) in [(0..256, 16), (256..320, 8), (320..384, 8)] {
        for (t, b) in a[range.clone()].chunks(stride).zip(b[range].chunks(stride)) {
            out.extend(t);
            out.extend(b);
        }
    }
    out
}

#[test]
fn split_fields_reuse_a_surface_across_seeks_edits_and_play_boundaries() {
    for size in [2, 4] {
        for bottom in [false, true] {
            let cfg = config(size);
            let a = sample(true, bottom, 0, size);
            let b = sample(false, !bottom, 0, size);
            let packets = [(&a[..], true), (&b[..], false)];
            let expected = if bottom {
                FieldOrder::BottomFirst
            } else {
                FieldOrder::TopFirst
            };
            for edit in [None, Some(0), Some(1)] {
                let file = movie(&cfg, &packets, edit).unwrap();
                let mut d = SequenceDecoder::with_backend(&file, 2, 2, Ffmpeg).unwrap();
                assert_eq!(d.last_field(), None);
                let n = if edit.is_none() { 2 } else { 1 };
                for i in 0..n * 2 {
                    let f = d.next().unwrap().unwrap();
                    let index = edit.unwrap_or(i % n);
                    let second = bottom ^ (index == 1);
                    assert_eq!(f.pts, i as u64);
                    assert_eq!((f.sample_index, f.duration), (index, 1));
                    assert_eq!((f.image.width, f.image.height), (16, 16));
                    assert_eq!(d.last_field_order(), Some(expected));
                    assert_eq!(
                        d.last_field(),
                        Some(if second { Field::Bottom } else { Field::Top })
                    );
                    assert_eq!(f.image.bytes, raster(second));
                }
                assert!(d.next().is_none());
                for i in (0..n * 2).rev() {
                    let f = d.seek_timestamp(i as u64).unwrap();
                    assert_eq!(f.image.bytes, raster(bottom ^ (edit.unwrap_or(i % n) == 1)));
                    assert_eq!(d.seek_frame(i as u64).unwrap().image.bytes, f.image.bytes);
                }
            }
        }
    }
}

#[test]
fn self_contained_field_pair_is_a_single_picture() {
    let cfg = config(4);
    for bottom in [true, false] {
        let pair = [sample(true, bottom, 0, 4), sample(false, !bottom, 0, 4)].concat();
        let entry = AvcEntry::parse(&cfg).unwrap();
        assert!(entry.picture(&pair).unwrap().is_pair());
        let file = SingleImage::Avc {
            config: &cfg,
            packet: &pair,
        }
        .mux_avc(16, 32, ENCODE_COLOR)
        .unwrap();
        let (image, order) = heif_avc::decode_with_field_order(&file, Ffmpeg).unwrap();
        assert_eq!(image.bytes, woven());
        assert_eq!(
            order,
            if bottom {
                FieldOrder::BottomFirst
            } else {
                FieldOrder::TopFirst
            }
        );
        let file = movie(&cfg, &[(&pair, true)], None).unwrap();
        let mut d = SequenceDecoder::new(&file).unwrap();
        assert_eq!(d.next().unwrap().unwrap().image.bytes, woven());
        assert_eq!(d.last_field(), None);
    }
}

#[test]
fn no_orphan_same_parity_foreign_frame_or_second_sync() {
    let cfg = config(4);
    let a = sample(true, false, 0, 4);
    let b = sample(false, true, 0, 4);
    let entry = AvcEntry::parse(&cfg).unwrap();
    assert!(movie(&cfg, &[(&a, true)], None).is_err());
    assert!(movie(&cfg, &[(&a, true), (&b, true)], None).is_err());
    assert!(entry.is_idr(&a).is_err());
    for bad in [
        sample(false, false, 0, 4),
        sample(false, true, 1, 4),
        sample(true, true, 0, 4),
    ] {
        assert!(entry.picture(&[a.clone(), bad.clone()].concat()).is_err());
        assert!(movie(&cfg, &[(&a, true), (&bad, false)], None).is_err());
        let mut broken = movie(&cfg, &[(&a, true), (&b, false)], None).unwrap();
        assert_eq!(bad.len(), b.len());
        let off = broken.windows(b.len()).position(|s| s == b).unwrap();
        broken[off..off + b.len()].copy_from_slice(&bad);
        assert!(SequenceDecoder::new(&broken).is_err());
    }
}

#[test]
fn avc3_seek_requires_the_initial_description_or_a_complete_pps_prefix() {
    use heif_core::{AvcTrack, SequenceDescriptions, SequenceMovie, VisualHandler};
    let cfg = config(4);
    let stored = AvcEntry::parse(&cfg).unwrap();
    let inline = AvcEntry::parse_in_band(&cfg).unwrap();
    let unit = |n: &[u8]| [(n.len() as u32).to_be_bytes().as_slice(), n].concat();
    let sps = unit(stored.config_nals()[0]);
    let pps = unit(stored.config_nals()[1]);
    let top = sample(true, false, 0, 4);
    let bottom = sample(false, true, 0, 4);
    let refresh = [sps.clone(), pps.clone(), top.clone()].concat();
    assert!(stored.picture(&refresh).is_err());
    assert!(inline.picture(&refresh).unwrap().can_restart(false));
    let dependent = inline.picture(&top).unwrap();
    assert!(dependent.can_restart(true) && !dependent.can_restart(false));
    assert!(
        inline
            .picture(&[top.clone(), pps.clone()].concat())
            .is_err()
    );
    let mut changed = sps;
    changed[7] ^= 1;
    for bad in [changed, unit(&[0x68, 0x50]), unit(&[0x68, 0xa0])] {
        assert!(inline.picture(&[bad, top.clone()].concat()).is_err());
    }
    let write = |suspicious: bool| {
        let mut w = SequenceWriter::new(16, 32, 50, SequencePlays::Finite(1), ENCODE_COLOR)?;
        w.set_avc_in_band(true);
        for (a, sync) in [(&top, true), (&top, suspicious), (&refresh, true)] {
            w.push_sample(a, 1, sync)?;
            w.push_sample(&bottom, 1, false)?;
        }
        w.finish_with_handler(
            VisualHandler::Video,
            SequenceDescriptions::single(&SequenceConfig::Avc(&cfg)),
            None,
            None,
        )
    };
    assert!(write(true).is_err());
    let mut file = write(false).unwrap();
    for movie in [
        &file,
        &SequenceMovie::parse(&file)
            .unwrap()
            .to_sync_fragmented(2)
            .unwrap(),
    ] {
        let t = AvcTrack::parse(movie).unwrap();
        assert!(t.sample_entry(0).unwrap().in_band());
        assert_eq!(t.idr_restart(5).unwrap(), 4);
        assert_eq!(t.idr_restart(3).unwrap(), 0);
        let mut d = SequenceDecoder::new(movie).unwrap();
        for i in [3, 4, 1, 2, 5, 0] {
            assert_eq!(d.seek_frame(i).unwrap().image.bytes, raster(i % 2 == 1));
        }
    }
    // A file from another writer mislabels the middle IDR as independent.
    let i = file.windows(4).position(|w| w == b"stss").unwrap();
    assert_eq!(&file[i + 16..i + 20], 5u32.to_be_bytes().as_slice());
    file[i + 19] = 3;
    let t = AvcTrack::parse(&file).unwrap();
    assert!(t.samples()[2].is_sync);
    assert_eq!(t.idr_restart(3).unwrap(), 0);
    assert_eq!(
        SequenceDecoder::new(&file)
            .unwrap()
            .seek_frame(3)
            .unwrap()
            .image
            .bytes,
        raster(true)
    );
}
