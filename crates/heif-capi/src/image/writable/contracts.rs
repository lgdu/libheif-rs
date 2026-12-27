// SPDX-License-Identifier: LGPL-3.0-or-later
//! libheif 1.23.7 plane layout, storage, growth, crop and scale contracts.
use super::*;
use crate::image::{
    area::{heif_image_crop, heif_image_extract_area},
    components::Info,
    validation::{fill_channel, sample_bytes},
};

fn empty(cs: i32, ch: i32, w: i32, h: i32) -> Box<Image> {
    let mut out = ptr::null_mut();
    // SAFETY: out is writable and the creator transfers ownership on success.
    unsafe {
        assert_eq!(heif_image_create(w, h, cs, ch, &mut out).code, 0);
        Box::from_raw(out)
    }
}

fn add(img: &mut Image, channel: i32, w: i32, h: i32, depth: i32) {
    assert_eq!(
        heif_image_add_plane(Some(img), channel, w, h, depth).code,
        0
    );
}

fn image(cs: i32, ch: i32, depth: i32, channels: &[i32]) -> Box<Image> {
    let mut img = empty(cs, ch, 16, 8);
    for &c in channels {
        let (w, h) = subsampled(ch, c, 16, 8);
        add(&mut img, c, w as i32, h as i32, depth);
    }
    img
}

fn mono(w: i32, h: i32) -> Box<Image> {
    let mut img = empty(2, 0, w, h);
    add(&mut img, 0, w, h, 8);
    img
}

fn rows(img: &mut Image, c: i32, mut f: impl FnMut(usize, &mut [u8])) {
    let channel = img
        .channels
        .iter_mut()
        .find(|v| v.plane.channel == c)
        .unwrap();
    let p = &mut channel.plane;
    let width = p.width as usize * p.bits as usize / 8;
    for y in 0..p.height as usize {
        let i = channel.offset + y * channel.stride as usize;
        f(y, &mut p.pixels[i..i + width]);
    }
}

fn invalid(e: Error) {
    assert_eq!((e.code, e.subcode), (5, 2006));
}

fn mentions(e: Error, name: &str) {
    // SAFETY: validation returns a live static NUL-terminated message.
    let text = unsafe { std::ffi::CStr::from_ptr(e.message) }
        .to_str()
        .unwrap();
    assert!(text.contains(name), "{text:?} did not contain {name:?}");
}

#[test]
fn reject_oversized_cb() {
    let mut img = empty(0, 1, 12, 8);
    add(&mut img, 0, 12, 8, 8);
    invalid(heif_image_add_plane(Some(&mut img), 1, 32, 8, 8));
}

#[test]
fn reject_rounded_down_chroma() {
    let mut img = empty(0, 1, 13, 9);
    add(&mut img, 0, 13, 9, 8);
    for c in [1, 2] {
        invalid(heif_image_add_plane(Some(&mut img), c, 6, 4, 8));
    }
}

#[test]
fn ceil_subsampled_planes() {
    for (line, ch, w, h, cw, chh) in [
        (69, 1, 12, 8, 6, 4),
        (77, 1, 13, 9, 7, 5),
        (85, 2, 12, 8, 6, 8),
        (93, 3, 12, 8, 12, 8),
    ] {
        let mut img = empty(0, ch, w, h);
        add(&mut img, 0, w, h, 8);
        for c in [1, 2] {
            add(&mut img, c, cw, chh, 8);
        }
        eprintln!("p173 {line}={w}x{h}->{cw}x{chh}");
    }
}

#[test]
fn independent_depth_plane_dimensions() {
    let mut img = empty(0, 1, 12, 8);
    for (c, w, h) in [(0, 12, 8), (1, 6, 4), (2, 6, 4), (12, 5, 5)] {
        add(&mut img, c, w, h, 8);
    }
}

