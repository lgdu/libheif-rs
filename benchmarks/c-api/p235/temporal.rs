// SPDX-License-Identifier: LGPL-3.0-or-later
use heif_avif::{DecodeError, decode_item_temporal_frame as decode};
use std::fs;
fn main() -> Result<(), Box<dyn std::error::Error>> {
    for config in 0..=1 {
        for (op, count) in [(0u8, 4usize), (1, 2)] {
            let file = fs::read(format!("temporal-{config}-{op}.avif"))?;
            assert!(heif_avif::decode_item_planar_at_operating_point(&file, 1, op, 1).is_err());
            assert!(decode(&file, 1, 1 - op, 0, 1, 4).is_err());
            assert!(matches!(
                decode(&file, 1, op, 0, 1, 3),
                Err(DecodeError::Limit)
            ));
            assert!(decode(&file, 1, op, count, 1, 5).is_err());
            for threads in [1, 4] {
                for i in (0..count).rev() {
                    let frame = decode(&file, 1, op, i, threads, 4)?;
                    assert_eq!(frame.frame_count, count);
                    assert_eq!(frame.temporal_id, if op == 1 { 0 } else { (i & 1) as u8 });
                    let reference = fs::read(format!("dav1d-{op}-{i}.yuv"))?;
                    assert_eq!(frame.image.bytes.len(), 64 * 64 * 3 / 2);
                    assert!(
                        frame.image.bytes == reference,
                        "mismatch {config} {op} {threads} {i}"
                    );
                    println!("{config},{op},{i},{threads},{}", frame.temporal_id);
                }
            }
        }
        let file = fs::read(format!("temporal-{config}-2.avif"))?;
        assert!(decode(&file, 1, 2, 0, 1, 4).is_err());
    }
    Ok(())
}
