// SPDX-License-Identifier: LGPL-3.0-or-later
//! Test stsd changes at an IDR and between complementary fields. Two
//! distinct indices intentionally carry identical avcC bytes to isolate
//! description-boundary handling from codec/parameter changes.
use super::*;
use heif_core::{ItemError, SequenceMovie};

pub(super) fn run(packets: &[Coded], config: &[u8], inline: bool, w: u16, h: u16) -> Result<()> {
    let n = packets.len();
    let configs = [SequenceConfig::Avc(config), SequenceConfig::Avc(config)];
    let new = || -> Result<SequenceWriter> {
        let mut wr = SequenceWriter::with_optional_color(w, h, 50, SequencePlays::Finite(1), None)?;
        wr.set_avc_in_band(inline);
        Ok(wr)
    };
    let finish = |wr: SequenceWriter, indices: &[u32]| {
        wr.finish_with_handler(
            VisualHandler::Video,
            SequenceDescriptions {
                configs: &configs,
                indices,
            },
            None,
            None,
        )
    };
    let mut pairs = 0;
    for (at, second) in packets.iter().enumerate() {
        if second.field != Some(Field::Bottom) {
            continue;
        }
        assert!(at > 0 && packets[at - 1].field == Some(Field::Top));
        pairs += 1;
        // Even a sync-table flag cannot turn a second field into a fresh
        // independent picture. The writer must reject before emitting bytes.
        for marked in [false, true] {
            let mut wr = new()?;
            let mut indices = Vec::new();
            for (i, c) in packets.iter().enumerate() {
                wr.push_sample_at(&c.bytes, c.duration, c.sync || (marked && i == at), c.rank)?;
                indices.push(if i < at { 1 } else { 2 });
            }
            let reason = if marked {
                "AVC field description switch"
            } else {
                "sample description index or switch"
            };
            assert!(matches!(finish(wr,&indices),Err(ItemError::Invalid(s)) if s==reason));
        }
    }
    assert!(pairs > 0 && packets[0].sync);
    let mut indices = Vec::new();
    let mut wr = new()?;
    for pass in 0..2 {
        for c in packets {
            wr.push_sample_at(&c.bytes, c.duration, c.sync, pass * n + c.rank)?;
            indices.push(1 + pass as u32);
        }
    }
    let flat = finish(wr, &indices)?;
    let fragmented = SequenceMovie::parse(&flat)?.to_fragmented(5)?;
    // Split P23 output is two loops, independently checked against the raw
    // FFmpeg reconstruction. These files contain two physical runs, no loop.
    let raw = read("split.raw")?;
    let period = packets.iter().map(|c| u64::from(c.duration)).sum::<u64>();
    let mut display = vec![0; n];
    for (i, c) in packets.iter().enumerate() {
        display[c.rank] = i;
    }
    let mut seeks = 0;
    for (storage, file) in [("flat", flat), ("fragments", fragmented)] {
        write(format!("fields-{storage}.mp4"), &file)?;
        let mut dec = SequenceDecoder::with_backend(&file, 1, 1, Ffmpeg)?;
        let mut offset = 0;
        let mut selected = vec![];
        for i in 0..2 * n {
            let f = dec.next().ok_or("short field sequence")??;
            let c = &packets[display[i % n]];
            assert_eq!(
                (f.pts, f.duration),
                (period * ((i / n) as u64) + c.pts, c.duration)
            );
            assert_eq!(dec.last_field(), c.field);
            let end = offset + f.image.bytes.len();
            assert!(f.image.bytes == raw[offset..end]);
            if i.abs_diff(n) <= 2 || i + 1 == 2 * n || i == 0 {
                selected.push((i, f.pts, offset..end));
            }
            offset = end;
        }
        assert_eq!(offset, raw.len());
        assert!(dec.next().is_none());
        for (i, pts, range) in selected.into_iter().rev() {
            assert!(dec.seek_timestamp(pts)?.image.bytes == raw[range.clone()]);
            assert!(dec.seek_frame(i as u64)?.image.bytes == raw[range]);
            seeks += 2;
        }
    }
    println!("{pairs} {n} {seeks}");
    Ok(())
}