#[test]
fn packed_component_depth_contract() {
    for ch in 10..=15 {
        let n = 3 + (ch & 1);
        let wide = ch >= 12;
        let accept: &[i32] = if wide { &[9, 10, 12, 16] } else { &[8, n * 8] };
        let reject: &[i32] = if wide {
            &[1, 8, 17, 32, 64, 128]
        } else {
            &[1, 7, 9, 10, 16, 64, 128]
        };
        for &depth in accept {
            let img = image(1, ch, depth, &[10]);
            let p = &img.find(10).unwrap().plane;
            assert_eq!(p.range, if wide { depth } else { 8 });
            assert_eq!(p.bits, n * if wide { 16 } else { 8 });
        }
        for &depth in reject {
            let mut img = empty(1, ch, 16, 16);
            invalid(heif_image_add_plane(Some(&mut img), 10, 16, 16, depth));
        }
        let line = if wide { 159 } else { 135 };
        eprintln!("p173 {line}=chroma{ch}");
    }
    let mut custom = empty(3, 0, 16, 16);
    custom
        .add_extra(Info {
            channel: 0,
            width: 16,
            height: 16,
            kind: 0,
            format: 2,
            bits: 128,
        })
        .ok()
        .unwrap();
    assert_eq!(custom.components.extra[0].info.bits, 128);
    let img = image(3, 0, 128, &[0]);
    assert_eq!(img.find(0).unwrap().plane.bits, 128);
    eprintln!("p173 183=complex128");
    let img = empty(1, 10, 16, 16);
    assert!(img.find(10).is_none());
    eprintln!("p173 190=absent");
}

#[test]
fn reject_visible_width_shrink() {
    let mut img = mono(64, 8);
    invalid(heif_image_extend_to_size_fill_with_zero(
        Some(&mut img),
        1,
        8,
    ));
    assert_eq!((img.width, img.height), (64, 8));
}

#[test]
fn reject_visible_height_shrink() {
    let mut img = mono(8, 64);
    invalid(heif_image_extend_to_size_fill_with_zero(
        Some(&mut img),
        8,
        1,
    ));
    assert_eq!((img.width, img.height), (8, 64));
}

#[test]
fn grow_and_zero_new_pixels() {
    let mut img = mono(4, 4);
    rows(&mut img, 0, |_, r| r.fill(0xab));
    assert_eq!(
        heif_image_extend_to_size_fill_with_zero(Some(&mut img), 8, 8).code,
        0
    );
    assert_eq!((img.width, img.height), (8, 8));
    rows(&mut img, 0, |y, row| {
        for (x, &v) in row.iter().enumerate() {
            assert_eq!(v, if x < 4 && y < 4 { 0xab } else { 0 });
        }
    });
}

#[test]
fn unchanged_extent_is_valid() {
    let mut img = mono(8, 8);
    assert_eq!(
        heif_image_extend_to_size_fill_with_zero(Some(&mut img), 8, 8).code,
        0
    );
    assert_eq!((img.width, img.height), (8, 8));
}

fn reject_padding(w: i32, h: i32, x: i32, y: i32) {
    let mut img = mono(w, h);
    rows(&mut img, 0, |_, row| row.fill(0x5a));
    invalid(heif_image_extend_padding_to_size(Some(&mut img), x, y));
    assert_eq!((img.width, img.height), (w as u32, h as u32));
    let (p, stride, _, width, height) = img.plane(0).unwrap();
    assert_eq!((width, height), (img.width, img.height));
    assert_eq!(p[(height as usize - 1) * stride + width as usize - 1], 0x5a);
}

#[test]
fn padding_cannot_shrink_height() {
    reject_padding(64, 128, 128, 64);
}
#[test]
fn padding_cannot_shrink_width() {
    reject_padding(128, 64, 64, 128);
}
#[test]
fn padding_rejects_negative_dimensions() {
    reject_padding(64, 64, -1, 64);
    reject_padding(64, 64, 64, -1);
}

#[test]
fn extend_padding_preserves_visible_plane() {
    let mut img = mono(64, 64);
    rows(&mut img, 0, |y, row| {
        for (x, p) in row.iter_mut().enumerate() {
            *p = (x + y) as u8;
        }
    });
    for h in [64, 128] {
        assert_eq!(
            heif_image_extend_padding_to_size(Some(&mut img), 128, h).code,
            0
        );
        let (p, stride, _, w, height) = img.plane(0).unwrap();
        assert_eq!((img.width, img.height, w, height), (64, 64, 64, 64));
        for y in 0..h as usize {
            for x in 0..128 {
                assert_eq!(p[y * stride + x], (x.min(63) + y.min(63)) as u8);
            }
        }
    }
}

#[test]
fn scale_rejects_duplicate_channel() {
    let mut img = mono(4, 4);
    add(&mut img, 0, 4, 4, 16);
    assert_eq!(img.scale(8, 8).err().unwrap().code, 4);
}

