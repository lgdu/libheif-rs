// SPDX-License-Identifier: LGPL-3.0-or-later
//! Use the original raster calibration for a metadata-only round trip,
//! or place an explicitly reoriented pair on the separately encoded pixels.
use heif_core::{AnnotationWriter, ImageIndex, ItemError};
use std::{env, fs};
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let a: Vec<_> = env::args().collect();
    let file = fs::read(&a[1])?;
    let idx = ImageIndex::parse(&file)?;
    let id = idx.primary_id();
    let t = idx.raster_transform(id)?;
    let cam = idx.camera_calibration(id)?;
    let k = idx.camera_projection(id)?.unwrap();
    assert_eq!(k.display_size(), (64, 64));
    let pose = idx.camera_extrinsics(id)?.unwrap();
    assert_eq!(pose.position, [Some(21), Some(-5), Some(-13)]);
    assert_eq!(pose.world_coordinate_system_id, Some(5));
    if a.len() == 2 {
        for n in k.pixel_matrix().into_iter().chain(pose.rotation_matrix()?) {
            print!("{n:.17} ");
        }
        println!();
        return Ok(());
    }
    assert!(matches!(cam.transformed(t), Err(ItemError::Unsupported(_))));
    let axes = cam.with_rotated_axes(t);
    let (destination, new) = if a[2] == "retain" {
        (file.clone(), cam)
    } else if a[2] == "reject" {
        assert!(matches!(axes, Err(ItemError::Unsupported(_))));
        return Ok(());
    } else {
        (fs::read(&a[2])?, axes?)
    };
    let cur = ImageIndex::parse(&destination)?;
    let target = cur.primary_id();
    let mut w = AnnotationWriter::new(&destination)?;
    w.set_camera_calibration(target, &new)?;
    let result = w.write()?;
    assert_eq!(ImageIndex::parse(&result)?.camera_calibration(target)?, new);
    fs::write(&a[3], result)?;
    Ok(())
}
