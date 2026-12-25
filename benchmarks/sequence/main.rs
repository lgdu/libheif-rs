// SPDX-License-Identifier: LGPL-3.0-or-later
mod audio;
mod dynamic;
mod joint;
mod legacy;
mod remux;
mod avif {
    include!("timeline.rs");
    include!("tracks.rs");
    fn config<'a>(t: &heif_core::AvifTrack<'a>) -> heif_core::SequenceConfig<'a> {
        heif_core::SequenceConfig::Avif(t.av1_config)
    }
    use heif_avif as codec;
    include!("codec.rs");
    include!("auxiliary.rs");
    include!("annotations.rs");
    include!("regions.rs");
    include!("album.rs");
    include!("camera.rs");
    include!("updates.rs");
    fn open(
        options: SequenceEncodingOptions,
        b: u8,
        mode: &[String],
    ) -> Result<SequenceEncoder, codec::EncodeError> {
        assert_eq!(b, 0);
        assert!(mode.is_empty());
        SequenceEncoder::new(options)
    }
}
mod heic {
    include!("timeline.rs");
    include!("tracks.rs");
    fn config<'a>(t: &heif_core::HeicTrack<'a>) -> heif_core::SequenceConfig<'a> {
        heif_core::SequenceConfig::Heic(t.hevc_config)
    }
    use heif_heic as codec;
    include!("updates.rs");
    include!("annotations.rs");
    include!("regions.rs");
    include!("codec.rs");
    include!("auxiliary.rs");
    include!("album.rs");
    include!("camera.rs");
    fn open(
        options: SequenceEncodingOptions,
        b: u8,
        mode: &[String],
    ) -> Result<SequenceEncoder, codec::EncodeError> {
        if mode.is_empty() {
            return SequenceEncoder::with_b_frames(options, b);
        }
        let flag = |i: usize| match mode[i].as_str() {
            "1" => true,
            "0" => false,
            _ => panic!("expected 0 or 1"),
        };
        SequenceEncoder::with_gop(
            options,
            codec::HevcGopOptions {
                b_frames: b,
                open_gop: flag(0),
                b_pyramid: flag(1),
                ctts_version: if flag(2) {
                    codec::CttsVersion::V1
                } else {
                    codec::CttsVersion::V0
                },
            },
        )
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<_> = std::env::args().collect();
    if args.len() == 5 && args[1] == "update-public" {
        return update_public(&args[3], &args[4]);
    }
    if args.len() == 5 && args[1] == "remux-fixture" {
        return remux::fixture(&args);
    }
    if args.len() == 4 && args[1] == "remux-inspect" {
        return remux::inspect(&args);
    }
    if args.len() == 6 && args[1] == "audio-write" {
        return audio::write(&args);
    }
    if args.len() == 4 && args[1] == "audio-read" {
        return audio::read(&args);
    }
    if args.len() == 6 && args[1] == "joint-write" {
        return joint::write(&args);
    }
    if args.len() == 5 && matches!(args[1].as_str(), "joint-read" | "joint-rgba") {
        return joint::read(&args);
    }
    if args.len() == 8 && matches!(args[1].as_str(), "export" | "export-lossless") {
        return export(args);
    }
    if args.len() == 5 && args[1] == "legacy-read" && args[2] == "avif" {
        return legacy::read(&args);
    }
    if args.len() == 6 && args[1] == "dynamic-public" {
        return dynamic::public(&args);
    }
    if args.len() == 7 && args[1] == "dynamic" {
        return dynamic::check(&args);
    }
    if !matches!(
        (args.get(1).map(String::as_str), args.len()),
        (Some("timeline" | "tracks-read" | "public-depth"), 5)
            | (
                Some("tracks-write" | "tracks-decode" | "regions-write" | "regions-read"),
                7
            )
            | (
                Some("update-source" | "update-read" | "update-write" | "update-movie"),
                7
            )
            | (Some("profile-copy" | "profile-write" | "profile-read"), 7)
            | (Some("camera-write" | "camera-read"), 7)
            | (Some("annotations-write" | "annotations-read"), 7)
            | (Some("player-read" | "player-write" | "player-fixture"), 7)
            | (Some("remux" | "flatten"), 7)
            | (
                Some("aux-write" | "aux-read" | "album-read" | "album-write"),
                9
            )
            | (Some("write" | "wide-source"), 9 | 11 | 14)
            | (Some("read"), 7 | 8)
            | (Some("transcode"), 5 | 6 | 9)
            | (Some("cover"), 5)
    ) {
        return Err("expected read, write or transcode arguments from the interop driver".into());
    }
    match args.get(2).map(String::as_str) {
        Some("avif") => avif::run(&args),
        Some("heic") => heic::run(&args),
        _ => Err("expected avif or heic".into()),
    }
}

