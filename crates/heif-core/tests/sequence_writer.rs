// SPDX-License-Identifier: LGPL-3.0-or-later
use heif_core::{AvifTrack, ItemError, Nclx, SequenceConfig, SequencePlays, SequenceWriter};

const COLOR: Nclx = Nclx {
    primaries: 1,
    transfer: 13,
    matrix: 6,
    full_range: true,
};
const AV1: SequenceConfig<'_> = SequenceConfig::Avif(&[0x81, 0, 12, 0]);
const MONO: SequenceConfig<'_> = SequenceConfig::Avif(&[0x81, 0, 28, 0]);

fn writer(plays: SequencePlays) -> SequenceWriter {
    SequenceWriter::new(48, 36, 1000, plays, COLOR).unwrap()
}

#[test]
fn interleaved_chunks_preserve_raw_sample_data_and_per_track_sync() {
    let mut w = writer(SequencePlays::Finite(2));
    // A delayed picture encoder may lag behind its coverage encoder.
    w.push_alpha(b"first mask", true).unwrap();
    w.push_alpha(b"second mask", true).unwrap();
    w.push_sample(b"first", 3, true).unwrap();
    w.push_sample(b"second", 3, false).unwrap();
    w.push_alpha(b"third mask", false).unwrap();
    w.push_sample(b"third", 5, true).unwrap();
    let file = w.finish(AV1, Some(MONO)).unwrap();
    let track = AvifTrack::parse(&file).unwrap();
    assert_eq!((track.width, track.height), (48, 36));
    assert_eq!((track.duration, track.movie_duration), (11, 22));
    assert_eq!(track.plays, SequencePlays::Finite(2));
    assert_eq!(track.color, Some(COLOR));
    assert_eq!(track.samples()[1].bytes, b"second");
    assert!(!track.samples()[1].is_sync);
    let alpha = track.alpha_track().unwrap();
    assert_eq!(alpha.samples()[1].bytes, b"second mask");
    assert!(alpha.samples()[1].is_sync);
    assert!(!alpha.samples()[2].is_sync);
    assert_eq!(track.frame_timing(2), alpha.frame_timing(2));
    assert_eq!(track.frame_timing(2).unwrap().pts, 6);
}

#[test]
fn duration_sentinels_and_long_edits_do_not_truncate() {
    let max = u32::MAX;
    for (dt, plays) in [
        (max, SequencePlays::Finite(1)),
        (max, SequencePlays::Finite(2)),
        (max, SequencePlays::Infinite),
        (1, SequencePlays::Finite(u64::from(max))),
        (3, SequencePlays::Finite(u64::from(max) + 2)),
    ] {
        let mut w = writer(plays);
        w.push_sample(b"a", dt, true).unwrap();
        let bytes = w.finish(AV1, None).unwrap();
        let track = AvifTrack::parse(&bytes).unwrap();
        assert_eq!(track.duration, u64::from(dt));
        assert_eq!(track.plays, plays);
    }
    for ticks in [1, 2] {
        let mut w = writer(SequencePlays::Finite(u64::MAX));
        w.push_sample(b"a", ticks, true).unwrap();
        assert_eq!(w.finish(AV1, None), Err(ItemError::Limit));
    }
}

#[test]
fn incomplete_or_inconsistent_tracks_cannot_be_published() {
    assert!(SequenceWriter::new(1, 1, 0, SequencePlays::Infinite, COLOR).is_err());
    let empty = || writer(SequencePlays::Finite(1));
    assert!(empty().finish(AV1, None).is_err());
    let ready = || {
        let mut w = empty();
        assert!(w.push_sample(&[], 1, true).is_err());
        assert!(w.push_sample(b"x", 0, true).is_err());
        assert!(w.push_sample(b"x", 1, false).is_err());
        assert!(w.push_alpha(b"x", false).is_err());
        w.push_sample(b"key", 1, true).unwrap();
        w
    };
    assert!(ready().finish(SequenceConfig::Heic(&[]), None).is_err());
    assert!(ready().finish(AV1, Some(MONO)).is_err());
    let with_alpha = || {
        let mut w = ready();
        w.push_alpha(b"mask", true).unwrap();
        w
    };
    assert!(with_alpha().finish(AV1, None).is_err());
    assert!(with_alpha().finish(AV1, Some(AV1)).is_err());
    assert!(
        with_alpha()
            .finish(AV1, Some(SequenceConfig::Heic(&[])))
            .is_err()
    );
    let mut w = with_alpha();
    w.push_sample(b"second", 2, false).unwrap();
    assert!(w.finish(AV1, Some(MONO)).is_err());
}
