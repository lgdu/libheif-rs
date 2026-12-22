// SPDX-License-Identifier: LGPL-3.0-or-later
use heif_core::Nclx;
use heif_pixels::{Format, Image, MAX_PIXELS, PixelError, PlanarImage, PlanarInfo};

const COLOR: Nclx = Nclx {
    primaries: 1,
    transfer: 1,
    matrix: 1,
    full_range: false,
};

const FORMATS: [Format; 12] = [
    Format::I400,
    Format::I400p10,
    Format::I400p12,
    Format::I420,
    Format::I420p10,
    Format::I420p12,
    Format::I422,
    Format::I422p10,
    Format::I422p12,
    Format::I444,
    Format::I444p10,
    Format::I444p12,
];

fn planar(width: u32, height: u32, format: Format) -> PlanarImage {
    let size = PlanarInfo::required_bytes(width, height, format).unwrap();
    let mut bytes = vec![0; size];
    let mask = (1u16 << format.bit_depth()) - 1;
    for (i, sample) in bytes
        .chunks_exact_mut(format.bytes_per_sample())
        .enumerate()
    {
        let value = mask - ((i as u16).wrapping_mul(773) & mask);
        sample.copy_from_slice(&value.to_le_bytes()[..sample.len()]);
    }
    PlanarImage {
        width,
        height,
        source_color: COLOR,
        format,
        bytes,
    }
}

fn rgb(width: u32, height: u32) -> Image {
    let rgb = (0..width * height * 3)
        .map(|i| (i * 53 + i / 7) as u8)
        .collect();
    Image {
        width,
        height,
        source_color: COLOR,
        rgb,
    }
}

// libheif v1.23.7 tests/scale_plane_checks.cc:97. Use packed plane
// offsets and verify the pixels as well as the 8x8 Y and 4x4 Cb extents.
#[test]
fn upstream_well_formed_420() {
    let image = planar(4, 4, Format::I420);
    let scaled = image.scale(8, 8).unwrap();
    assert_eq!(
        (scaled.width, scaled.height, scaled.format),
        (8, 8, Format::I420)
    );
    assert_eq!(scaled.bytes.len(), 64 + 16 + 16);
    for (src, dst, width) in [(0, 0, 8), (16, 64, 4), (20, 80, 4)] {
        for y in 0..width {
            for x in 0..width {
                let index = src + (y / 2) * (width / 2) + x / 2;
                assert_eq!(scaled.bytes[dst + y * width + x], image.bytes[index]);
            }
        }
    }
}

#[test]
fn odd_chroma_uses_luma_ratios_and_keeps_low_bits() {
    for format in FORMATS {
        let image = planar(5, 3, format);
        let b = format.bytes_per_sample();
        for (width, height) in [(8, 6), (3, 5), (5, 3), (5, 2), (1, 1)] {
            let scaled = image.scale(width, height).unwrap();
            assert_eq!(scaled.source_color, COLOR);
            assert_eq!(
                (scaled.width, scaled.height, scaled.format),
                (width, height, format)
            );
            let mut expected = Vec::new();
            let mut start = 0;
            for p in 0..format.plane_count() {
                let (dx, dy) = if p == 0 {
                    (1, 1)
                } else {
                    (
                        format.chroma_divisor() as u32,
                        format.chroma_divisor_y() as u32,
                    )
                };
                let cols = image.width.div_ceil(dx);
                for y in 0..height.div_ceil(dy) {
                    for x in 0..width.div_ceil(dx) {
                        let i = (y * 3 / height) * cols + x * 5 / width;
                        let offset = start + i as usize * b;
                        expected.extend_from_slice(&image.bytes[offset..offset + b]);
                    }
                }
                start += (cols * image.height.div_ceil(dy)) as usize * b;
            }
            assert_eq!(scaled.bytes, expected, "{format:?} {width}x{height}");
        }
    }
}

#[test]
fn rgb8_keeps_triplets_and_large_coordinate_products() {
    for (w, h, tw, th) in [
        (1, 1, 7, 9),
        (7, 5, 3, 2),
        (3, 2, 5, 7),
        (100_003, 1, 103_007, 1),
        (1, 100_003, 1, 103_007),
    ] {
        let src = rgb(w, h);
        let dst = src.scale(tw, th).unwrap();
        assert_eq!((dst.width, dst.height, dst.source_color), (tw, th, COLOR));
        assert_eq!(dst.rgb.len(), (tw * th * 3) as usize);
        for y in 0..th {
            for x in 0..tw {
                let iy = y as u64 * u64::from(h) / u64::from(th);
                let ix = x as u64 * u64::from(w) / u64::from(tw);
                let offset = (iy * u64::from(w) + ix) as usize * 3;
                let out = (y * tw + x) as usize * 3;
                assert_eq!(&dst.rgb[out..out + 3], &src.rgb[offset..offset + 3]);
            }
        }
    }
}

