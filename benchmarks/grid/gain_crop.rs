// SPDX-License-Identifier: LGPL-3.0-or-later
//! Generate canonical tone maps and probe the edited independent gain items.
use heif_avif::{Format, PlanarImage, PlanarInfo};
use heif_core::{IsoGainMapMetadata, Nclx, mux_iso_gain_map, mux_iso_gain_map_with_alpha};
use std::{env, fs};

const SDR: Nclx = Nclx {
    primaries: 1,
    transfer: 13,
    matrix: 6,
    full_range: true,
};
const HDR: Nclx = Nclx {
    primaries: 9,
    transfer: 16,
    matrix: 9,
    full_range: false,
};
const W: u32 = 128;
const H: u32 = 96;

fn metadata(channels: u8, reverse: bool) -> IsoGainMapMetadata {
    IsoGainMapMetadata {
        channels,
        use_base_colour_space: true,
        base_hdr_headroom: if reverse { 2. } else { 0. },
        alternate_hdr_headroom: if reverse { 0. } else { 2. },
        gain_map_min: [0.; 3],
        gain_map_max: if channels == 1 {
            [1.; 3]
        } else {
            [1., 1.25, 1.5]
        },
        gamma: [1.; 3],
        base_offset: [1. / 64.; 3],
        alternate_offset: [0.; 3],
    }
}

fn source(width: u32, height: u32, format: Format) -> PlanarImage {
    let n = PlanarInfo::required_bytes(width, height, format).unwrap();
    let stride = format.bytes_per_sample();
    let bytes = (0..n / stride)
        .flat_map(|i| {
            let v = ((i * 31 + i / 71) & ((1 << format.bit_depth()) - 1)) as u16;
            v.to_le_bytes().into_iter().take(stride)
        })
        .collect();
    PlanarImage {
        width,
        height,
        format,
        bytes,
        source_color: SDR,
    }
}

// The ISO writer restricts gain inputs to eight bits. Export the actual
// 10-bit AV1 packets and their av1C for the test-only fixture editor.
fn ten_bit() {
    use heif_avif::{EncodeMode::Lossless, encode_planar};
    let mut placeholders = vec![];
    for (file, w, h) in [("base", W / 2, H / 2), ("gain", W, H)] {
        let packed = encode_planar(&source(w, h, Format::I444p10), Lossless).unwrap();
        let item = heif_core::PrimaryItem::parse(&packed).unwrap();
        fs::write(format!("{file}.packet"), &item.data).unwrap();
        fs::write(format!("{file}.av1C"), item.av1_config.unwrap()).unwrap();
        placeholders.push(encode_planar(&source(w, h, Format::I444), Lossless).unwrap());
    }
    let value =
        mux_iso_gain_map(&placeholders[0], &placeholders[1], &metadata(3, false), HDR).unwrap();
    fs::write("sdr10-rgb10.heif", value).unwrap();
}

macro_rules! fixtures {
    ($codec:ident) => {{
        use $codec::{
            EncodeMode::Lossless, HdrImage, HdrPrimaries, HdrTransfer, encode_hdr_with_threads,
            encode_lossless, encode_planar,
        };
        let plane = |fmt| encode_planar(&source(W, H, fmt), Lossless).unwrap();
        let rgb: Vec<u8> = (0..W * H * 3).map(|i| (i * 13 + i / 37) as u8).collect();
        let mask = plane(Format::I400p12);
        let gains = [
            ("y8", plane(Format::I400)),
            ("rgb8", encode_lossless(&rgb, W, H).unwrap()),
            ("420", plane(Format::I420)),
            ("422", plane(Format::I422)),
        ];
        for (name, transfer) in [
            ("sdr", None),
            ("pq", Some(HdrTransfer::Pq)),
            ("hlg", Some(HdrTransfer::Hlg)),
        ] {
            let base = if let Some(curve) = transfer {
                let hdr = HdrImage {
                    width: W,
                    height: H,
                    headroom: 4.,
                    rgb16_le: rgb
                        .iter()
                        .flat_map(|&v| (u16::from(v) * 137).to_le_bytes())
                        .collect(),
                };
                encode_hdr_with_threads(&hdr, HdrPrimaries::Bt2020, curve, Lossless, 1).unwrap()
            } else {
                encode_lossless(&rgb, W, H).unwrap()
            };
            for (kind, gain) in &gains {
                if transfer.is_some() && matches!(*kind, "420" | "422") {
                    continue;
                }
                let desc = metadata(if *kind == "y8" { 1 } else { 3 }, transfer.is_some());
                let alt = if transfer.is_some() { SDR } else { HDR };
                let file = if name == "hlg" {
                    mux_iso_gain_map_with_alpha(&base, gain, &mask, false, &desc, alt)
                } else {
                    mux_iso_gain_map(&base, gain, &desc, alt)
                }
                .unwrap();
                fs::write(format!("{name}-{kind}.heif"), file).unwrap();
            }
        }
    }};
}

macro_rules! verify {
    ($codec:ident, $transfer:expr, $layout:expr) => {{
        use $codec as codec;
        let file = fs::read("image.heif").unwrap();
        for threads in [1, 4] {
            let (w, h, pixels) = match $layout {
                "y8" if $transfer == "apple" => {
                    let map = heif_heic::decode_gain_map_with_threads(&file, threads).unwrap();
                    assert_eq!(map.headroom, Some(4.));
                    (map.width, map.height, map.samples)
                }
                "y8" => {
                    let map = codec::decode_iso_gain_map_with_threads(&file, threads).unwrap();
                    (map.width, map.height, map.samples)
                }
                "rgb10" => {
                    let map =
                        heif_avif::decode_iso_gain_map_rgb10_with_threads(&file, threads).unwrap();
                    (map.width, map.height, map.rgb10_le)
                }
                _ => {
                    let map = codec::decode_iso_gain_map_rgb_with_threads(&file, threads).unwrap();
                    (map.width, map.height, map.rgb)
                }
            };
            let options = codec::IsoHdrOptions {
                threads,
                display_headroom_stops: Some(1.),
                output_primaries: Some(codec::HdrPrimaries::Bt2020),
            };
            let (width, height, hdr) = match $transfer {
                "apple" => {
                    let hdr = heif_heic::decode_hdr_with_threads(&file, threads).unwrap();
                    (hdr.width, hdr.height, hdr.rgb16_le)
                }
                "hlg" => {
                    let hdr = codec::decode_iso_hdr_rgba_with_options(&file, options).unwrap();
                    (hdr.width, hdr.height, hdr.rgba16_le)
                }
                _ => {
                    let hdr = codec::decode_iso_hdr_with_options(&file, options).unwrap();
                    (hdr.width, hdr.height, hdr.rgb16_le)
                }
            };
            println!("{w} {h} {width} {height}");
            fs::write(format!("map-{threads}.rust"), pixels).unwrap();
            fs::write(format!("hdr-{threads}.rust"), hdr).unwrap();
        }
    }};
}

fn main() {
    let args: Vec<_> = env::args().collect();
    match (args[1].as_str(), args[2].as_str()) {
        ("write", "avif") => {
            fixtures!(heif_avif);
            ten_bit();
        }
        ("write", "heic") => fixtures!(heif_heic),
        ("verify", "avif") => verify!(heif_avif, args[3].as_str(), args[4].as_str()),
        ("verify", "heic") => verify!(heif_heic, args[3].as_str(), args[4].as_str()),
        _ => panic!("worker arguments"),
    }
}
