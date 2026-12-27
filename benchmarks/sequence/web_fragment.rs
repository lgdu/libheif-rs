// SPDX-License-Identifier: LGPL-3.0-or-later
//! Produce fragmented HEIC inputs, including cuts between reordered packets.
use heif_core::SequenceMovie;
use std::{env, fs};

fn main() {
    let mut args = env::args_os().skip(1);
    let input = fs::read(args.next().unwrap()).unwrap();
    let movie = SequenceMovie::parse(&input).unwrap();
    let output = movie.to_fragmented(35).unwrap();
    let fragmented = SequenceMovie::parse(&output).unwrap();
    assert!(fragmented.is_fragmented());
    assert_eq!(fragmented.tracks().len(), 2);
    let (color, alpha) = fragmented.heic_display_tracks(1).unwrap();
    let alpha = alpha.unwrap();
    if color.samples().len() != alpha.samples().len() {
        assert!(movie.heic_track(1).is_err());
        assert!(fragmented.heic_track(1).is_err());
    }
    for track in [&color, &alpha] {
        assert!((0..track.samples().len()).any(|i| track.output_index(i) != Some(i)));
    }
    fs::write(args.next().unwrap(), output).unwrap();
}