#[test]
fn scale_rejects_short_alpha() {
    let mut img = mono(8, 8);
    add(&mut img, 6, 4, 4, 8);
    assert_eq!(img.scale(16, 16).err().unwrap().code, 4);
}

#[test]
fn scale_rejects_short_luma() {
    let mut img = empty(2, 0, 256, 256);
    add(&mut img, 0, 8, 8, 8);
    assert_eq!(img.scale(512, 512).err().unwrap().code, 4);
}

#[test]
fn nearest_alpha_and_luma() {
    let mut img = mono(2, 2);
    add(&mut img, 6, 2, 2, 8);
    for c in [0, 6] {
        rows(&mut img, c, |y, row| {
            for (x, p) in row.iter_mut().enumerate() {
                *p = (if c == 0 { 10 } else { 100 }) + 10 * (2 * y + x) as u8;
            }
        });
    }
    let mut scaled = img.scale(4, 4).ok().unwrap();
    for c in [0, 6] {
        let (_, _, _, w, h) = scaled.plane(c).unwrap();
        assert_eq!((w, h), (4, 4));
        rows(&mut scaled, c, |y, row| {
            for (x, &p) in row.iter().enumerate() {
                assert_eq!(
                    p,
                    (if c == 0 { 10 } else { 100 }) + 10 * (2 * (y / 2) + x / 2) as u8
                );
            }
        });
    }
}

#[test]
fn crop_rejects_short_plane() {
    let mut img = empty(2, 0, 8, 8);
    add(&mut img, 0, 4, 4, 8);
    assert_eq!(heif_image_crop(Some(&mut img), 0, 4, 0, 4).code, 4);
    assert_eq!((img.width, img.height), (8, 8));
}

#[test]
fn crop_center_pixels() {
    let mut img = mono(4, 4);
    rows(&mut img, 0, |y, row| {
        for (x, p) in row.iter_mut().enumerate() {
            *p = (4 * y + x) as u8;
        }
    });
    assert_eq!(heif_image_crop(Some(&mut img), 1, 1, 1, 1).code, 0);
    assert_eq!((img.width, img.height), (2, 2));
    rows(&mut img, 0, |y, row| assert_eq!(row, &[[5, 6], [9, 10]][y]));
}

#[test]
fn crop_chroma_dimensions() {
    let mut img = empty(0, 1, 4, 4);
    add(&mut img, 0, 4, 4, 8);
    for c in [1, 2] {
        add(&mut img, c, 2, 2, 8);
    }
    assert_eq!(heif_image_crop(Some(&mut img), 0, 2, 0, 2).code, 0);
    for c in 0..3 {
        let (_, _, _, w, h) = img.plane(c).unwrap();
        assert_eq!((w, h), if c == 0 { (2, 2) } else { (1, 1) });
    }
}

#[test]
fn extract_rejects_short_plane() {
    let mut img = empty(2, 0, 8, 8);
    add(&mut img, 0, 4, 4, 8);
    let mut out = ptr::null_mut();
    // SAFETY: live source, writable output and no external limits table.
    let e = unsafe { heif_image_extract_area(Some(&img), 0, 0, 4, 4, ptr::null(), &mut out) };
    assert_eq!(e.code, 4);
    assert!(out.is_null());
}

#[test]
fn fill_native_words_and_interleaved_components() {
    for (depth, value) in [
        (8, 0xa5),
        (10, 1023),
        (16, 0xffff),
        (24, 0xabcdef),
        (32, 0xffffffff),
        (48, 0xabcdef012345),
        (64, u64::MAX),
        (64, 0x0123456789abcdef),
    ] {
        let mut img = empty(3, 0, 5, 3);
        add(&mut img, 0, 5, 3, depth);
        rows(&mut img, 0, |_, row| {
            assert!(fill_channel(Some(row), depth, value).is_ok());
            for sample in row.chunks_exact(sample_bytes(depth)) {
                let mut v = [0u8; 8];
                let off = if cfg!(target_endian = "little") {
                    0
                } else {
                    8 - sample.len()
                };
                v[off..off + sample.len()].copy_from_slice(sample);
                assert_eq!(u64::from_ne_bytes(v), value);
            }
        });
    }
    let mut img = empty(1, 10, 5, 3);
    add(&mut img, 10, 5, 3, 8);
    rows(&mut img, 10, |_, row| {
        assert!(fill_channel(Some(row), 8, 0x7f).is_ok());
        assert_eq!(row, &[0x7f; 15]);
    });
    eprintln!("p173 74=RGB");
    assert!(fill_channel(Some(&mut [0; 16]), 128, 0).is_err());
    assert!(fill_channel(None, 8, 0).is_err());
    eprintln!("p173 88=128-missing");
}

