// SPDX-License-Identifier: LGPL-3.0-or-later
use heif_core::{ImageIndex, Region};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let bytes = std::fs::read(std::env::args_os().nth(1).unwrap())?;
    let index = ImageIndex::parse(&bytes)?;
    assert_eq!(index.region_item_ids(1).collect::<Vec<_>>(), [2, 3]);
    for id in [2, 3] {
        let item = index.region_item(id)?;
        let legacy = index.libheif_region_transform(1, item.reference_size)?;
        let origin = index.region_transform(1, item.reference_size)?;
        let center = index.region_pixel_center_transform(1, item.reference_size)?;
        assert_eq!(center.display_size(), origin.display_size());
        for region in item.regions {
            let Region::Point(p) = region else {
                unreachable!()
            };
            let (x, y) = p;
            let (a, b) = legacy.point(p);
            let (c, d) = origin.point(p);
            let (e, f) = center.point(p);
            println!("{id} {x} {y} {a} {b} {c} {d} {e} {f}");
        }
    }
    Ok(())
}
