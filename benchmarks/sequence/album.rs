// SPDX-License-Identifier: LGPL-3.0-or-later
fn album(args: &[String], color: Format, mono: Format) -> Result<(), Box<dyn std::error::Error>> {
    use heif_core::{
        CameraIntrinsics, DepthCalibration, DepthRepresentation, DepthType, ImageCollection,
        ImageIndex, SequenceMovie, SequenceMuxer, VisualHandler,
    };
    fn calibration(k: u8) -> DepthCalibration {
        let mut info = DepthRepresentation::new(match k {
            0 => DepthType::UniformInverseZ,
            1 => DepthType::UniformDisparity,
            2 => DepthType::UniformZ,
            3 => DepthType::NonuniformDisparity,
            _ => unreachable!(),
        });
        if k % 2 == 0 {
            info.z_near = Some(0.5);
            info.z_far = Some(16.);
        } else {
            info.d_min = Some(-2.);
            info.d_max = Some(30.);
            info.disparity_reference_view = Some(7);
        }
        if k == 3 {
            info.nonlinear_model = vec![1, 3, 7];
        }
        DepthCalibration {
            representation: info,
            intrinsics: Some(CameraIntrinsics {
                focal_length_x: 0.75,
                focal_length_y: (k >= 2).then_some(1.25),
                principal_point_x: 0.5,
                principal_point_y: 0.375,
                skew: if k >= 2 { -0.125 } else { 0. },
            }),
        }
    }
    let path = &args[3];
    let primary = args[5].parse::<u32>()?;
    let kind = args[6].parse::<u8>()?;
    let depth = args[7] == "1";
    let threads = args[8].parse()?;
    let params = |j| calibration((kind + j) % 4);
    let images = [
        (64, color),
        (128, color),
        (64, color),
        (64, mono),
        (64, mono),
    ];
    if args[1] == "album-write" {
        assert!(depth);
        let mut input = std::io::stdin().lock();
        let read = |r: &mut dyn Read, width, format| -> std::io::Result<PlanarImage> {
            let mut bytes = vec![0; codec::PlanarInfo::required_bytes(width, 64, format).unwrap()];
            r.read_exact(&mut bytes)?;
            Ok(PlanarImage {
                width,
                height: 64,
                format,
                source_color: heif_pixels::ENCODE_COLOR,
                bytes,
            })
        };
        let mut files = Vec::new();
        for (w, fmt) in images {
            files.push(codec::encode_planar(
                &read(&mut input, w, fmt)?,
                EncodeMode::Lossless,
            )?);
        }
        let mut album = ImageCollection::new(
            &files.iter().map(Vec::as_slice).collect::<Vec<_>>(),
            primary,
        )?;
        for (master, id, j) in [(1, 4, 0), (3, 5, 1)] {
            let cal = params(j);
            album.set_depth(id, master)?;
            album.set_depth_representation(id, Some(&cal.representation))?;
            album.set_camera_intrinsics(id, cal.intrinsics.as_ref())?;
        }
        let still = album.write()?;
        assert_eq!(ImageCollection::from_file(&still)?.write()?, still);
        let mut e = SequenceEncoder::new(SequenceEncodingOptions {
            color: EncodeMode::Lossless,
            keyframe_interval: 3,
            threads,
            ..Default::default()
        })?;
        e.set_encoded_cover(&still)?;
        for _ in 0..6 {
            let mut dt = [0; 4];
            input.read_exact(&mut dt)?;
            let frame = read(&mut input, 64, color)?;
            let z = read(&mut input, 64, mono)?;
            e.push_frame_with_depth(&frame, None, Some(&z), u32::from_le_bytes(dt))?;
        }
        let mut mux = SequenceMuxer::new(1000)?;
        assert_eq!(e.finish_into(&mut mux, VisualHandler::Picture)?, 1);
        assert_eq!(mux.add_depth_calibration(2, &params(2))?, 3);
        std::fs::write(path, mux.finish()?)?;
        return Ok(());
    }
    let file = std::fs::read(path)?;
    let index = ImageIndex::parse(&file)?;
    assert_eq!(index.primary_id(), primary);
    assert_eq!(
        index.top_level_images().map(|i| i.id).collect::<Vec<_>>(),
        [1, 2, 3]
    );
    assert_eq!(index.depth_representation(2)?, None);
    let mut out = std::io::stdout().lock();
    let mut measurements = Vec::new();
    let mut measure =
        |im: &PlanarImage, cal: &DepthCalibration| -> Result<(), heif_core::ItemError> {
            let stereo = Some(heif_core::StereoCalibration {
                baseline: 0.125,
                focal_length: 48.,
                disparity_at_infinity: -4.,
            });
            for (x, y) in [(0, 0), (32, 24), (63, 63), (41, 6)] {
                let d = im.depth_distance_at(x, y, &cal.representation, stereo);
                if cal.representation.kind == DepthType::NonuniformDisparity {
                    assert!(matches!(d, Err(heif_core::ItemError::Unsupported(_))));
                    continue;
                }
                let z = d?;
                let range = cal
                    .intrinsics
                    .unwrap()
                    .range((64, 64), (x.into(), y.into()), z)?;
                measurements.extend_from_slice(&z.to_le_bytes());
                measurements.extend_from_slice(&range.to_le_bytes());
            }
            assert!(
                im.depth_distance_at(64, 0, &cal.representation, stereo)
                    .is_err()
            );
            Ok(())
        };
    for id in 1..=3 {
        let im = codec::decode_item_planar(&file, id)?;
        assert_eq!(
            (im.width, im.height, im.format),
            (images[id as usize - 1].0, 64, color)
        );
        assert!(index.camera_intrinsics(id)?.is_none());
        out.write_all(&im.bytes)?;
    }
    for (master, id, j) in [(1, 4, 0), (3, 5, 1)] {
        let cal = DepthCalibration {
            representation: index.depth_representation(master)?.unwrap(),
            intrinsics: index.camera_intrinsics(id)?,
        };
        assert_eq!(index.depth_image_id(master)?, Some(id));
        assert_eq!(cal, params(j));
        let im = codec::decode_depth(&file, master)?;
        assert_eq!((im.width, im.height, im.format), (64, 64, mono));
        measure(&im, &cal)?;
        out.write_all(&im.bytes)?;
    }
    let movie = SequenceMovie::parse(&file)?;
    let mut d = SequenceDecoder::with_playback(&file, threads, 1)?;
    assert_eq!(d.timescale(), 1000);
    assert_eq!(movie.tracks().len(), if depth { 3 } else { 1 });
    let timed = if depth {
        let id = d.track().depth_track().unwrap().id;
        movie.depth_calibration(id)?
    } else {
        None
    };
    assert_eq!(timed, depth.then(|| params(2)));
    let frames = d.by_ref().collect::<Result<Vec<_>, _>>()?;
    assert_eq!(frames.len(), 6);
    let mut c = d.into_cursor();
    let mut pts = 0;
    for (i, f) in frames.iter().enumerate() {
        assert_eq!((f.index, f.pts, f.depth.is_some()), (i, pts, depth));
        out.write_all(&f.duration.to_le_bytes())?;
        out.write_all(&f.image.bytes)?;
        if let Some(z) = &f.depth {
            measure(z, timed.as_ref().unwrap())?;
            out.write_all(&z.bytes)?;
        }
        pts += u64::from(f.duration);
        for g in [c.seek_frame(i as u64)?, c.seek_timestamp(pts - 1)?] {
            assert_eq!((g.index, g.pts, g.duration), (i, f.pts, f.duration));
            assert!(g.image.bytes == f.image.bytes);
            assert!(g.depth.as_ref().map(|a| &a.bytes) == f.depth.as_ref().map(|a| &a.bytes));
        }
    }
    if depth {
        out.write_all(movie.samples(3)?[0].bytes)?;
    }
    out.write_all(&measurements)?;
    Ok(())
}

fn public_depth(path: &str, animation: bool) -> Result<(), Box<dyn std::error::Error>> {
    let data = std::fs::read(path)?;
    let emit = |image: PlanarImage| -> std::io::Result<()> {
        let n = (image.width * image.height) as usize * image.format.bytes_per_sample();
        let mut out = std::io::stdout().lock();
        writeln!(
            out,
            "{} {} {}",
            image.width,
            image.height,
            image.format.bit_depth()
        )?;
        out.write_all(&image.bytes[..n])
    };
    if animation {
        let movie = heif_core::SequenceMovie::parse(&data)?;
        let mut decoder = SequenceDecoder::new(&data)?;
        let id = decoder.track().depth_track().unwrap().id;
        assert_eq!(movie.depth_calibration(id)?, None);
        for _ in 0..5 {
            emit(decoder.next().unwrap()?.depth.unwrap())?;
        }
        assert!(decoder.next().is_none());
    } else {
        let index = heif_core::ImageIndex::parse(&data)?;
        let id = index.primary_id();
        assert_eq!(index.depth_representation(id)?, None);
        emit(codec::decode_depth(&data, id)?)?;
    }
    Ok(())
}
