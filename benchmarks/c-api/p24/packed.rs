// SPDX-License-Identifier: LGPL-3.0-or-later
//! Generate uncompressed stills only in the ephemeral client directory.
use heif_core::{
    PrimaryItem,
    uncompressed::{Compression, Image, Layout, Units},
};
use std::fs;

fn store(name: &str, mode: &str, img: &Image, data: Vec<u8>) {
    let item = PrimaryItem::parse(&data).unwrap();
    assert_eq!(Image::decode(&data).unwrap(), *img);
    let key = format!("packed-{name}-{mode}");
    fs::write(format!("{key}.bin"), item.data.as_ref()).unwrap();
    fs::write(format!("{key}.heif"), &data).unwrap();
    println!("{name},{mode},{}", item.unc_c.unwrap()[0]);
}

fn series(name: &str, mut l: Layout, short: bool) {
    for tiled in [false, true] {
        if tiled {
            l.row_align = 16;
            l.columns = 2;
            l.rows = 2;
        }
        let mut img = l.blank(48, 8).unwrap();
        for (component, plane) in l.components.iter().zip(&mut img.planes) {
            for (i, dst) in plane.chunks_exact_mut(component.bytes()).enumerate() {
                let n = ((i * 73 + usize::from(component.kind) * 297 + 3)
                    & ((1 << component.depth) - 1)) as u16;
                dst.copy_from_slice(&n.to_le_bytes()[..component.bytes()]);
            }
        }
        if !tiled {
            if short {
                store(name, "short", &img, img.encode().unwrap());
            }
            store(
                name,
                "long",
                &img,
                img.encode_with_short_form(false).unwrap(),
            );
        } else {
            store(name, "tiled", &img, img.encode().unwrap());
            for (mode, method, units) in [
                ("deflate", Compression::Deflate, Units::Image),
                ("zlib", Compression::Zlib, Units::Tile),
                ("brotli", Compression::Brotli, Units::Row),
            ] {
                store(
                    name,
                    mode,
                    &img,
                    img.encode_compressed(method, units).unwrap(),
                );
            }
        }
    }
}

fn main() {
    for p in [
        b"2vuy", b"yuv2", b"yvyu", b"vyuy", b"yuv1", b"y210", b"v210", b"v410",
    ] {
        let mut cfg = [1, 0, 0, 0, 0, 0, 0, 0];
        cfg[4..].copy_from_slice(p);
        series(
            std::str::from_utf8(p).unwrap(),
            Layout::parse(None, &cfg).unwrap(),
            true,
        );
    }
    for (name, mut layout, size, le, reverse, pad) in [
        ("mono10", Layout::mono(10), 4, false, false, false),
        ("mono12", Layout::mono(12), 8, true, true, true),
        ("one10", Layout::mono(10), 2, true, false, false),
        ("rgb10", Layout::rgb(10, false), 4, false, false, false),
        ("rgb8", Layout::rgb(8, false), 4, true, true, false),
        ("rgb5", Layout::rgb(5, false), 3, false, false, true),
    ] {
        layout.block_size = size;
        layout.block_little_endian = le;
        layout.block_reversed = reverse;
        layout.block_pad_lsb = pad;
        series(name, layout, false);
    }
}
