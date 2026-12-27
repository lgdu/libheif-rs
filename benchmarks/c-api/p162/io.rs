// SPDX-License-Identifier: LGPL-3.0-or-later
use super::*;

#[cfg(oracle_io)]
unsafe extern "C" {
    fn input_orientation(input: *mut c_void) -> i32;
    fn read_orientation(p: *const u8, n: u32) -> i32;
    fn set_orientation(p: *mut u8, n: u32, orientation: u16);
    fn set_size(p: *mut u8, n: u32);
}

fn raster(
    name: &str,
    bits: i32,
    layout: (heif_colorspace, heif_chroma),
    check_pixels: impl Fn(&Image),
) {
    let png = name.ends_with(".png");
    let filename = file(&format!("heifio/{name}"));
    #[cfg(oracle_io)]
    let (_owner, img, rotation) = {
        // SAFETY: Input owns the returned image. Keep that owner alive while
        // all planes are inspected and avoid dropping its borrowed pointer.
        unsafe {
            let mut p = null_mut();
            let raw = load_io(filename.as_ptr(), bits, png, &mut p);
            assert!(!raw.is_null() && !p.is_null(), "{name}");
            (
                Input(raw),
                std::mem::ManuallyDrop::new(Image(p)),
                input_orientation(raw),
            )
        }
    };
    #[cfg(not(oracle_io))]
    let (img, rotation) = {
        use std::os::unix::ffi::OsStrExt;
        let data = std::fs::read(std::ffi::OsStr::from_bytes(filename.to_bytes())).unwrap();
        if png {
            (import::png(&data, bits), 1)
        } else {
            (import::tiff(&data), import::orientation(&data))
        }
    };
    // SAFETY: the owned or borrowed image is live throughout the queries.
    unsafe {
        assert_eq!(heif_image_get_colorspace(img.0), layout.0);
        assert_eq!(heif_image_get_chroma_format(img.0), layout.1);
    }
    if png {
        assert_eq!(img.size(), (8, 4));
    } else {
        assert_eq!(rotation, heif_orientation_normal as i32);
    }
    check_pixels(&img);
    // Persist only active samples, in Y + A or packed channel order. The
    // driver compares digests to an independent upstream heifio replay.
    let (w, h) = img.size();
    let mut pixels = vec![];
    for c in [heif_channel_Y, heif_channel_Alpha, heif_channel_interleaved] {
        // SAFETY: read-only calls on the same live image.
        unsafe {
            if heif_image_has_channel(img.0, c) != 0 {
                let bytes = heif_image_get_bits_per_pixel(img.0, c) as usize / 8;
                assert!((1..=8).contains(&bytes));
                pixels.extend(img.plane(c, w as usize, h as usize, bytes));
            }
        }
    }
    std::fs::write("io.bin", pixels).unwrap();
}

#[test]
fn pngdecode_56_gray_alpha_16() {
    raster("gray_alpha16.png", 16, MONO, |img| {
        for chan in [heif_channel_Y, heif_channel_Alpha] {
            let samples = img.plane(chan, 8, 4, 2);
            for (i, p) in samples.chunks_exact(2).enumerate() {
                let (x, y) = ((i % 8) as u16, (i / 8) as u16);
                assert_eq!(
                    u16::from_ne_bytes([p[0], p[1]]),
                    if chan == heif_channel_Y {
                        4096 * x + y
                    } else {
                        8192 * x + 256 * y
                    }
                );
            }
        }
    });
}
fn trns(name: &str, bits: i32, gray: bool, palette: bool) {
    let wide = bits == 16;
    let layout = if gray {
        MONO
    } else {
        (
            heif_colorspace_RGB,
            if wide {
                heif_chroma_interleaved_RRGGBBAA_LE
            } else {
                heif_chroma_interleaved_RGBA
            },
        )
    };
    raster(name, bits, layout, |img| {
        let channel = if gray {
            heif_channel_Alpha
        } else {
            heif_channel_interleaved
        };
        let bytes = if gray { 1 } else { 4 } * (bits as usize / 8);
        for (i, p) in img
            .plane(channel, 8, 4, bytes)
            .chunks_exact(bytes)
            .enumerate()
        {
            let (x, y) = (i % 8, i / 8);
            let expected = if (x + y) % 3 == 0 {
                0
            } else if palette && x % 2 == 0 {
                128
            } else if wide {
                65535
            } else {
                255
            };
            let v = if wide {
                u16::from_le_bytes([p[bytes - 2], p[bytes - 1]])
            } else {
                u16::from(p[bytes - 1])
            };
            assert_eq!(v, expected);
        }
    });
}
#[test]
fn pngdecode_85_rgb() {
    trns("rgb8_trns.png", 8, false, false)
}
#[test]
fn pngdecode_99_rgb16() {
    trns("rgb16_trns.png", 16, false, false)
}
#[test]
fn pngdecode_114_gray() {
    trns("gray8_trns.png", 8, true, false)
}
#[test]
fn pngdecode_129_gray16() {
    trns("gray16_trns.png", 16, true, false)
}
#[test]
fn pngdecode_145_palette() {
    trns("palette_trns.png", 8, false, true)
}

