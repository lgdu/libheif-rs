// SPDX-License-Identifier: LGPL-3.0-or-later
//! Ports from libheif 1.23.7 duplicate_alpha_channel.cc and pixelimage_overlay.cc.
use super::*;

fn blank(side: u32, bits: i32, count: usize) -> Raster {
    Raster::blank((side, side), bits, count).ok().unwrap()
}

#[test]
fn duplicate_alpha_does_not_consume_source() {
    let mut dst = blank(4, 8, 1);
    let mut first = blank(4, 8, 1);
    let mut second = blank(4, 10, 1);
    dst.attach(&mut first).ok().unwrap();
    assert!(dst.alpha());
    assert_eq!(dst.depth(1), 8);
    assert_eq!(dst.attach(&mut second).err().unwrap().code, 2);
    assert_eq!(dst.depth(1), 8);
    assert_eq!(second.planes.len(), 1);
    // Isolate duplication from the sample depth mismatch.
    assert_eq!(dst.attach(&mut blank(4, 8, 1)).err().unwrap().code, 2);
}

fn irregular(rgb: bool, color: u32, alpha: u32) -> Image {
    let mut planes = Vec::new();
    let mut plane = |channel, n| {
        planes.push(Plane {
            channel,
            width: n,
            height: n,
            bits: 8,
            range: 8,
            pixels: vec![100; (n * n) as usize],
        })
    };
    if rgb {
        for c in 3..=5 {
            plane(c, color);
        }
    } else {
        plane(0, color);
    }
    if alpha != 0 {
        plane(6, alpha);
    }
    let mut image = Image::new(Output {
        colorspace: if rgb { 1 } else { 2 },
        chroma: if rgb { 3 } else { 0 },
        nclx: None,
        premultiplied: false,
        planes,
    })
    .unwrap();
    image.width = 4;
    image.height = 4;
    image
}

#[test]
fn overlay_mono_rejects_short_alpha() {
    let err = Raster::from_image(irregular(false, 4, 2)).err().unwrap();
    assert_eq!(err.code, 4);
}

#[test]
fn overlay_mono_opaque() {
    let mut canvas = blank(2, 8, 1);
    let mut layer = blank(2, 8, 2);
    layer.planes[0].fill(200);
    layer.planes[1].fill(255);
    canvas.overlay(&layer, 0, 0).ok().unwrap();
    assert_eq!(canvas.planes[0], [200; 4]);
}

#[test]
fn overlay_checks_every_plane_before_blending() {
    let mut canvas = blank(8, 8, 3);
    for p in &mut canvas.planes {
        p.fill(100);
    }
    let blend = |canvas: &mut Raster, color, alpha| {
        let layer = Raster::from_image(irregular(true, color, alpha))?;
        canvas.overlay(&layer, 0, 0)
    };
    blend(&mut canvas, 4, 4).ok().unwrap();
    eprintln!("p173 276=4x4");
    for (line, color, alpha) in [(281, 64, 4), (289, 64, 0), (295, 4, 2), (301, 4, 64)] {
        assert_eq!(blend(&mut canvas, color, alpha).err().unwrap().code, 4);
        assert!(canvas.planes.iter().flatten().all(|v| *v == 100));
        eprintln!("p173 {line}=color{color}-alpha{alpha}");
    }
}

const OFFSETS: &[(i32, i32)] = &[
    (2, 3),
    (0, 0),
    (-1, -1),
    (-3, -2),
    (-4, 0),
    (0, -3),
    (-4, 3),
    (3, -3),
    (6, 5),
    (7, 7),
    (-2, 6),
    (5, -1),
    (-5, 0),
    (0, -4),
    (8, 0),
    (0, 8),
    (-5, -4),
    (8, 8),
    (i32::MIN, 0),
    (0, i32::MIN),
    (i32::MIN, i32::MIN),
    (i32::MAX, 0),
    (0, i32::MAX),
    (i32::MAX, i32::MAX),
    (i32::MIN, i32::MAX),
];

fn value(c: usize, x: u32, y: u32, bits: i32) -> u32 {
    let i = 16 * y + x;
    (([1 + i, 200 - i, 128 + i][c] * 257) ^ 0x5a) >> (16 - bits)
}