#[test]
fn rejects_invalid_geometry_and_storage_before_scaling() {
    let mut color = rgb(1, 1);
    let mut mono = planar(1, 1, Format::I400);
    for (w, h) in [(0, 3), (5, 0), (MAX_PIXELS + 1, 1), (u32::MAX, 2)] {
        assert!(matches!(color.scale(w, h), Err(PixelError::Limit)));
        assert!(matches!(mono.scale(w, h), Err(PixelError::Limit)));
        color.width = w;
        color.height = h;
        mono.width = w;
        mono.height = h;
        assert!(matches!(color.scale(1, 1), Err(PixelError::Limit)));
        assert!(matches!(mono.scale(1, 1), Err(PixelError::Limit)));
        color = rgb(1, 1);
        mono = planar(1, 1, Format::I400);
    }
    color.rgb.pop();
    assert!(matches!(color.scale(1, 1), Err(PixelError::Layout)));
    for format in FORMATS {
        let mut image = planar(5, 3, format);
        if format.bit_depth() > 8 {
            // Even a sample skipped by downscaling must be valid.
            *image.bytes.last_mut().unwrap() |= 1 << (format.bit_depth() - 8);
            assert!(matches!(image.scale(1, 1), Err(PixelError::Layout)));
            image = planar(5, 3, format);
        }
        image.bytes.push(0);
        assert!(matches!(image.scale(1, 1), Err(PixelError::Layout)));
        image.bytes.pop();
        image.bytes.pop();
        assert!(matches!(image.scale(1, 1), Err(PixelError::Layout)));
    }
}

// Port the geometry of tests/scale_plane_checks.cc:82. The Rust layout
// has no per-plane dimensions, so the mismatch appears as a short buffer.
#[test]
fn upstream_mismatched_luma_size() {
    let mut image = planar(8, 8, Format::I400);
    image.width = 256;
    image.height = 256;
    assert!(matches!(image.scale(512, 512), Err(PixelError::Layout)));
}

// Run after benchmarks/libheif/build.sh:
// cargo test --locked -p heif-pixels --test scale -- --ignored
#[test]
#[ignore = "requires the pinned libheif reference build and a C compiler"]
fn compare_libheif_scale_image() {
    use std::io::Write;
    use std::path::Path;
    use std::process::{Command, Stdio};
    use std::{env, fs};

    let install = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/libheif-bench/install");
    let scratch = env::temp_dir().join(format!("heif-scale-{}", std::process::id()));
    fs::create_dir(&scratch).unwrap();
    let exe = scratch.join("reference");
    let status = Command::new("cc")
        .args(["-std=c11", "-Wall", "-Werror", "tests/scale_reference.c"])
        .arg("-I")
        .arg(install.join("include"))
        .arg("-L")
        .arg(install.join("lib"))
        .arg(format!("-Wl,-rpath,{}", install.join("lib").display()))
        .args(["-lheif", "-o"])
        .arg(&exe)
        .status()
        .unwrap();
    assert!(status.success());
    for (w, h, tw, th) in [
        (1, 1, 9, 8),
        (4, 4, 8, 8),
        (5, 3, 8, 6),
        (8, 6, 5, 3),
        (5, 3, 5, 3),
        (7, 11, 1, 1),
        (9, 5, 9, 17),
        (129, 97, 67, 111),
    ] {
        let compare = |layout: u8, depth: u8, src: &[u8], dst: &[u8]| {
            let mut child = Command::new(&exe)
                .args([u32::from(layout), u32::from(depth), w, h, tw, th].map(|n| n.to_string()))
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .spawn()
                .unwrap();
            child.stdin.take().unwrap().write_all(src).unwrap();
            let result = child.wait_with_output().unwrap();
            let case = format!("{layout}/{depth} {w}x{h} -> {tw}x{th}");
            assert!(result.status.success(), "{case} failed: {}", result.status);
            assert!(result.stdout == dst, "{case} visible samples differ");
        };
        let image = rgb(w, h);
        compare(4, 8, &image.rgb, &image.scale(tw, th).unwrap().rgb);
        for format in FORMATS {
            let image = planar(w, h, format);
            let scaled = image.scale(tw, th).unwrap();
            compare(
                format.chroma_id(),
                format.bit_depth(),
                &image.bytes,
                &scaled.bytes,
            );
        }
    }
    fs::remove_file(&exe).unwrap();
    fs::remove_dir(scratch).unwrap();
}

#[test]
fn thumbnail_bound_and_even_rounding() {
    for (w, h, tw, th) in [(192, 144, 96, 72), (144, 192, 72, 96), (99, 99, 96, 96)] {
        let src = rgb(w, h);
        assert!(src.thumbnail(w.max(h)).unwrap().is_none());
        let thumb = src.thumbnail(97).unwrap().unwrap();
        assert_eq!((thumb.width, thumb.height), (tw, th));
        assert_eq!(thumb.rgb, src.scale(tw, th).unwrap().rgb);
        assert!(src.thumbnail(1).is_err());
    }
    assert!(rgb(1, 500).thumbnail(32).is_err());
    let mut broken = rgb(2, 2);
    broken.rgb.pop();
    assert!(broken.thumbnail(40).is_err());
}
