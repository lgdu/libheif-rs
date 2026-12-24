// SPDX-License-Identifier: LGPL-3.0-or-later
//! Generate iovl fixtures from canonical single images and read both writers' outputs.
use heif_avif::{Format, PlanarImage, PlanarInfo};
use heif_core::{
    GridTransform, Nclx, OverlayImage, OverlayInput, OverlayItem, OverlayLayer, mux_overlay,
    mux_overlay_graph,
};
use std::{env, fs};

mod overlay_derived;

enum Pattern {
    Color(u32),
    Alpha,
    Premultiplied,
}

fn picture(chroma: usize, bits: u8, pattern: Pattern) -> PlanarImage {
    use Format::*;
    let formats = [
        [I400, I400p10, I400p12],
        [I420, I420p10, I420p12],
        [I422, I422p10, I422p12],
        [I444, I444p10, I444p12],
    ];
    let format = formats[chroma][usize::from((bits - 8) / 2)];
    let (width, height) = (96, 64);
    let mut bytes = vec![0; PlanarInfo::required_bytes(width, height, format).unwrap()];
    let max = (1u32 << bits) - 1;
    for (i, word) in bytes
        .chunks_exact_mut(format.bytes_per_sample())
        .enumerate()
    {
        let i = i as u32;
        let (x, y) = (i % width, i / width);
        let alpha = match x % 17 {
            0 => 0,
            1 => max,
            _ => (43 * x + 19 * y) & max,
        };
        let code = match pattern {
            Pattern::Color(seed) => (59 * x + 27 * y + ((x * y) ^ seed)) & max,
            Pattern::Alpha => alpha,
            // Neutral chroma and an associated luma ramp avoid invalid
            // premultiplied codes, even in the fully transparent columns.
            Pattern::Premultiplied if i < width * height => alpha * 3 / 5,
            Pattern::Premultiplied => max.div_ceil(2),
        };
        word.copy_from_slice(&code.to_le_bytes()[..word.len()]);
    }
    PlanarImage {
        width,
        height,
        format,
        bytes,
        source_color: Nclx {
            primaries: 1,
            transfer: 13,
            matrix: 6,
            full_range: true,
        },
    }
}

fn fixtures(chroma: usize, bits: u8, encode: impl Fn(PlanarImage) -> Vec<u8>) {
    use GridTransform::{Crop, Mirror, Rotate};
    let color_a = encode(picture(chroma, bits, Pattern::Color(73)));
    let color_b = encode(picture(chroma, bits, Pattern::Color(1111)));
    let associated = encode(picture(chroma, bits, Pattern::Premultiplied));
    let mask = encode(picture(0, bits, Pattern::Alpha));
    let other_depth = if bits == 8 { 12 } else { 8 };
    let other_mask = encode(picture(0, other_depth, Pattern::Alpha));
    let a = OverlayInput {
        color: &color_a,
        alpha: None,
        premultiplied: false,
    };
    let b = OverlayInput {
        color: &color_b,
        ..a
    };
    let straight = OverlayInput {
        alpha: Some(&mask),
        ..b
    };
    let prem = OverlayInput {
        color: &associated,
        alpha: Some(&mask),
        premultiplied: true,
    };
    let write = |name: &str,
                 top: OverlayInput<'_>,
                 offsets: &[(u32, i32, i32)],
                 alpha: u16,
                 ops: &[GridTransform]| {
        let layers = offsets
            .iter()
            .map(|&(id, x, y)| OverlayLayer { id, x, y })
            .collect::<Vec<_>>();
        let size = if name == "clip" { (63, 55) } else { (141, 103) };
        let file = mux_overlay(
            size,
            [0x12ff, 0x8071, 0xf83a, alpha],
            &[a, top],
            &layers,
            ops,
        )
        .unwrap();
        fs::write(format!("{name}.heif"), file).unwrap();
    };
    let opaque = u16::MAX;
    let overlap = [(2, -7, 8), (3, 29, -12)];
    write("clip", b, &[(2, -57, -35), (3, 28, 17)], 0, &[]);
    write("overlap", b, &overlap, opaque, &[]);
    write("reverse", b, &[overlap[1], overlap[0]], opaque, &[]);
    write(
        "outside",
        b,
        &[(2, -96, 0), (3, 141, 0), (3, 0, -64), (2, 0, 103)],
        0,
        &[],
    );
    write(
        "long",
        b,
        &[
            (3, i32::MIN, 0),
            (2, -7, 8),
            (3, 29, -12),
            (2, 0, i32::MAX),
            (3, 50000, -60000),
        ],
        opaque,
        &[],
    );
    write("straight", straight, &overlap, 0x8000, &[]);
    write("premultiplied", prem, &overlap, 0x8000, &[]);
    write(
        "rotate-crop",
        OverlayInput {
            alpha: Some(&other_mask),
            ..b
        },
        &[(2, -29, 8), (3, 23, -7), (3, 68, 39)],
        0,
        &[
            Rotate(1),
            Crop {
                left: 3,
                top: 5,
                width: 93,
                height: 129,
            },
            Mirror(1),
        ],
    );
    for (mode, top) in [b, straight, prem].into_iter().enumerate() {
        for levels in [2, 3] {
            let file = nested(levels, a, top);
            fs::write(format!("nested-{levels}-{mode}.heif"), file).unwrap();
        }
    }
    if bits > 8 {
        let low = encode(picture(chroma, 8, Pattern::Color(713)));
        // libheif equalizes every plane to 8 bits before widening this
        // source to canvas precision. Both matching and mismatched
        // canvas/mask depths exercise the intermediate quantization.
        let alternate = if bits == 10 { 12 } else { 10 };
        let alt_mask = encode(picture(0, alternate, Pattern::Alpha));
        for (name, depth) in [("mixed-alpha10", 10), ("mixed-alpha12", 12)] {
            write(
                name,
                OverlayInput {
                    color: &low,
                    alpha: Some(if depth == bits { &mask } else { &alt_mask }),
                    premultiplied: false,
                },
                &overlap,
                0x8000,
                &[],
            );
        }
        write(
            "mixed-depth",
            OverlayInput { color: &low, ..b },
            &overlap,
            opaque,
            &[],
        );
    }
}

