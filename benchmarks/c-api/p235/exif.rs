// SPDX-License-Identifier: LGPL-3.0-or-later
//! Change only IFD0 orientation in the same Exif item of a C-authored file.
use heif_core::{ImageIndex, RegionWriter};
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let bytes = std::fs::read("attached.bin")?;
    let before = ImageIndex::parse(&bytes)?;
    assert_eq!(before.exif_orientation(2)?, Some(6));
    let mut edit = RegionWriter::new(&bytes)?;
    assert!(edit.set_exif_orientation(2, 9).is_err());
    assert!(edit.set_exif_orientation(1, 1).is_err());
    edit.set_exif_orientation(2, 3)?;
    assert!(edit.set_exif_orientation(2, 5).is_err());
    let file = edit.write()?;
    let after = ImageIndex::parse(&file)?;
    assert_eq!(after.exif_orientation(2)?, Some(3));
    assert_eq!(after.primary()?.data, before.primary()?.data);
    assert!(before.references().eq(after.references()));
    std::fs::write("oriented.bin", file)?;
    Ok(())
}