fn export(args: Vec<String>) -> Result<(), Box<dyn std::error::Error>> {
    use heif_core::{AvifTrack, HeicTrack, PlayerExportOptions, VisualHandler};
    let data = std::fs::read(&args[3])?;
    let options = PlayerExportOptions {
        handler: match args[4].as_str() {
            "pict" => VisualHandler::Picture,
            "vide" => VisualHandler::Video,
            _ => return Err("unknown handler".into()),
        },
        max_plays: match args[5].as_str() {
            "all" => None,
            n => Some(n.parse()?),
        },
        allow_edits: args[6].parse()?,
        ..Default::default()
    };
    if args[1] == "export-lossless" {
        let cap = options.max_plays.ok_or("missing playback limit")?;
        let bytes = match args[2].as_str() {
            "avif" => heif_avif::SequenceEncoder::export_lossless_for_player(
                &data,
                1,
                options.handler,
                1,
                cap,
            )?,
            "heic" => heif_heic::SequenceEncoder::export_lossless_for_player(
                &data,
                1,
                options.handler,
                1,
                cap,
            )?,
            _ => return Err("unknown codec".into()),
        };
        std::fs::write(&args[7], bytes)?;
        return Ok(());
    }
    let result = match args[2].as_str() {
        "avif" => AvifTrack::parse_with_legacy_alpha(&data)?.export_for_player(options)?,
        "heic" => HeicTrack::parse(&data)?.export_for_player(options)?,
        _ => return Err("unknown codec".into()),
    };
    std::fs::write(&args[7], result.bytes)?;
    println!(
        "{} {} {} {} {}",
        result.plays, result.frames, result.preroll, result.edits, result.media_bytes
    );
    Ok(())
}

fn update_public(path: &str, output: &str) -> Result<(), Box<dyn std::error::Error>> {
    use heif_core::{ImageIndex, PrimaryItem, SequenceMovie};
    let data = std::fs::read(path)?;
    let before = SequenceMovie::parse(&data)?;
    let id = before.track(0).ok_or("picture")?.id;
    let mut meta = before.track_metadata(id)?;
    meta.content_id = Some("updated".into());
    meta.samples[0].content_id = Some("first".into());
    let bytes = before.rewrite_annotations(&[(id, &meta)])?;
    let after = SequenceMovie::parse(&bytes)?;
    assert_eq!(after.track_metadata(id)?, meta);
    assert_eq!(before.tracks().len(), after.tracks().len());
    let mut samples = 0;
    let mut shared = 0;
    for t in before.tracks() {
        assert_eq!(t.references(), after.track(t.id).unwrap().references());
        let left = before.samples(t.id)?;
        let right = after.samples(t.id)?;
        assert_eq!(left.len(), right.len());
        samples += left.len();
        for (a, b) in left.iter().zip(&right) {
            assert_eq!(
                (
                    a.dts,
                    a.pts,
                    a.decode_duration,
                    a.duration,
                    a.description_index,
                    a.is_sync
                ),
                (
                    b.dts,
                    b.pts,
                    b.decode_duration,
                    b.duration,
                    b.description_index,
                    b.is_sync
                )
            );
            assert!(a.bytes == b.bytes);
        }
        if let Ok(index) = ImageIndex::parse(&data) {
            let edited = ImageIndex::parse(&bytes)?;
            for item in index.images() {
                if let Ok(img) = index.resolve(item.id) {
                    let other = edited.resolve(item.id)?;
                    assert!(img.data == other.data);
                    if std::ptr::eq(img.data.as_ref(), left[0].bytes) {
                        assert!(std::ptr::eq(other.data.as_ref(), right[0].bytes));
                        shared += 1;
                    }
                }
            }
        } else {
            let still = PrimaryItem::avis_still(&data)?.unwrap();
            let other = PrimaryItem::avis_still(&bytes)?.unwrap();
            assert!(still.data == other.data);
            if std::ptr::eq(still.data.as_ref(), left[0].bytes) {
                assert!(std::ptr::eq(other.data.as_ref(), right[0].bytes));
                shared += 1;
            }
        }
    }
    println!("{} {samples} {shared} {id}", before.tracks().len());
    std::fs::write(output, bytes)?;
    Ok(())
}