fn alpha(x: u32, y: u32, bits: i32) -> u32 {
    let max = (1 << bits) - 1;
    [0, max, max / 3][((x + y) % 3) as usize]
}

fn source(bits: i32, ab: i32) -> Raster {
    let mut r = Raster::blank_depths((5, 4), bits, if ab == 0 { 3 } else { 4 }, ab.max(1))
        .ok()
        .unwrap();
    for y in 0..4 {
        for x in 0..5 {
            let i = (5 * y + x) as usize;
            for c in 0..3 {
                r.put(c, i, value(c, x, y, bits));
            }
            if ab != 0 {
                r.put(3, i, alpha(x, y, ab));
            }
        }
    }
    r
}

#[test]
fn overlay_independent_alpha_precision_and_clipping() {
    for (bits, ab) in [
        (10, 0),
        (12, 0),
        (16, 0),
        (10, 10),
        (12, 12),
        (16, 16),
        (10, 8),
        (16, 8),
        (8, 16),
        (8, 10),
        (12, 16),
        (16, 9),
        (8, 1),
        (16, 1),
    ] {
        let layer = source(bits, ab);
        let bg = (100 * 257 + 77) >> (16 - bits);
        for &(dx, dy) in OFFSETS {
            let mut dst = blank(8, bits, 3);
            for c in 0..3 {
                for i in 0..64 {
                    dst.put(c, i, bg);
                }
            }
            dst.overlay(&layer, dx, dy).ok().unwrap();
            assert_eq!(dst.bits, bits);
            for i in 0..64 {
                let x = (i % 8) as i64 - i64::from(dx);
                let y = (i / 8) as i64 - i64::from(dy);
                for c in 0..3 {
                    let mut expected = u64::from(bg);
                    if (0..5).contains(&x) && (0..4).contains(&y) {
                        let v = u64::from(value(c, x as u32, y as u32, bits));
                        expected = if ab == 0 {
                            v
                        } else {
                            let a = u64::from(alpha(x as u32, y as u32, ab));
                            let max = (1u64 << ab) - 1;
                            (v * a + expected * (max - a)) / max
                        };
                    }
                    assert_eq!(u64::from(dst.pixel(c, i)), expected);
                }
            }
        }
    }
}

#[test]
fn overlay_clamps_alpha() {
    for bits in [8, 16] {
        let mut dst = blank(8, bits, 3);
        let mut layer = source(bits, 10);
        layer.planes[3].fill(255);
        dst.overlay(&layer, 0, 0).ok().unwrap();
        for y in 0..4 {
            for x in 0..5 {
                for c in 0..3 {
                    assert_eq!(dst.pixel(c, (8 * y + x) as usize), value(c, x, y, bits));
                }
            }
        }
    }
}

#[test]
fn overlay_rejects_incompatible_storage() {
    for (line, canvas, bits, ab) in [
        (535, 8, 10, 0),
        (535, 8, 16, 0),
        (544, 16, 8, 0),
        (544, 16, 8, 8),
        (553, 12, 10, 0),
    ] {
        let mut dst = blank(8, canvas, 3);
        assert_eq!(dst.overlay(&source(bits, ab), 0, 0).err().unwrap().code, 4);
        assert!(dst.planes.iter().flatten().all(|v| *v == 0));
        eprintln!("p173 {line}=dst{canvas}-src{bits}-alpha{ab}");
    }
    assert_eq!(Raster::blank((8, 8), 32, 3).err().unwrap().code, 4);
    eprintln!("p173 560=32");
    assert_eq!(
        Raster::blank_depths((5, 4), 8, 4, 32).err().unwrap().code,
        4
    );
    eprintln!("p173 566=32");
    for ch in [0, 3] {
        use heif_core::uncompressed::{Layout, SampleFormat};
        let mut layout = Layout::rgb(16, true);
        layout.components[ch].format = SampleFormat::Signed;
        let raw = layout.blank(5, 4).unwrap();
        let image = crate::image::unci::from_raw(raw, 99, 99).ok().unwrap();
        assert_eq!(Raster::from_image(image).err().unwrap().code, 4);
        eprintln!("p173 573=signed{ch}");
    }
}
