// SPDX-License-Identifier: LGPL-3.0-or-later
use heif_avif::{DecodeError, decode_item_temporal_frame as decode};
use heif_core::av1::temporal_units;
use std::fs;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let raw = fs::read("joint.obu")?;
    for op in 0..4u8 {
        let sid = u8::from(op < 2);
        let count = if op % 2 == 0 { 4 } else { 2 };
        let units = temporal_units(&raw, op, 8)?;
        assert_eq!(units.len(), count);
        assert_eq!(units[0].bytes.start, 0);
        for (i, unit) in units.iter().enumerate() {
            assert_eq!(unit.spatial_mask, if sid == 1 { 3 } else { 1 });
            assert!(raw[unit.bytes.clone()].starts_with(&[18, 0]));
            if op % 2 == 0 {
                assert_eq!(
                    unit.bytes.end,
                    units.get(i + 1).map_or(raw.len(), |u| u.bytes.start)
                );
            }
        }
        for config in 0..2 {
            let file = fs::read(format!("joint-{config}-{op}.avif"))?;
            assert!(matches!(
                decode(&file, 1, op, 0, 1, 7),
                Err(DecodeError::Limit)
            ));
            assert!(decode(&file, 1, op, count, 1, 8).is_err());
            assert!(decode(&file, 1, op ^ 1, 0, 1, 8).is_err());
            for threads in [1, 4] {
                for i in (0..count).rev() {
                    let decoded = decode(&file, 1, op, i, threads, 8)?;
                    assert_eq!(decoded.frame_count, count);
                    assert_eq!(decoded.spatial_id, sid);
                    assert_eq!(
                        decoded.temporal_id,
                        if op & 1 == 1 { 0 } else { i as u8 % 2 }
                    );
                    let packet = if sid == 1 { i * 2 + 1 } else { i };
                    let reference = fs::read(format!("joint-{op}-{packet}.yuv"))?;
                    assert!(decoded.image.bytes == reference, "point {op} picture {i}");
                    println!(
                        "{config},{op},{i},{threads},{sid},{},{packet}",
                        decoded.temporal_id
                    );
                }
            }
        }
    }
    Ok(())
}
