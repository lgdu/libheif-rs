// SPDX-License-Identifier: LGPL-3.0-or-later
fn updates(args: &[String]) -> Result<(), Box<dyn std::error::Error>> {
    use heif_core::{
        AnnotationWriter, DerivedItem, GridTransform, ImageIndex, MaskCompression, Region,
        RegionItem, SequenceMovie, TextCompression, TextItem,
    };
    let path = &args[3];
    let bits = args[4].parse::<u8>()?;
    let mode = args[5].parse::<usize>()?;
    let case = &args[6];
    let mut input = std::io::stdin().lock();
    let mut out = std::io::stdout().lock();
    if args[1] == "update-source" {
        let format = match bits {
            8 => Format::I400,
            10 => Format::I400p10,
            12 => Format::I400p12,
            _ => return Err("depth".into()),
        };
        let mut bytes = vec![0; codec::PlanarInfo::required_bytes(64, 64, format).unwrap()];
        input.read_exact(&mut bytes)?;
        let src = codec::encode_planar(
            &PlanarImage {
                width: 64,
                height: 64,
                format,
                source_color: heif_pixels::ENCODE_COLOR,
                bytes,
            },
            EncodeMode::Lossless,
        )?;
        let rot = &[GridTransform::Rotate(1)];
        let tile = DerivedItem::Coded(&src);
        let grid = DerivedItem::Grid {
            size: (128, 64),
            inputs: &[2, 3],
            transforms: &[],
        };
        let file = match mode {
            0 => src,
            1 => heif_core::mux_derived(&[
                DerivedItem::Identity {
                    input: 2,
                    transforms: rot,
                },
                tile,
            ])?,
            2 => heif_core::mux_derived(&[grid, tile, tile])?,
            3 => heif_core::mux_derived(&[
                DerivedItem::Identity {
                    input: 2,
                    transforms: rot,
                },
                DerivedItem::Grid {
                    size: (128, 64),
                    inputs: &[3, 4],
                    transforms: &[],
                },
                tile,
                tile,
            ])?,
            4 => heif_core::mux_overlay(
                (64, 64),
                [0, 0, 0, 65535],
                &[heif_core::OverlayInput {
                    color: &src,
                    alpha: None,
                    premultiplied: false,
                }],
                &[heif_core::OverlayLayer { id: 2, x: 0, y: 0 }],
                &[],
            )?,
            _ => return Err("mask mode".into()),
        };
        std::fs::write(path, file)?;
        return Ok(());
    }
    let file = std::fs::read(path)?;
    let encoding = match case.as_str() {
        "deflate" => TextCompression::Deflate,
        "compress_zlib" => TextCompression::Zlib,
        "br" => TextCompression::Brotli,
        _ => TextCompression::None,
    };
    if args[1] == "update-movie" {
        let movie = SequenceMovie::parse(&file)?;
        let mut info = movie.track_metadata(1)?;
        info.content_id = Some("visual-revised".into());
        info.clocks[0].as_mut().unwrap().clock_resolution = 1234;
        info.samples[1].content_id = Some("replacement".into());
        info.samples[2].timestamp.as_mut().unwrap().tai_timestamp = 9001;
        let edits = [(1, &info)];
        let bytes = if case == "cover" {
            let mut w = AnnotationWriter::new(&file)?;
            let key = w.add_text(
                &[1],
                &TextItem {
                    content_type: "text/plain".into(),
                    language: Some("en".into()),
                    text: "obsolete-caption".into(),
                },
            )?;
            let tmp = w.write()?;
            let mut w = AnnotationWriter::new(&tmp)?;
            w.replace_text(
                key,
                &TextItem {
                    content_type: "text/plain".into(),
                    language: Some("zh-Hans".into()),
                    text: "动画封面".into(),
                },
                TextCompression::Zlib,
            )?;
            w.write_with_track_metadata(&edits)?
        } else {
            movie.rewrite_annotations(&edits)?
        };
        let check = SequenceMovie::parse(&bytes)?;
        assert_eq!(check.track_metadata(1)?, info);
        assert_eq!(check.track_metadata(2)?, movie.track_metadata(2)?);
        for t in movie.tracks() {
            let before = movie.samples(t.id)?;
            let after = check.samples(t.id)?;
            assert_eq!(before.len(), after.len());
            for (a, b) in before.iter().zip(after) {
                assert_eq!(
                    (
                        a.bytes,
                        a.dts,
                        a.pts,
                        a.duration,
                        a.decode_duration,
                        a.is_sync,
                        a.description_index
                    ),
                    (
                        b.bytes,
                        b.dts,
                        b.pts,
                        b.duration,
                        b.decode_duration,
                        b.is_sync,
                        b.description_index
                    )
                );
            }
        }
        std::fs::write(path, bytes)?;
        return Ok(());
    }
    let index = ImageIndex::parse(&file)?;
    let id = index.primary_id();
    if args[1] == "update-write" {
        let mut w = AnnotationWriter::new(&file)?;
        let mut data = vec![];
        input.read_to_end(&mut data)?;
        match case.as_str() {
            "mask" | "inline" => {
                let region = if case == "mask" {
                    let item_id = w.add_encoded_mask(&data)?;
                    Region::ReferencedMask {
                        origin: (1, -2),
                        size: (0, 0),
                        item_id,
                    }
                } else {
                    Region::InlineMask {
                        origin: (1, -2),
                        size: (127, 33),
                        data,
                    }
                };
                w.add_regions_with_compression(
                    &[id],
                    &RegionItem {
                        reference_size: (if mode == 1 { 70000 } else { 64 }, 64),
                        regions: vec![region],
                    },
                    if case == "inline" {
                        MaskCompression::Deflate
                    } else {
                        MaskCompression::None
                    },
                )?;
            }
            _ => {
                w.add_text_with_compression(
                    &[id],
                    &TextItem {
                        content_type: "text/plain".into(),
                        language: Some("zh-Hans".into()),
                        text: String::from_utf8(data)?,
                    },
                    encoding,
                )?;
            }
        }
        std::fs::write(path, w.write()?)?;
    } else if matches!(case.as_str(), "mask" | "inline") {
        let item = index.region_item(index.region_item_ids(id).next().unwrap())?;
        let mask = heif_sequence::decode_region_mask(&file, &item.regions[0])?;
        writeln!(out, "{} {} {}", mask.width, mask.height, mask.bits)?;
        out.write_all(&mask.bytes)?;
    } else {
        let key = index.text_item_ids(id).next().unwrap();
        assert_eq!(index.text_compression(key)?, encoding);
        let t = index.text_item(key)?;
        assert_eq!(t.content_type, "text/plain");
        assert_eq!(t.language.as_deref(), Some("zh-Hans"));
        out.write_all(t.text.as_bytes())?;
    }
    Ok(())
}
