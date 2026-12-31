// SPDX-License-Identifier: LGPL-3.0-or-later
//! Visit each node independently of its parents and verify display clipping.
use heif_core::{ImageIndex, ItemError, RegionWriter};
use std::{env, fs};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args = env::args().collect::<Vec<_>>();
    let data = fs::read("base.bin")?;
    let index = ImageIndex::parse(&data)?;
    let case = args[2].as_str();
    if case == "mixed" {
        assert_eq!(
            index.grid().unwrap_err(),
            ItemError::Unsupported("mixed grid alpha association")
        );
        return Ok(());
    }
    if case == "join" {
        let donor = index.resolve(1)?;
        let mut writer = RegionWriter::new(&data)?;
        for y in 0..2 {
            for x in 0..2 {
                assert_eq!(
                    writer.replace_tile(6, &[(0, y), (x, 0)], &donor),
                    Err(ItemError::Unsupported("shared tile path"))
                );
            }
        }
        let output = writer.write()?;
        let saved = ImageIndex::parse(&output)?;
        assert!(index.references().eq(saved.references()));
        for id in 1..=2 {
            assert_eq!(index.resolve(id)?.data, saved.resolve(id)?.data);
        }
    }
    macro_rules! paths {
        ($codec:ident) => {{
            let graph = $codec::DerivedDecoder::new(&data, true)?;
            let full = graph.decode_planar()?;
            let four = graph.decode_planar_with_threads(4)?;
            assert_eq!(
                (full.width, full.height, full.format, full.source_color),
                (four.width, four.height, four.format, four.source_color)
            );
            assert!(full.bytes == four.bytes);
            for i in index.items() {
                let p = graph.decode_item_planar(i.id)?;
                fs::write(format!("decoded-{}.yuv", i.id), p.bytes)?;
            }
            if case == "join" || case == "tiles" || case == "clip" {
                for k in 0..=1 {
                    let (x, y) = if case == "join" { (0, k) } else { (k, 0) };
                    let raw = graph.decode_tile_planar(x, y)?;
                    fs::write(format!("full-{k}.yuv"), &raw.bytes)?;
                    let p = graph.decode_visible_tile_planar(x, y)?;
                    assert_eq!(p.format, full.format);
                    println!("{},{}", p.width, p.height);
                    fs::write(format!("visible-{k}.yuv"), p.bytes)?;
                }
            }
        }};
    }
    match args[1].as_str() {
        "avif" => paths!(heif_avif),
        "heic" => paths!(heif_heic),
        _ => unreachable!(),
    }
    Ok(())
}
