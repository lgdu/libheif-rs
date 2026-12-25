// SPDX-License-Identifier: LGPL-3.0-or-later
fn camera_case(args: &[String]) -> Result<(), Box<dyn std::error::Error>> {
    use heif_core::{CameraExtrinsics, CameraIntrinsics, GridTransform::*, ImageIndex};
    let path = &args[3];
    let mode = args[5].parse::<u8>()?;
    let large = args[6] == "32";
    let cam = CameraIntrinsics {
        focal_length_x: 0.75,
        focal_length_y: Some(1.25),
        principal_point_x: 0.5,
        principal_point_y: 0.375,
        skew: -0.125,
    };
    let pose = CameraExtrinsics {
        position: [Some(-1025), Some(0), Some(17)],
        quaternion_xyz: Some([
            0.25,
            -0.5,
            if large { 0.125 + 1. / 1048576. } else { 0.125 },
        ]),
        large_orientation: large,
        world_coordinate_system_id: Some(0xf0000042),
    };
    let mut ops = vec![];
    if mode >= 12 {
        ops.push(Crop {
            left: 6,
            top: 8,
            width: 48,
            height: 42,
        });
    }
    if mode % 4 != 0 {
        ops.push(Rotate(mode % 4));
    }
    if mode / 4 % 3 != 0 {
        ops.push(Mirror(mode / 4 % 3 - 1));
    }
    if mode >= 24 {
        ops.reverse();
    }
    if args[1] == "camera-write" {
        let mut bytes = vec![0; 6144];
        std::io::stdin().read_exact(&mut bytes)?;
        let frame = PlanarImage {
            width: 64,
            height: 64,
            format: Format::I420,
            source_color: heif_pixels::ENCODE_COLOR,
            bytes,
        };
        let src = codec::encode_planar(&frame, EncodeMode::Lossless)?;
        let file = if mode == 0 {
            let mut album = heif_core::ImageCollection::new(&[&src], 1)?;
            album.set_camera_intrinsics(1, Some(&cam))?;
            album.set_camera_extrinsics(1, Some(&pose))?;
            let file = album.write()?;
            let mut reopened = heif_core::ImageCollection::from_file(&file)?;
            assert_eq!(reopened.write()?, file);
            reopened.set_camera_extrinsics(1, None)?;
            assert!(
                ImageIndex::parse(&reopened.write()?)?
                    .camera_extrinsics(1)?
                    .is_none()
            );
            file
        } else {
            heif_core::mux_calibrated_image(&src, &cam, Some(&pose), &ops)?
        };
        std::fs::write(path, file)?;
        return Ok(());
    }
    let file = std::fs::read(path)?;
    let idx = ImageIndex::parse(&file)?;
    let id = idx.primary_id();
    let read = idx.camera_extrinsics(id)?.unwrap();
    assert_eq!(pose, read);
    assert_eq!(idx.camera_intrinsics(id)?, Some(cam));
    let model = idx.camera_projection(id)?.unwrap();
    assert_eq!(
        model.pixel_matrix(),
        cam.projection((64, 64), &ops)?.pixel_matrix()
    );
    let im = codec::decode_planar(&file)?;
    assert_eq!((im.width, im.height), model.display_size());
    let mut out = std::io::stdout().lock();
    for v in read
        .rotation_matrix()?
        .into_iter()
        .chain(model.pixel_matrix())
    {
        write!(out, "{v} ")?;
    }
    writeln!(out, "{} {}", im.width, im.height)?;
    let n = (im.width * im.height) as usize;
    out.write_all(&im.bytes[..n])?;
    for y in 0..im.height {
        for x in 0..im.width {
            let pixel = (f64::from(x), f64::from(y));
            let original = model.to_original(pixel);
            assert_eq!(model.to_display(original), pixel);
            let point = model.unproject(pixel, 2.)?;
            let world = read.camera_to_world(point, 1. / 1024.)?;
            let back = read.world_to_camera(world, 1. / 1024.)?;
            assert!(point.iter().zip(back).all(|(p, q)| (p - q).abs() < 1e-12));
            out.write_all(&[original.0 as u8, original.1 as u8])?;
            for v in world {
                out.write_all(&v.to_le_bytes())?;
            }
        }
    }
    Ok(())
}