fn tiff(name: &str, samples: i32) {
    let (layout, width, height, c) = match samples {
        1 => (MONO, 128, 64, heif_channel_Y),
        3 => (RGB, 32, 10, heif_channel_interleaved),
        _ => (
            (heif_colorspace_RGB, heif_chroma_interleaved_RGBA),
            32,
            10,
            heif_channel_interleaved,
        ),
    };
    raster(name, 10, layout, |img| {
        // SAFETY: read-only queries while the image owner lives.
        unsafe {
            assert_eq!(heif_image_get_bits_per_pixel(img.0, c), samples * 8);
            assert_eq!(heif_image_get_bits_per_pixel_range(img.0, c), 8);
            for chan in CHANNELS.into_iter().chain([
                heif_channel_Y,
                heif_channel_Cb,
                heif_channel_Cr,
                heif_channel_interleaved,
            ]) {
                assert_eq!(heif_image_has_channel(img.0, chan), i32::from(c == chan));
            }
        }
        img.plane(c, width, height, samples as usize);
    });
}
#[test]
fn tiffdecode_55_mono() {
    tiff("mono.tif", 1)
}
#[test]
fn tiffdecode_63_mono_planar() {
    tiff("mono_planar.tif", 1)
}
#[test]
fn tiffdecode_90_rgb() {
    tiff("rgb.tif", 3)
}
#[test]
fn tiffdecode_98_rgb_planar() {
    tiff("rgb_planar.tif", 3)
}
#[test]
fn tiffdecode_126_rgba() {
    tiff("rgba.tif", 4)
}
#[test]
fn tiffdecode_134_rgba_planar() {
    tiff("rgba_planar.tif", 4)
}

fn exif() -> Vec<u8> {
    b"MM\0*\0\0\0\x08".to_vec()
}
fn ifd(data: &mut Vec<u8>, entries: &[(u16, u32)], next: u32) {
    data.extend_from_slice(&(entries.len() as u16).to_be_bytes());
    for &(tag, v) in entries {
        let (kind, value) = if tag == 0x112 {
            (3u16, v << 16)
        } else {
            (4u16, v)
        };
        data.extend_from_slice(&tag.to_be_bytes());
        data.extend_from_slice(&kind.to_be_bytes());
        data.extend_from_slice(&1u32.to_be_bytes());
        data.extend_from_slice(&value.to_be_bytes());
    }
    data.extend_from_slice(&next.to_be_bytes());
}
fn orientation(data: &[u8]) -> i32 {
    #[cfg(oracle_io)]
    // SAFETY: byte slice remains valid for the entire call.
    let n = unsafe { read_orientation(data.as_ptr(), data.len() as u32) };
    #[cfg(not(oracle_io))]
    let n = import::orientation(data);
    log(data, n);
    n
}
fn log(data: &[u8], n: i32) {
    use std::io::Write;
    let mut out = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open("io.bin")
        .unwrap();
    out.write_all(&n.to_le_bytes()).unwrap();
    out.write_all(&(data.len() as u32).to_le_bytes()).unwrap();
    out.write_all(data).unwrap();
}
fn modify(data: &mut [u8], value: u16, resize: bool) {
    #[cfg(oracle_io)]
    // SAFETY: exclusive, same-size updates to the test's TIFF buffer.
    unsafe {
        set_orientation(data.as_mut_ptr(), data.len() as u32, value);
        if resize {
            set_size(data.as_mut_ptr(), data.len() as u32);
        }
    }
    #[cfg(not(oracle_io))]
    import::edit(data, value, resize);
    log(data, -1);
}
#[test]
fn exif_ifd_loop_68_repeated() {
    let mut data = exif();
    ifd(&mut data, &vec![(0x8769, 8); 2000], 0);
    assert_eq!(orientation(&data), 1);
    let original = data.clone();
    modify(&mut data, 3, true);
    assert_eq!(data, original);
}
#[test]
fn exif_ifd_loop_87_empty() {
    let mut d = exif();
    ifd(&mut d, &[], 8);
    assert_eq!(orientation(&d), 1);
}
#[test]
fn exif_ifd_loop_97_after_cycle() {
    let mut d = exif();
    ifd(&mut d, &[(0x8769, 8), (0x112, 6)], 0);
    assert_eq!(orientation(&d), 6);
}
#[test]
fn exif_ifd_loop_109_many() {
    let mut d = exif();
    for i in 1..=7 {
        ifd(&mut d, &[], 8 + 6 * i)
    }
    ifd(&mut d, &[(0x112, 7)], 0);
    assert_eq!(orientation(&d), 7);
}
#[test]
fn exif_ifd_loop_124_deep() {
    let mut d = exif();
    ifd(&mut d, &[(0x8769, 8)], 0);
    d.resize(180000, 0);
    assert_eq!(orientation(&d), 1);
}
#[test]
fn exif_ifd_loop_136_first() {
    let mut d = exif();
    ifd(&mut d, &[(0x8769, 38), (0x112, 6)], 0);
    ifd(&mut d, &[(0xa002, 10)], 0);
    assert_eq!(orientation(&d), 6);
}
#[test]
fn exif_ifd_loop_153_nested() {
    let mut d = exif();
    ifd(&mut d, &[(0x8769, 26)], 0);
    let i = d.len() + 10;
    ifd(&mut d, &[(0x112, 8)], 0);
    assert_eq!(orientation(&d), 8);
    modify(&mut d, 1, false);
    assert_eq!(&d[i..i + 2], &[0, 1]);
    assert_eq!(orientation(&d), 1);
}