#[test]
fn bytes_per_sample_for_all_depths() {
    for bits in -1..=128 {
        let expected = match bits {
            ..=0 => 0,
            1..=8 => 1,
            9..=16 => 2,
            17..=32 => 4,
            33..=64 => 8,
            _ => 16,
        };
        assert_eq!(sample_bytes(bits), expected);
    }
    let img = image(1, 3, 12, &[3, 4, 5]);
    let bytes = |c| img.plane(c).map_or(0, |p| sample_bytes(p.2));
    assert_eq!(bytes(3), 2);
    assert_eq!(bytes(6), 0);
    assert_eq!((3..=6).map(bytes).max(), Some(2));
}

#[test]
fn canonical_visual_layouts() {
    let cases: &[(i32, i32, i32, &[i32])] = &[
        (1, 3, 8, &[3, 4, 5]),
        (1, 3, 8, &[3, 4, 5, 6]),
        (1, 10, 8, &[10]),
        (1, 11, 8, &[10]),
        (1, 14, 10, &[10]),
        (1, 13, 12, &[10]),
        (0, 3, 8, &[0, 1, 2]),
        (0, 2, 8, &[0, 1, 2, 6]),
        (0, 1, 8, &[0, 1, 2]),
        (0, 1, 10, &[0, 1, 2, 6]),
        (0, 0, 8, &[0]),
        (2, 0, 8, &[0]),
        (2, 0, 8, &[0, 6]),
        (4, 0, 12, &[11]),
    ];
    for &(cs, ch, bits, channels) in cases {
        let mut img = image(cs, ch, bits, channels);
        img.colorspace = cs;
        assert!(img.check_plane_layout().is_ok());
    }
    let img = image(1, 3, 8, &[3, 4, 5, 65535, 65535]);
    assert!(img.check_plane_layout().is_ok());
    eprintln!("p173 122=unknown");
}

#[test]
fn noncanonical_visual_layouts() {
    let cases: &[(i32, i32, &[i32], &str)] = &[
        (1, 3, &[3, 4], "no B plane"),
        (0, 1, &[0, 1], "no Cr plane"),
        (1, 3, &[3, 4, 5, 12], "depth plane"),
        (2, 0, &[0, 1], "Cb plane"),
        (1, 3, &[3, 4, 5, 3], "more than one R plane"),
        (4, 0, &[11, 6], ""),
        (3, 0, &[0, 0, 0], "no defined plane layout"),
    ];
    for (line, &(cs, ch, channels, text)) in
        [132, 140, 147, 154, 161, 190, 203].into_iter().zip(cases)
    {
        let img = image(cs, ch, 8, channels);
        let e = img.check_plane_layout().err().unwrap();
        invalid(e);
        mentions(e, text);
        eprintln!("p173 {line}=cs{cs}-ch{ch}");
    }
    for (cs, ch) in [(1, 1), (0, 10)] {
        let mut img = image(1, 3, 8, &[3, 4, 5]);
        img.colorspace = cs;
        img.chroma = ch;
        assert!(img.check_plane_layout().is_err());
        eprintln!("p173 195=cs{cs}-ch{ch}");
    }
    let mut img = image(0, 1, 8, &[0]);
    invalid(heif_image_add_plane(Some(&mut img), 1, 16, 8, 8));
    for c in [1, 2] {
        add(&mut img, c, 8, 4, 8);
    }
    assert!(img.check_plane_layout().is_ok());
    eprintln!("p173 171=8x4");
}

