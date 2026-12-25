// SPDX-License-Identifier: LGPL-3.0-or-later
use heif_core::{
    AvifTrack, ImageIndex, Nclx, SequenceConfig, SequenceMovie, SequencePlays, SequenceTrackKind,
    SequenceWriter, SingleImage, mux_alpha,
};

const COLOR: [u8; 4] = [0x81, 0, 12, 0];
const MONO: [u8; 4] = [0x81, 0, 28, 0];

fn offset(file: &[u8], tag: &[u8], occurrence: usize) -> usize {
    file.windows(tag.len())
        .enumerate()
        .filter(|(_, s)| *s == tag)
        .nth(occurrence)
        .unwrap()
        .0
}

fn movie(depth: bool, alpha: bool) -> Vec<u8> {
    let rgb = SingleImage::Avif {
        config: COLOR,
        packet: b"image",
    }
    .mux(16, 16)
    .unwrap();
    let mask = SingleImage::Avif {
        config: MONO,
        packet: b"mask",
    }
    .mux_planar(16, 16, 8, 0)
    .unwrap();
    let cover = mux_alpha(&rgb, &mask, false).unwrap();
    let mut w = SequenceWriter::new(
        16,
        16,
        30,
        SequencePlays::Finite(1),
        Nclx {
            primaries: 1,
            transfer: 13,
            matrix: 6,
            full_range: true,
        },
    )
    .unwrap();
    w.set_cover(&cover).unwrap();
    for dt in [3, 5] {
        w.push_sample(b"image", dt, true).unwrap();
        if alpha {
            w.push_alpha(b"mask", true).unwrap();
        }
        if depth {
            w.push_depth(b"dist", true).unwrap();
        }
    }
    let mono = SequenceConfig::Avif(&MONO);
    w.finish_with_depth(
        SequenceConfig::Avif(&COLOR),
        alpha.then_some(mono),
        depth.then_some(mono),
    )
    .unwrap()
}

// The muxer writes the poster separately. Aliasing both stco offsets
// reproduces the shared first access units of older writers.
fn legacy(bind: [bool; 2], depth: bool) -> Vec<u8> {
    let mut file = movie(depth, true);
    let i = offset(&file, b"auxv", 0);
    file[i..i + 4].copy_from_slice(b"pict");
    let i = offset(&file, b"auxi\0", 0);
    file[i..i + 4].copy_from_slice(b"free");
    for (k, shared) in bind.into_iter().enumerate() {
        if shared {
            let item = ImageIndex::parse(&file)
                .unwrap()
                .resolve(k as u32 + 1)
                .unwrap();
            let pos = item.data.as_ptr() as usize - file.as_ptr() as usize;
            let i = offset(&file, b"stco", k) + 12;
            file[i..i + 4].copy_from_slice(&(pos as u32).to_be_bytes());
        }
    }
    file
}

#[test]
fn compatibility_is_explicit_and_preserves_the_original_handler() {
    let file = legacy([true, true], false);
    assert!(SequenceMovie::parse(&file).is_err());
    assert!(AvifTrack::parse(&file).is_err());
    assert!(AvifTrack::parse_track(&file, 1).is_err());
    let t = AvifTrack::parse_with_legacy_alpha(&file).unwrap();
    let a = t.alpha_track().unwrap();
    assert_eq!(a.handler, *b"pict");
    assert_eq!(a.kind, SequenceTrackKind::Alpha { master: t.id });
    assert!(t.depth_track().is_none());
    assert_eq!(a.samples()[1].bytes, b"mask");
    assert_eq!(a.frame_timing(1), t.frame_timing(1));
    // Reverse only the track IDs, keeping the two still item IDs unchanged.
    let mut renamed = file.clone();
    for (key, nth, shift, id) in [
        (b"tkhd", 0, 16, 2u32),
        (b"tkhd", 1, 16, 1),
        (b"auxl", 1, 4, 2),
    ] {
        let i = offset(&renamed, key, nth) + shift;
        renamed[i..i + 4].copy_from_slice(&id.to_be_bytes());
    }
    let x = AvifTrack::parse_with_legacy_alpha(&renamed).unwrap();
    assert_eq!((x.id, x.alpha_track().unwrap().id), (2, 1));

    let mut swapped = file.clone();
    let start = offset(&swapped, b"trak", 0) - 4;
    let mid = offset(&swapped, b"trak", 1) - 4;
    let end = mid + u32::from_be_bytes(swapped[mid..mid + 4].try_into().unwrap()) as usize;
    swapped[start..end].rotate_left(mid - start);
    let x = AvifTrack::parse_with_legacy_alpha(&swapped).unwrap();
    assert_eq!((x.id, x.alpha_track().unwrap().id), (t.id, a.id));
}

#[test]
fn identical_packets_elsewhere_do_not_bind_an_unrelated_poster() {
    for shares in [[false, false], [true, false], [false, true]] {
        let file = legacy(shares, false);
        assert!(
            AvifTrack::parse_with_legacy_alpha(&file).is_err(),
            "{shares:?}"
        );
    }
}

#[test]
fn explicit_depth_is_never_inferred_as_coverage() {
    for has_alpha in [false, true] {
        let file = movie(true, has_alpha);
        let t = AvifTrack::parse_with_legacy_alpha(&file).unwrap();
        assert_eq!(t.alpha_track().is_some(), has_alpha);
        assert_eq!(t.depth_track().unwrap().samples()[0].bytes, b"dist");
    }
    assert!(AvifTrack::parse_with_legacy_alpha(&legacy([true, true], true)).is_err());
    let mut file = legacy([true, true], false);
    let i = offset(&file, b"auxiliary:alpha", 0) + 10;
    file[i..i + 5].copy_from_slice(b"depth");
    assert_eq!(
        ImageIndex::parse(&file).unwrap().depth_image_id(1).unwrap(),
        Some(2)
    );
    assert!(AvifTrack::parse_with_legacy_alpha(&file).is_err());
}

#[test]
fn contradictory_or_incomplete_evidence_fails_closed() {
    let file = legacy([true, true], false);
    for (key, occurrence, shift, new) in [
        (*b"meta", 0, 0, *b"free"),
        (*b"auxC", 0, 0, *b"free"),
        (*b"auxC", 0, 8, *b"urn?"),
        (*b"auxl", 1, 4, 9u32.to_be_bytes()),
        (*b"auxl", 1, 4, 2u32.to_be_bytes()),
        (*b"stts", 1, 16, 4u32.to_be_bytes()),
        (*b"av1C", 3, 4, COLOR),
        (*b"av1C", 0, 4, [0x81, 1, 12, 0]),
        (*b"av1C", 1, 4, [0x81, 1, 28, 0]),
        (*b"free", 0, 0, *b"auxi"),
    ] {
        let mut bad = file.clone();
        let i = offset(&bad, &key, occurrence) + shift;
        bad[i..i + 4].copy_from_slice(&new);
        assert!(
            AvifTrack::parse_with_legacy_alpha(&bad).is_err(),
            "{key:?} {occurrence}"
        );
    }
}
