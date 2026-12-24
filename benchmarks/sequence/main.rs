// SPDX-License-Identifier: LGPL-3.0-or-later
mod avif {
    use heif_avif as codec;
    include!("codec.rs");
    fn open(
        options: SequenceEncodingOptions,
        b: u8,
    ) -> Result<SequenceEncoder, codec::EncodeError> {
        assert_eq!(b, 0);
        SequenceEncoder::new(options)
    }
}
mod heic {
    use heif_heic as codec;
    include!("codec.rs");
    fn open(
        options: SequenceEncodingOptions,
        b: u8,
    ) -> Result<SequenceEncoder, codec::EncodeError> {
        SequenceEncoder::with_b_frames(options, b)
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<_> = std::env::args().collect();
    if !matches!(
        (args.get(1).map(String::as_str), args.len()),
        (Some("write"), 9 | 11)
            | (Some("read"), 7 | 8)
            | (Some("transcode"), 5 | 6)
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
