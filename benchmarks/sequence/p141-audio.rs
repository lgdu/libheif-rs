// SPDX-License-Identifier: LGPL-3.0-or-later
//! Invoked by p141-audio.py in a temporary directory.
use heif_core::{AudioDescription, AudioSample, SequenceMovie, SequenceMuxer};
use std::fs;

fn write(codec: &str, mux: SequenceMuxer) {
    let flat = mux.finish().unwrap();
    fs::write(format!("write-{codec}.mp4"), &flat).unwrap();
    let movie = SequenceMovie::parse(&flat).unwrap();
    let fragmented = movie.to_fragmented(2400).unwrap();
    fs::write(format!("fragment-{codec}.mp4"), &fragmented).unwrap();

    // Reassemble through the same audio writer as a flat track. Packet
    // chunks, sample tables and edit headers must agree down to each byte.
    let movie = SequenceMovie::parse(&fragmented).unwrap();
    let mut copy = SequenceMuxer::metadata_only(movie.timescale).unwrap();
    copy.copy_audio_track(&movie, 1).unwrap();
    let reassembled = copy.finish().unwrap();
    assert_eq!(flat, reassembled);
}

fn main() {
    let mut mux = SequenceMuxer::metadata_only(48_000).unwrap();
    let pcm = fs::read("source.s16le").unwrap();
    let packets: Vec<_> = [0, 201, 412, 3009, 6200, 9600]
        .windows(2)
        .map(|w| AudioSample::new(&pcm[2 * w[0]..2 * w[1]], (w[1] - w[0]) as u32))
        .collect();
    let entry = AudioDescription::pcm_s16le(48_000, 1);
    mux.add_audio_track(48_000, &[entry], &packets).unwrap();
    write("pcm_s16le", mux);

    for codec in ["aac", "opus"] {
        let source = fs::read(format!("source-{codec}.mp4")).unwrap();
        let movie = SequenceMovie::parse(&source).unwrap();
        let track = &movie.tracks()[0];
        let entries = movie.audio_descriptions(track.id).unwrap();
        let edits = movie.audio_edits(track.id).unwrap();
        let packets: Vec<_> = movie
            .sample_iter(track.id)
            .unwrap()
            .map(AudioSample::from)
            .collect();
        let mut mux = SequenceMuxer::metadata_only(movie.timescale).unwrap();
        mux.add_audio_track_with_edits(track.timescale, &entries, &packets, &edits)
            .unwrap();
        write(codec, mux);

        let mut copy = SequenceMuxer::metadata_only(movie.timescale).unwrap();
        copy.copy_audio_track(&movie, track.id).unwrap();
        fs::write(format!("copy-{codec}.mp4"), copy.finish().unwrap()).unwrap();
    }
}
