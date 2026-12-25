// SPDX-License-Identifier: LGPL-3.0-or-later
fn annotations(args: &[String]) -> Result<(), Box<dyn std::error::Error>> {
    use heif_core::{
        AnnotationWriter, AuxiliaryOptions, ImageIndex, ItemMetadata, MetadataSample,
        OmafProjection, SampleMetadata, SequenceMovie, SequenceMuxer, TaiClockInfo, TaiTimestamp,
        TextItem, TrackMetadata, VisualHandler,
    };
    let path = &args[3];
    let mode = args[5].parse::<u8>()?;
    let components = args[6] == "components";
    let still = !(3..=6).contains(&mode);
    let sparse = mode % 2 == 0;
    let mut out = std::io::stdout().lock();
    let clock = TaiClockInfo {
        time_uncertainty: 4294967297,
        clock_resolution: 999,
        clock_drift_rate: -17,
        clock_type: 2,
    };
    let stamp = |n: u64| TaiTimestamp {
        tai_timestamp: 10000000000000000000 + n,
        synchronization_state: n & 1 != 0,
        timestamp_generation_failure: n & 2 != 0,
        timestamp_is_modified: n & 4 != 0,
    };
    let project = match mode {
        0 => OmafProjection::Equirectangular,
        1 => OmafProjection::Cubemap,
        31 => OmafProjection::Reserved(31),
        _ => OmafProjection::Flat,
    };
    if args[1] == "annotations-write" {
        let mut input = std::io::stdin().lock();
        let mut image = PlanarImage {
            width: 64,
            height: 64,
            format: Format::I420,
            source_color: heif_pixels::ENCODE_COLOR,
            bytes: vec![0; 6144],
        };
        let file = if still {
            input.read_exact(&mut image.bytes)?;
            let src = codec::encode_planar(&image, EncodeMode::Lossless)?;
            let id = ImageIndex::parse(&src)?.primary_id();
            let mut w = AnnotationWriter::new(&src)?;
            w.set_item_metadata(
                id,
                &ItemMetadata {
                    clock: Some(clock),
                    timestamp: Some(stamp(5)),
                    content_id: Some("image-17".into()),
                    projection: project,
                    component_ids: if components {
                        vec!["Y".into(), "".into(), "Cr".into()]
                    } else {
                        vec![]
                    },
                },
            )?;
            for (lang, text) in [("zh-Hans", "全景图"), ("en", "Panorama")] {
                w.add_text(
                    &[id],
                    &TextItem {
                        content_type: "text/plain".into(),
                        language: Some(lang.into()),
                        text: text.into(),
                    },
                )?;
            }
            w.write()?
        } else {
            let mut mux = SequenceMuxer::new(1000)?;
            let mut enc = SequenceEncoder::new(SequenceEncodingOptions {
                keyframe_interval: 3,
                color: EncodeMode::Lossless,
                ..Default::default()
            })?;
            if args[6]=="cover" {input.read_exact(&mut image.bytes)?;enc.set_cover(&image,EncodeMode::Lossless)?;}
            for i in 0..4 {
                input.read_exact(&mut image.bytes)?;
                enc.push_frame(&image, None, 20 + i)?;
            }
            let visual = enc.finish_into(&mut mux, VisualHandler::Picture)?;
            let data = [[0, 255, 0], [1, 255, 0], [2, 255, 0], [3, 255, 0]];
            let meta = mux.add_uri_track(
                "urn:example:events",
                1000,
                &data.each_ref().map(|bytes| MetadataSample {
                    bytes,
                    duration: 20 + u32::from(bytes[0]),
                }),
            )?;
            mux.add_reference(meta, *b"cdsc", visual)?;
            for (id, name, start) in [(visual, "visual", 0), (meta, "events", 4)] {
                let samples = (0..4)
                    .map(|i| SampleMetadata {
                        timestamp: (!sparse || i == 0 || i == 2).then_some(stamp(start + i)),
                        content_id: (!sparse || i == 1 || i == 2)
                            .then(|| format!("{name}-{}", "x".repeat(i as usize + 1))),
                    })
                    .collect();
                mux.set_track_metadata(
                    id,
                    &TrackMetadata {
                        content_id: Some(name.into()),
                        clocks: vec![Some(clock)],
                        samples,
                        extra: vec![],
                    },
                    AuxiliaryOptions {
                        require_timestamps: !sparse,
                        require_content_ids: !sparse,
                        interleaved: mode >= 5,
                    },
                )?;
            }
            mux.finish()?
        };
        std::fs::write(path, file)?;
        return Ok(());
    }
    let file = std::fs::read(path)?;
    let print_clock = |c: TaiClockInfo| {
        format!(
            "{} {} {} {}",
            c.time_uncertainty, c.clock_resolution, c.clock_drift_rate, c.clock_type
        )
    };
    let packet = |t: Option<TaiTimestamp>| {
        t.map_or("-".into(), |v| {
            format!("{} {}", v.tai_timestamp, v.to_packet()[8] >> 5)
        })
    };
    if still {
        let index = ImageIndex::parse(&file)?;
        let id = index.primary_id();
        let meta = index.item_metadata(id)?;
        assert_eq!(meta.projection, project);
        writeln!(
            out,
            "{} {} {} {mode}",
            print_clock(meta.clock.unwrap()),
            packet(meta.timestamp),
            meta.content_id.unwrap()
        )?;
        for component in meta.component_ids {
            writeln!(out, "component {component}")?;
        }
        for id in index.text_item_ids(id) {
            let t = index.text_item(id)?;
            assert_eq!(t.content_type, "text/plain");
            writeln!(out, "{} {}", t.language.unwrap(), t.text)?;
        }
        out.write_all(&codec::decode_planar(&file)?.bytes)?;
    } else {
        let movie = SequenceMovie::parse(&file)?;
        for t in movie.tracks() {
            assert_eq!(t.auxiliary_types()?, [(*b"stai", 0), (*b"suid", 0)]);
            let m = movie.track_metadata(t.id)?;
            assert!(m.extra.is_empty());
            writeln!(
                out,
                "{} {}",
                m.content_id.unwrap(),
                print_clock(m.clocks[0].unwrap())
            )?;
            for s in m.samples {
                writeln!(
                    out,
                    "{} {}",
                    packet(s.timestamp),
                    s.content_id.unwrap_or_default()
                )?;
            }
        }
    }
    Ok(())
}