#[test]
fn cxx_wrapper_32_copy_matrix() {
    // SAFETY: the C++ helper owns all objects.
    assert_eq!(
        unsafe { copied_matrix() },
        heif_matrix_coefficients_SMPTE_240M as i32
    );
}
#[test]
fn entity_groups_99_unknown() {
    let c = Context::from(&fixture("group", &[]));
    let mut n = -1;
    // SAFETY: release the array using the original queried length.
    unsafe {
        let groups = heif_context_get_entity_groups(c.0, 0, 0, &mut n);
        heif_entity_groups_release(groups, n);
    }
    assert_eq!(n, 0);
}
#[test]
fn zero_length_memcpy_109_empty_item() {
    let c = Context::from(&fixture("empty", &[]));
    // SAFETY: returned item data is owned until explicit release.
    unsafe {
        assert_eq!(heif_context_get_number_of_items(c.0), 1);
        let mut p = null_mut();
        let mut n = 123;
        check(heif_item_get_item_data(c.0, 1, null_mut(), &mut p, &mut n));
        assert_eq!(n, 0);
        assert!(!p.is_null());
        heif_release_item_data(c.0, &mut p);
    }
}
#[test]
fn zero_length_memcpy_134_empty_buffer() {
    let c = Context::new();
    // SAFETY: explicit null pointer paired with zero input length.
    assert_ne!(
        unsafe { heif_context_read_from_memory(c.0, null(), 0, null()) }.code,
        0
    );
}

fn output(name: &str, ok: bool) {
    let c = Context::new();
    let mut i = Image::new(64, 64, YUV);
    for (channel, n) in [
        (heif_channel_Y, 64),
        (heif_channel_Cb, 32),
        (heif_channel_Cr, 32),
    ] {
        i.add(channel, n, n, 8, |_, _| 128);
    }
    c.encode(&i, &c.encoder(heif_compression_AV1));
    let path = CString::new(name).unwrap();
    // SAFETY: storage for the file name lives through the write.
    let e = unsafe { heif_context_write_to_file(c.0, path.as_ptr()) };
    if ok {
        check(e);
        assert!(std::fs::metadata(name).unwrap().len() > 0);
    } else {
        assert_eq!(
            (e.code, e.subcode),
            (
                heif_error_Encoding_error,
                heif_suberror_Cannot_write_output_data
            )
        );
        if !name.starts_with('/') {
            assert!(message(e).contains(name));
            assert!(!std::path::Path::new(name).exists());
        }
    }
}
#[test]
fn write_to_file_114_success() {
    output("output.heif", true)
}
#[test]
fn write_to_file_135_missing_directory() {
    output("absent/out.heif", false)
}
#[test]
fn write_to_file_159_failed_write() {
    use std::os::unix::fs::FileTypeExt;
    assert!(std::fs::metadata("/dev/full")
        .unwrap()
        .file_type()
        .is_char_device());
    output("/dev/full", false)
}
