// SPDX-License-Identifier: LGPL-3.0-or-later
//! Compare explicitly selected prefixes with complete-packet dav1d output.
use heif_avif::decode_indexed_layer;
use heif_core::ImageIndex;
use std::{
    env, fs,
    io::{BufRead, Write},
    path::Path,
    process::{Command, Stdio},
};

fn main() {
    let mut args = env::args_os().skip(1);
    let reference = args.next().expect("path to dav1d layer reference");
    let root = args.next().expect("official AVIF fixture root");
    let pyramid = fs::read(Path::new(&root).join("libavif/tests/data/pyramid_pymd.avif")).unwrap();
    let index = ImageIndex::parse(&pyramid).unwrap();
    let groups = index.pyramids().unwrap();
    assert_eq!(groups.len(), 1);
    let id = groups[0].id;
    for (side, chosen) in [(127, 1), (129, 2), (257, 3), (1024, 3)] {
        assert_eq!(
            index.select_pyramid_layer(id, (side, side)).unwrap().id,
            chosen
        );
    }
    let mut items = 0;
    let mut pictures = 0;
    println!("file,item,layer,point,index,prefix_bytes,width,height,plane_bytes,comparison");
    for path in [
        "av1-avif/testFiles/Apple/multilayer_examples/animals_00_multilayer_a1lx.avif",
        "av1-avif/testFiles/Apple/multilayer_examples/animals_00_multilayer_grid_a1lx.avif",
        "av1-avif/testFiles/Xiph/abandoned_filmgrain.avif",
        "av1-avif/testFiles/Xiph/fruits_2layer_thumbsize.avif",
        "av1-avif/testFiles/Xiph/tiger_3layer_1res.avif",
        "av1-avif/testFiles/Xiph/tiger_3layer_3res.avif",
        "libavif/tests/data/draw_points_idat_progressive.avif",
        "libavif/tests/data/draw_points_idat_progressive_metasize0.avif",
        "libavif/tests/data/white_1x1_a1lx_progressive.avif",
    ] {
        let data = fs::read(Path::new(&root).join(path)).unwrap();
        let index = ImageIndex::parse(&data).unwrap();
        for image in index.images().filter(|im| &im.kind == b"av01") {
            let id = image.id;
            let Some(raw) = index.av1_layers(id).unwrap() else {
                continue;
            };
            let item = index.resolve(id).unwrap();
            let checked = raw.checked(&item.data).unwrap();
            let mode = if raw == checked {
                "sizes"
            } else {
                "cumulative"
            };
            let config = &item.av1_config.unwrap()[4..];
            let mut oracle = Command::new(&reference)
                .arg((config.len() + item.data.len()).to_string())
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .spawn()
                .unwrap();
            let mut input = oracle.stdin.take().unwrap();
            input.write_all(config).unwrap();
            input.write_all(&item.data).unwrap();
            drop(input);
            let output = oracle.wait_with_output().unwrap();
            assert!(
                output.status.success(),
                "reference failed for {path} item {id}"
            );
            let mut bytes = output.stdout.as_slice();
            for layer in 0..checked.lengths().len() as u8 {
                let mut line = String::new();
                bytes.read_line(&mut line).unwrap();
                let values: Vec<_> = line
                    .split_whitespace()
                    .map(|s| s.parse::<u32>().unwrap())
                    .collect();
                let [pos, point, w, h]: [u32; 4] = values.try_into().unwrap();
                assert_eq!(pos, u32::from(layer));
                let prefix = checked.prefix_len(layer).unwrap();
                let selected = decode_indexed_layer(&data, id, layer, point as u8, (w, h), 2)
                    .unwrap_or_else(|e| {
                        panic!("{path} item {id} layer {layer}, point {point} {w}x{h}: {e:?}")
                    });
                let n = selected.bytes.len();
                let (expected, rest) = bytes.split_at(n);
                assert!(expected == selected.bytes, "{path} item {id} layer {layer}");
                bytes = rest;
                println!("{path},{id},{layer},{point},{mode},{prefix},{w},{h},{n},same");
                pictures += 1;
            }
            assert!(bytes.is_empty());
            items += 1;
        }
    }
    assert_eq!((items, pictures), (14, 29));
}
