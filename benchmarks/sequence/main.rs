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