// Both outer levels reuse one child twice. The leaf canvas crops and
// rotates before placement, rather than transforming the final output.
fn nested(levels: u32, bottom: OverlayInput<'_>, top: OverlayInput<'_>) -> Vec<u8> {
    use GridTransform::{Crop, Mirror, Rotate};
    use OverlayItem::{Canvas, Coded};
    let background = [0x12ff, 0x8071, 0xf83a, 0x8000];
    let layer = |id, x, y| OverlayLayer { id, x, y };
    let outer = [layer(2, -9, 15), layer(2, 97, 1)];
    let middle = [layer(levels, -3, 7), layer(levels, 77, -5)];
    let inner = [
        layer(levels + 1, -29, 8),
        layer(levels + 2, 23, -7),
        layer(levels + 2, 68, 39),
    ];
    let mut graph = Vec::new();
    if levels == 3 {
        graph.push(Canvas {
            size: (171, 127),
            background,
            layers: &outer,
            transforms: &[],
        });
    }
    graph.extend([
        Canvas {
            size: (153, 113),
            background,
            layers: &middle,
            transforms: &[],
        },
        Canvas {
            size: (141, 103),
            background,
            layers: &inner,
            transforms: &[
                Rotate(1),
                Crop {
                    left: 4,
                    top: 5,
                    width: 93,
                    height: 129,
                },
                Mirror(1),
            ],
        },
        Coded(bottom),
        Coded(top),
    ]);
    mux_overlay_graph(&graph).unwrap()
}

fn layout(file: &[u8]) {
    let overlay = OverlayImage::parse(file).unwrap();
    let (w, h) = overlay.display_size;
    print!("{} {w} {h} {}", overlay.item.id, overlay.layers.len());
    for layer in &overlay.layers {
        print!(
            " {} {} {}",
            layer.id,
            u8::from(overlay.alpha_id(layer.id).is_some()),
            u8::from(overlay.premultiplied(layer.id))
        );
    }
    println!();
    let mut descriptor = format!("{} {}", overlay.item.width, overlay.item.height);
    for v in overlay.background {
        descriptor.push_str(&format!(" {v}"));
    }
    for l in &overlay.layers {
        descriptor.push_str(&format!(" {} {}", l.x, l.y));
    }
    fs::write("descriptor.rust", descriptor).unwrap();
    let mut canvas = &overlay;
    let mut tree = String::new();
    while let Some(child) = canvas.nested(canvas.layers[0].id) {
        assert!(canvas.layers.iter().all(|l| l.id == child.item.id));
        let (w, h) = child.display_size;
        tree.push_str(&format!(
            " {} {w} {h} {}",
            child.item.id,
            child.layers.len()
        ));
        for l in &child.layers {
            tree.push_str(&format!(
                " {} {} {} {} {} {}",
                l.id,
                l.x,
                l.y,
                u8::from(child.alpha_id(l.id).is_some()),
                u8::from(child.premultiplied(l.id)),
                u8::from(child.derived(l.id).is_some())
            ));
        }
        canvas = child;
    }
    if !tree.is_empty() {
        fs::write("nested.rust", tree).unwrap();
    }
}

macro_rules! probe {
    ($codec:ident,$args:ident) => {{
        use $codec as codec;
        let bits = $args[4].parse().unwrap();
        if matches!($args[1].as_str(), "write" | "write-derived") {
            let chroma = $args[3].parse().unwrap();
            let encode = |image| codec::encode_planar(&image, codec::EncodeMode::Lossless).unwrap();
            if $args[1] == "write" {
                fixtures(chroma, bits, encode);
            } else {
                overlay_derived::fixtures(chroma, bits, encode);
            }
            return;
        }
        let file = fs::read("overlay.heif").unwrap();
        if $args[1] == "reject-miaf" {
            assert!(matches!(
                codec::decode(&file),
                Err(codec::DecodeError::Container(
                    heif_core::ItemError::Invalid("MIAF overlay inside overlay")
                ))
            ));
            return;
        }
        assert_eq!($args[1], "read");
        layout(&file);
        let decoder = codec::OverlayDecoder::new(&file, true).unwrap();
        let rgb = decoder.decode_rgb().unwrap();
        assert!(rgb.rgb == decoder.decode_rgb_with_threads(4).unwrap().rgb);
        assert!(rgb.rgb == codec::decode(&file).unwrap().rgb);
        fs::write("rgb8.rust", rgb.rgb).unwrap();
        if bits > 8 {
            let format = codec::WideFormat::RgbLe;
            let wide = decoder.decode_wide(format).unwrap();
            assert_eq!(wide.bit_depth, bits);
            assert_eq!((wide.width, wide.height), (rgb.width, rgb.height));
            assert!(wide.bytes == decoder.decode_wide_with_threads(format, 4).unwrap().bytes);
            assert!(wide.bytes == codec::decode_wide(&file, format).unwrap().bytes);
            fs::write("wide.rust", wide.bytes).unwrap();
        }
    }};
}

fn main() {
    let args: Vec<_> = env::args().collect();
    match args[2].as_str() {
        "heic" => probe!(heif_heic, args),
        "avif" => probe!(heif_avif, args),
        _ => panic!("invalid codec"),
    }
}
