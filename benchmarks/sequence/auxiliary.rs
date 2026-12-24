// SPDX-License-Identifier: LGPL-3.0-or-later
fn auxiliary(
    args: &[String],
    color: Format,
    mono: Format,
) -> Result<(), Box<dyn std::error::Error>> {
    use heif_core::{DerivedItem, mux_derived};
    let path = &args[3];
    let alpha = args[5] != "0";
    let prem = args[5] == "2";
    let depth = args[6] == "1";
    let kind = args[7].as_str();
    let transparent = matches!(kind, "alpha" | "prem" | "grid-alpha" | "grid-prem");
    let associated = matches!(kind, "prem" | "grid-prem");
    let threads = args[8].parse()?;
    if args[1] == "aux-write" {
        let lossless = EncodeMode::Lossless;
        let mut encoder = SequenceEncoder::new(SequenceEncodingOptions {
            keyframe_interval: 4,
            color: lossless,
            threads,
            ..Default::default()
        })?;
        let mut input = std::io::stdin().lock();
        let read = |input: &mut dyn Read, width, format| -> std::io::Result<PlanarImage> {
            let mut bytes = vec![0; codec::PlanarInfo::required_bytes(width, 64, format).unwrap()];
            input.read_exact(&mut bytes)?;
            Ok(PlanarImage {
                width,
                height: 64,
                format,
                bytes,
                source_color: heif_pixels::ENCODE_COLOR,
            })
        };
        let poster = read(&mut input, 128, color)?;
        let grid = codec::GridEncodeOptions {
            tile_size: (64, 64),
            color: lossless,
            ..Default::default()
        };
        if transparent {
            let cover = codec::AlphaImage {
                color: poster,
                alpha: read(&mut input, 128, mono)?.bytes,
                alpha_bit_depth: mono.bit_depth(),
                premultiplied: associated,
            };
            if kind.starts_with("grid") {
                encoder.set_encoded_cover(&codec::encode_grid_planar_with_alpha(&cover, grid)?)?;
            } else {
                encoder.set_cover_with_alpha(&cover, lossless)?;
            }
        } else if kind == "grid" {
            encoder.set_encoded_cover(&codec::encode_grid_planar(&poster, grid)?)?;
        } else if kind == "iovl" {
            let leaf = codec::encode_planar(&poster, lossless)?;
            let file = heif_core::mux_overlay(
                (128, 64),
                [0, 0, 0, 65535],
                &[heif_core::OverlayInput {
                    color: &leaf,
                    alpha: None,
                    premultiplied: false,
                }],
                &[heif_core::OverlayLayer { id: 2, x: 16, y: 0 }],
                &[],
            )?;
            encoder.set_encoded_cover(&file)?;
        } else if kind == "iden" {
            let leaf = codec::encode_planar(&poster, lossless)?;
            let file = mux_derived(&[
                DerivedItem::Identity {
                    input: 2,
                    transforms: &[],
                },
                DerivedItem::Coded(&leaf),
            ])?;
            encoder.set_encoded_cover(&file)?;
        } else {
            return Err("unexpected cover".into());
        }
        encoder.set_premultiplied(prem)?;
        for _ in 0..9 {
            let mut t = [0; 4];
            input.read_exact(&mut t)?;
            let image = read(&mut input, 64, color)?;
            let mask = alpha.then(|| read(&mut input, 64, mono)).transpose()?;
            let z = depth.then(|| read(&mut input, 64, mono)).transpose()?;
            encoder.push_frame_with_depth(
                &image,
                mask.as_ref(),
                z.as_ref(),
                u32::from_le_bytes(t),
            )?;
        }
        assert_eq!(input.read(&mut [0])?, 0);
        std::fs::write(path, encoder.finish()?)?;
        return Ok(());
    }
    let file = std::fs::read(path)?;
    let mut out = std::io::stdout().lock();
    let index = heif_core::ImageIndex::parse(&file)?;
    let root = index.item(index.primary_id()).unwrap();
    assert_eq!(index.top_level_images().count(), 1);
    if kind.starts_with("grid") {
        assert_eq!(index.grid()?.has_alpha, transparent);
    } else {
        assert_eq!(index.alpha_image_id(root.id)?.is_some(), transparent);
    }
    if kind.starts_with("grid") {
        assert_eq!(&root.kind, b"grid");
    }
    if kind == "iden" {
        assert_eq!(&root.kind, b"iden");
    }
    if kind == "iovl" {
        assert_eq!(&root.kind, b"iovl");
        let rgb = codec::decode(&file)?;
        assert_eq!((rgb.width, rgb.height), (128, 64));
        out.write_all(&rgb.rgb)?;
    } else {
        let poster = if transparent {
            let a = codec::decode_planar_with_alpha(&file)?;
            assert_eq!(a.premultiplied, associated);
            assert_eq!(a.alpha_bit_depth, mono.bit_depth());
            (a.color, a.alpha)
        } else {
            (codec::decode_planar(&file)?, vec![])
        };
        assert_eq!(
            (poster.0.width, poster.0.height, poster.0.format),
            (128, 64, color)
        );
        out.write_all(&poster.0.bytes)?;
        out.write_all(&poster.1)?;
    }
    let mut d = SequenceDecoder::with_playback(&file, threads, 1)?;
    let track = d.track();
    assert_eq!((track.width, track.height, track.timescale), (64, 64, 1000));
    assert_eq!(track.is_premultiplied(), prem);
    assert_eq!(track.alpha_track().is_some(), alpha);
    assert_eq!(track.depth_track().is_some(), depth);
    let mut checks = Vec::new();
    let mut pts = 0;
    let pack = |f: &SequenceFrame| {
        assert_eq!(f.premultiplied, prem);
        assert_eq!(f.image.format, color);
        assert_eq!(f.alpha.as_ref().map(|a| a.format), alpha.then_some(mono));
        assert_eq!(f.depth.as_ref().map(|a| a.format), depth.then_some(mono));
        let mut data = pixels(f);
        if let Some(z) = &f.depth {
            data.extend_from_slice(&z.bytes);
        }
        data
    };
    for frame in &mut d {
        let f = frame?;
        assert_eq!((f.index, f.pts), (checks.len(), pts));
        let data = pack(&f);
        out.write_all(&f.duration.to_le_bytes())?;
        out.write_all(&data)?;
        checks.push((pts, f.duration, data));
        pts += u64::from(f.duration);
    }
    assert_eq!(checks.len(), 9);
    assert_eq!(d.track().duration, pts);
    let mut cursor = d.into_cursor();
    for (i, (t, dt, bytes)) in checks.iter().enumerate().rev() {
        for f in [
            cursor.seek_frame(i as u64)?,
            cursor.seek_timestamp(t + u64::from(*dt) - 1)?,
        ] {
            assert_eq!((f.index, f.pts, f.duration), (i, *t, *dt));
            assert!(pack(&f) == *bytes);
        }
    }
    Ok(())
}
