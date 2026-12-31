// SPDX-License-Identifier: LGPL-3.0-or-later
//! Record the actual item-relative reads for Python to compare to both icef directories.
use heif_core::{ItemError, uncompressed::*};
use std::fs;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let (w, h) = (24u32, 18u32);
    let modes = [
        ("raw", None),
        ("deflate", Some((Compression::Deflate, Units::Tile))),
        ("zlib", Some((Compression::Zlib, Units::Tile))),
        ("brotli", Some((Compression::Brotli, Units::Tile))),
        ("rows", Some((Compression::Deflate, Units::Row))),
        ("whole", Some((Compression::Zlib, Units::Image))),
    ];
    for (i, (m, x)) in modes.iter().enumerate() {
        for (j, (a, y)) in modes.iter().enumerate() {
            let mut layout = Layout::rgb(8, false);
            layout.columns = 3;
            layout.rows = 2;
            let mut main = layout.blank(w, h)?;
            let depth = if (i + j) % 2 == 0 { 8 } else { 12 };
            let mut alpha = Layout::mono(depth);
            alpha.columns = 2;
            alpha.rows = 3;
            let mut mask = alpha.blank(w, h)?;
            for (c, p) in main.planes.iter_mut().enumerate() {
                for (k, v) in p.iter_mut().enumerate() {
                    *v = (13 * k + 37 * c + 5) as u8;
                }
            }
            let step = depth.div_ceil(8) as usize;
            for (k, p) in mask.planes[0].chunks_exact_mut(step).enumerate() {
                let v = ((3 + 37 * k) % (1 << depth)) as u16;
                p.copy_from_slice(&v.to_le_bytes()[..step]);
            }
            let prem = (i + j) % 3 == 0;
            if prem {
                let max = (1u32 << depth) - 1;
                for plane in &mut main.planes {
                    for (sample, opacity) in plane.iter_mut().zip(mask.planes[0].chunks_exact(step))
                    {
                        let alpha = if step == 1 {
                            u32::from(opacity[0])
                        } else {
                            u16::from_le_bytes([opacity[0], opacity[1]]).into()
                        };
                        *sample = ((u32::from(*sample) * alpha + max / 2) / max) as u8;
                    }
                }
            }
            let file = main.encode_with_alpha_storage(&mask, prem, [*x, *y])?;
            let name = format!("pair-{m}-{a}.heif");
            fs::write(&name, &file)?;
            let pair = AlphaReader::parse(&file)?;
            assert_eq!(pair.premultiplied(), prem);
            let items = pair.rasters();
            let whole = pair.decode()?;
            assert_eq!(whole.planes[..3], main.planes);
            assert_eq!(whole.planes[3], mask.planes[0]);
            for (left, top, width, height) in [
                (7, 5, 8, 6),
                (17, 11, 7, 7),
                (0, 0, 1, 1),
                (12, 9, 4, 3),
                (0, 0, 24, 18),
            ] {
                let plan = pair.region(left, top, width, height)?;
                let bound = plan.required_bytes();
                let mut ranges = Vec::new();
                plan.visit_ranges(|id, r| {
                    ranges.push((id, r));
                    Ok(())
                })?;
                assert_eq!(
                    plan.decode_with(bound - 1, |_, _| unreachable!()),
                    Err(ItemError::Limit)
                );
                let mut count = 0;
                for (failed, (id, r)) in ranges.iter().enumerate() {
                    if failed != 0
                        && failed + 1 != ranges.len()
                        && (*id == 1 || ranges[failed - 1].0 == *id)
                    {
                        continue;
                    }
                    let mut at = 0;
                    let result = plan.decode_with(bound, |item, span| {
                        if at == failed {
                            assert_eq!((item, &span), (*id, r));
                            return Err(ItemError::Truncated);
                        }
                        at += 1;
                        Ok(&items[item as usize - 1].data[span])
                    });
                    assert_eq!(result, Err(ItemError::Truncated));
                    count += 1;
                }
                let mut trace = Vec::new();
                let out = plan.decode_with(bound, |id, r| {
                    trace.push((id, r.clone()));
                    Ok(&items[id as usize - 1].data[r])
                })?;
                assert_eq!(trace, ranges);
                assert_eq!(out, plan.decode(bound)?);
                for (i, plane) in out.planes.iter().enumerate() {
                    let s = if i == 3 { step } else { 1 };
                    let expect = (top..top + height)
                        .flat_map(|y| {
                            let at = (y * w + left) as usize * s;
                            &whole.planes[i][at..at + width as usize * s]
                        })
                        .copied()
                        .collect::<Vec<_>>();
                    assert_eq!(plane, &expect);
                }
                print!("{m},{a},{depth},{left},{top},{width},{height},{bound},{count},");
                for (id, r) in ranges {
                    print!("{id}:{}:{} ", r.start, r.end);
                }
                println!();
            }
        }
    }
    Ok(())
}
