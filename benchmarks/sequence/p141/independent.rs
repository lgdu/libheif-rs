// SPDX-License-Identifier: LGPL-3.0-or-later
//! Fragment one FFmpeg-authored track. Extract an unmodified init segment
//! plus exactly one moof/mdat pair per output, without timestamp rebasing.
use heif_core::{Boxes, SequenceMovie};
use std::{env, fs};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let file = fs::read("source.mp4")?;
    let movie = SequenceMovie::parse(&file)?;
    let [track] = movie.tracks() else {
        return Err("expected one track".into());
    };
    assert_eq!(track.handler, *b"vide");
    assert_eq!(movie.timescale, 1000);
    let target = env::args().nth(1).ok_or("missing target in ms")?.parse()?;
    let mut output = Vec::new();
    movie.write_sync_fragmented(target, &mut output)?;
    assert_eq!(movie.to_sync_fragmented(target)?, output);
    // Deliberately cut through dependent pictures, then recover the
    // exact original packet fields and verified cuts from those fragments.
    let provisional = movie.to_fragmented(125)?;
    let recut = SequenceMovie::parse(&provisional)?.to_sync_fragmented(target)?;
    assert_eq!(recut, output);
    fs::write("complete.mp4", &recut)?;
    let after = SequenceMovie::parse(&output)?;
    if env::args().nth(2).as_deref() == Some("export") {
        let opts = heif_core::PlayerExportOptions {
            handler: heif_core::VisualHandler::Video,
            allow_edits: true,
            ..Default::default()
        };
        let export = if &track.descriptions()[0].kind == b"hvc1" {
            after.heic_track(0)?.export_for_player(opts)?
        } else {
            after.avif_track(0)?.export_for_player(opts)?
        };
        fs::write("export.mp4", export.bytes)?;
    }
    let src = movie.samples(track.id)?;
    let dst = after.samples(track.id)?;
    assert_eq!(src.len(), dst.len());
    for (a, b) in src.iter().zip(&dst) {
        assert_eq!(a.bytes, b.bytes);
        assert_eq!((a.pts, a.dts, a.duration), (b.pts, b.dts, b.duration));
        assert_eq!(a.decode_duration, b.decode_duration);
        assert_eq!(a.is_sync, b.is_sync);
    }
    let visual = after.visual_track(track.id)?;
    let starts = after.sample_chunk_starts(track.id)?;
    let mut boxes = Boxes::new(&output);
    let mut init = None;
    for (i, &start) in starts.iter().enumerate() {
        let moof = loop {
            let b = boxes.next().ok_or("missing fragment")??;
            if &b.kind == b"moof" {
                break b.payload_offset - 8;
            }
            assert!(i == 0 && matches!(&b.kind, b"ftyp" | b"moov"));
        };
        let mdat = boxes.next().ok_or("missing media")??;
        assert_eq!(mdat.kind, *b"mdat");
        let end = mdat.payload_offset + mdat.payload.len();
        let header = &output[..*init.get_or_insert(moof)];
        fs::write(
            format!("unit-{i}.mp4"),
            [header, &output[moof..end]].concat(),
        )?;
        // Each cut has zero decode preroll, even after B-frame reordering.
        assert_eq!(visual.nearest_sync_sample(start), Some(start));
        assert_eq!(visual.output_index(start), Some(start));
        println!("{start}");
    }
    assert!(boxes.next().is_none());
    Ok(())
}