#[test]
fn conversions_validate_source_before_no_op() {
    for (line, img) in [
        (221, image(1, 3, 8, &[3, 4])),
        (231, image(0, 1, 8, &[0, 1])),
        (240, image(3, 0, 8, &[0])),
    ] {
        let e = img.scale(16, 8).err().unwrap();
        assert_eq!((e.code, e.subcode), (4, 3001));
        eprintln!("p173 {line}=4/3001");
    }
    let img = image(1, 3, 8, &[3, 4, 5, 65535, 65535]);
    assert!(img.check_conversion_layout().is_ok());
    let out = img.scale(16, 8).ok().unwrap();
    assert!(out.find(65535).is_none());
    for ch in [3, 4, 5] {
        assert!(out.find(ch).is_some());
    }
    let input = crate::encode::pixels::collect(
        &img,
        &[4, 5, 3],
        3,
        heif_core::Nclx {
            matrix: 0,
            ..heif_pixels::ENCODE_COLOR
        },
    )
    .ok()
    .unwrap();
    let native = crate::decode::output::Native::new(input);
    // SAFETY: null requests default settings.
    let opt = unsafe { crate::options::Settings::read(ptr::null(), "dav1d", true, false) }
        .ok()
        .unwrap();
    let rgb = crate::decode::output::render(native.view(), None, false, 1, 10, &opt, true).unwrap();
    assert_eq!(rgb.planes.len(), 1);
    assert_eq!(rgb.planes[0].channel, 10);
    eprintln!("p173 252=unknown");
}

#[test]
fn unsigned_sample_limits_and_byte_order() {
    for bits in [9, 10, 12, 15] {
        let mut img = image(0, 1, bits, &[0, 1, 2]);
        for c in 0..3 {
            rows(&mut img, c, |_, row| {
                assert!(fill_channel(Some(row), bits, (1 << bits) - 1).is_ok())
            });
        }
        assert!(img.check_sample_value_ranges().is_ok());
        rows(&mut img, 2, |_, r| {
            r.last_chunk_mut::<2>()
                .unwrap()
                .copy_from_slice(&(1u16 << bits).to_ne_bytes())
        });
        let e = img.check_sample_value_ranges().err().unwrap();
        invalid(e);
        mentions(e, "Cr");
        eprintln!("p173 279={bits}");
    }
    for depth in [8, 16] {
        let mut img = image(1, 3, depth, &[3, 4, 5]);
        for c in 3..=5 {
            rows(&mut img, c, |_, r| r.fill(255));
        }
        assert!(img.check_sample_value_ranges().is_ok());
        eprintln!("p173 300={depth}");
    }
    let mut img = image(2, 0, 4, &[0]);
    for v in [15, 16] {
        rows(&mut img, 0, |_, r| r.fill(v));
        assert_eq!(img.check_sample_value_ranges().is_ok(), v == 15);
        eprintln!("p173 311={v}");
    }
    let mut img = image(1, 3, 10, &[3, 4, 5, 6]);
    for c in 3..=6 {
        rows(&mut img, c, |_, row| {
            assert!(fill_channel(Some(row), 10, 1023).is_ok())
        });
    }
    assert!(img.check_sample_value_ranges().is_ok());
    rows(&mut img, 6, |_, r| {
        r[..2].copy_from_slice(&1024u16.to_ne_bytes())
    });
    mentions(img.check_sample_value_ranges().err().unwrap(), "alpha");
    eprintln!("p173 319=1024");
    for ch in 12..=15 {
        let mut img = image(1, ch, 10, &[10]);
        let word = |v: u16| {
            if ch <= 13 {
                v.to_be_bytes()
            } else {
                v.to_le_bytes()
            }
        };
        rows(&mut img, 10, |_, r| {
            for w in r.chunks_exact_mut(2) {
                w.copy_from_slice(&word(1023));
            }
        });
        assert!(img.check_sample_value_ranges().is_ok());
        rows(&mut img, 10, |_, r| {
            r.last_chunk_mut::<2>()
                .unwrap()
                .copy_from_slice(&word(1024))
        });
        assert!(img.check_sample_value_ranges().is_err());
        eprintln!("p173 332=chroma{ch}");
    }
    let mut img = empty(3, 0, 16, 8);
    for format in [3, 0] {
        img.add_extra(Info {
            channel: 0,
            width: 16,
            height: 8,
            kind: 0,
            format,
            bits: 12,
        })
        .ok()
        .unwrap();
        img.components
            .extra
            .last_mut()
            .unwrap()
            .bytes_mut()
            .fill(255);
        assert_eq!(img.check_sample_value_ranges().is_ok(), format == 3);
        eprintln!("p173 364=format{format}");
    }
}
