// SPDX-License-Identifier: LGPL-3.0-or-later
mod dynamic;
mod legacy;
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
            | (Some("annotations-write" | "annotations-read"), 7)
            | (Some("player-read" | "player-write"), 7)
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
