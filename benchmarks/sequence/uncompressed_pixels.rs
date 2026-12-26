/*
  Test patterns adapted from libheif v1.23.7 uncompressed_{decode*,encode}.cc

  MIT License

  Copyright (c) 2023 Brad Hards <bradh@frogmouth.net>

  Permission is hereby granted, free of charge, to any person obtaining a copy
  of this software and associated documentation files (the "Software"), to deal
  in the Software without restriction, including without limitation the rights
  to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
  copies of the Software, and to permit persons to whom the Software is
  furnished to do so, subject to the following conditions:

  The above copyright notice and this permission notice shall be included in all
  copies or substantial portions of the Software.

  THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
  IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
  FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
  AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
  LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
  OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
  SOFTWARE.
*/
use super::*;
use heif_core::{ImageIndex, PrimaryItem, uncompressed::kind};

const RGB: [[u32; 3]; 10] = [
    [255, 0, 0],
    [0, 128, 0],
    [0, 0, 255],
    [255, 255, 255],
    [0, 0, 0],
    [255, 255, 0],
    [0, 255, 255],
    [128, 128, 128],
    [255, 165, 0],
    [238, 130, 238],
];
const YUV8: [[u16; 10]; 3] = [
    [76, 75, 29, 254, 0, 225, 178, 128, 173, 174],
    [84, 85, 254, 127, 127, 0, 170, 127, 29, 163],
    [254, 73, 106, 127, 127, 148, 0, 127, 185, 172],
];
const YUV16: [[u16; 10]; 3] = [
    [
        19594, 19309, 7470, 65534, 0, 58064, 45940, 32896, 44486, 44873,
    ],
    [
        21692, 21878, 65469, 32701, 32767, 0, 43777, 32734, 7656, 41893,
    ],
    [
        65469, 19016, 27439, 32747, 32767, 38075, 45, 32757, 47744, 44351,
    ],
];
const COMPRESSED: [[u16; 12]; 3] = [
    [255, 0, 0, 0, 255, 64, 0, 255, 192, 255, 255, 255],
    [0, 255, 0, 0, 255, 64, 255, 0, 192, 255, 175, 200],
    [0, 0, 255, 0, 255, 64, 255, 255, 192, 0, 175, 0],
];

fn expected(c: &Component, x: usize, y: usize, generic: bool) -> u16 {
    let k = (x / 4 + y / 4) % 10;
    if generic {
        return COMPRESSED[(c.kind - kind::RED) as usize][x / 32 + 4 * (y / 24)];
    }
    match c.kind {
        kind::Y..=kind::CR => {
            let colors = if c.depth == 16 { YUV16 } else { YUV8 };
            colors[(c.kind - kind::Y) as usize][k]
        }
        kind::MONO => RGB[k][0] as u16,
        kind::RED..=kind::BLUE => {
            let v = RGB[k][(c.kind - kind::RED) as usize];
            (v * ((1 << c.depth) - 1) / 255) as u16
        }
        kind::ALPHA => [
            255, 242, 229, 216, 204, 191, 178, 165, 153, 140, 127, 114, 102, 89, 76, 63, 50, 38,
            25, 12,
        ][y],
        kind::PADDING => 0,
        _ => panic!("unexpected component"),
    }
}

fn verify_rgb16(img: &Image) -> Result<()> {
    const EXPECTED: [[u16; 3]; 10] = [
        [0xFFA1, 0x0035, 0],
        [0x1D, 0x806D, 0x0C],
        [0, 0x0016, 0xFF88],
        [0xFFE1, 0xFFFF, 0xFF87],
        [0, 1, 0],
        [0xFFE0, 0xFFFF, 0],
        [0x003E, 0xFFF0, 0xFFA8],
        [0x8071, 0x8094, 0x8044],
        [0xFFCA, 0xA5C1, 0],
        [0xEEB8, 0x82B5, 0xEE73],
    ];
    let rgb = img.to_rgb16_bt601_full()?;
    assert_eq!((rgb.width, rgb.height), (32, 20));
    assert_eq!(rgb.layout.components, Layout::rgb(16, false).components);
    for (i, plane) in rgb.planes.iter().enumerate() {
        for (n, p) in plane.chunks_exact(2).enumerate() {
            let e = EXPECTED[(n % 32 / 4 + n / 32 / 4) % 10][i];
            let actual = u16::from_le_bytes([p[0], p[1]]);
            assert!(actual.abs_diff(e) <= 2, "RGB16 {i} at {n}, {actual} != {e}");
        }
    }
    Ok(())
}

/// Assert the original fixtures independently of any other decoder, including
/// the handle, channel metadata, byte strides and all visible samples.
pub(super) fn verify(name: &str, data: &[u8], img: &Image) -> Result<()> {
    let generic = name.starts_with("rgb_generic");
    if !name.starts_with("uncompressed_") && !generic {
        return Ok(());
    }
    let sampling = if name.contains("_420.") {
        Sampling::Yuv420
    } else if name.contains("_422.") {
        Sampling::Yuv422
    } else {
        Sampling::Full
    };
    let subsampled = sampling != Sampling::Full;
    let (w, h) = if generic {
        (128, 72)
    } else if subsampled {
        (32, 20)
    } else {
        (30, 20)
    };
    let index = ImageIndex::parse(data)?;
    let id = index.primary_id();
    let item = index.primary()?;
    assert_eq!(Image::codec_name(item.kind), Some("builtin"));
    assert_eq!((item.width, item.height), (w, h));
    assert!(!item.has_orientation && item.clean_aperture.is_none());
    assert!(index.depth_image_id(id)?.is_none());
    assert_eq!(index.thumbnails(id).count(), 0);
    assert_eq!(index.auxiliary_images(id).count(), 0);
    assert_eq!(
        index
            .references()
            .filter(|r| r.to == id && &r.kind == b"cdsc")
            .count(),
        0
    );
    let meta = item.uncompressed_layout()?;
    assert_eq!(meta, img.layout);
    assert_eq!((img.width, img.height), (w, h));
    assert_eq!(meta.sampling, sampling);
    let mut channels = if name.contains("_M") {
        vec![kind::MONO]
    } else if subsampled || name.contains("YUV") {
        vec![kind::Y, kind::CB, kind::CR]
    } else {
        vec![kind::RED, kind::GREEN, kind::BLUE]
    };
    if name.contains('A') {
        channels.push(kind::ALPHA);
    }
    if name.contains("RGxB") {
        channels.push(kind::PADDING);
    }
    let mut actual: Vec<_> = meta.components.iter().map(|c| c.kind).collect();
    actual.sort_unstable();
    assert_eq!(actual, channels);
    for (i, c) in meta.components.iter().enumerate() {
        let depth = if name.contains("16") {
            16
        } else if name.contains("R7") {
            7
        } else if name.contains("R5G6B5") {
            5 + u16::from(c.kind == kind::GREEN)
        } else {
            8
        };
        assert_eq!((c.depth, c.format), (depth, SampleFormat::Unsigned));
        assert_eq!(c.bytes(), if depth > 8 { 2 } else { 1 });
        let dx = if subsampled && c.is_chroma() { 2 } else { 1 };
        let dy = if sampling == Sampling::Yuv420 && c.is_chroma() {
            2
        } else {
            1
        };
        let (pw, ph) = meta.dimensions(i, w, h)?;
        assert_eq!((pw, ph), (w / dx, h / dy));
        let (stride, pixels) = img.padded_plane(i)?;
        assert_eq!(stride, if generic || depth > 8 { 128 } else { 64 });
        assert_eq!(pixels.len(), stride * ph as usize);
        for y in 0..ph {
            for x in 0..pw {
                let pos = y as usize * stride + x as usize * c.bytes();
                let value = if depth > 8 {
                    u16::from_le_bytes([pixels[pos], pixels[pos + 1]])
                } else {
                    pixels[pos] as u16
                };
                assert_eq!(
                    value,
                    expected(c, (x * dx) as usize, (y * dy) as usize, generic),
                    "{name} plane {i} pixel {x},{y}"
                );
            }
        }
    }
    if subsampled && name.contains("16") {
        verify_rgb16(img)?;
    }
    Ok(())
}

const W: u32 = 1024;
const H: u32 = 768;

fn encode_tiled() -> Result<Image> {
    let mut tile = Layout::yuv(8, Sampling::Yuv420).blank(16, 16)?;
    let mut grid = tile.blank_tiled(2, 2)?;
    for row in 0..2 {
        for col in 0..2 {
            for (i, y) in tile.planes[0].iter_mut().enumerate() {
                *y = (3 * (row * 16 + i as u32 / 16) + col * 16 + i as u32 % 16) as u8;
            }
            for (idx, base) in [(1, 0x10), (2, 0xA0)] {
                tile.planes[idx].fill(base + (2 * row + col) as u8);
            }
            grid.set_tile(col, row, &tile)?;
        }
    }
    for (idx, base) in [(1, 0x10), (2, 0xA0)] {
        for (n, v) in grid.planes[idx].iter().enumerate() {
            assert_eq!(*v, base + (2 * (n / 16 / 8) + n % 16 / 8) as u8);
        }
    }
    Ok(grid)
}

fn encode_rgb16(name: &str) -> Result<Image> {
    let alpha = name.contains("bbaa");
    let little = name.ends_with("_le.heif");
    let depth: u16 = name
        .split('_')
        .nth(2)
        .ok_or("missing input depth")?
        .parse()?;
    assert!(matches!(depth, 9 | 10 | 12 | 13 | 16));
    let m = ((1u32 << depth) - 1) as u16;
    let b = m / 2;
    let swatches = [
        [0, 0, m, m],
        [0, m, 0, m],
        [m, 0, 0, m],
        [m - 2, m - 1, m, m],
        [0, m, 0, b],
        [m, 0, 0, b],
        [0, 0, m, b],
        [b - 2, b - 1, b, b],
    ];
    let channels = 3 + usize::from(alpha);
    let stride = W as usize * channels * 2;
    let mut pixels = Vec::with_capacity(stride * H as usize);
    for y in 0..H {
        for x in 0..W {
            let index = 4 * (y / (H / 2)) + x / (W / 4);
            for word in &swatches[index as usize][..channels] {
                let value = if little {
                    word.to_le_bytes()
                } else {
                    word.to_be_bytes()
                };
                pixels.extend_from_slice(&value);
            }
        }
    }
    let image = Image::from_rgb16(W, H, alpha, depth, little, stride, &pixels)?;
    // Check the input adapter itself, before the container round trip.
    for (i, plane) in image.planes.iter().enumerate() {
        for (n, s) in plane.chunks_exact(2).enumerate() {
            let (x, y) = (n as u32 % W, n as u32 / W);
            let index = 4 * (y / (H / 2)) + x / (W / 4);
            assert_eq!(
                u16::from_le_bytes([s[0], s[1]]),
                swatches[index as usize][i]
            );
        }
    }
    Ok(image)
}

fn encode_8bit(name: &str) -> Result<Image> {
    let mono = name.contains("mono");
    let yuv = name == "encode_YCbCr.heif";
    let alpha = name.contains("alpha") || name.contains("rgba");
    let planar = name.contains("planar");
    let layout = if mono {
        let mut components = vec![Component::unsigned(kind::Y, 8)];
        if alpha {
            components.push(Component::unsigned(kind::ALPHA, 8));
        }
        Layout::new(components, Interleave::Component)
    } else if yuv {
        Layout::yuv(8, Sampling::Full)
    } else {
        let mut rgb = Layout::rgb(8, alpha);
        rgb.interleave = Interleave::Component;
        rgb
    };
    let mut image = layout.blank(W, H)?;
    let mut packed = Vec::new();
    for y in 0..H {
        for x in 0..W {
            let k =
                (3 * (y / (H / 2)) + u32::from(x >= W / 3) + u32::from(x >= 2 * W / 3)) as usize;
            let rgba = if mono {
                let v = [255, 127, 1, x as u8, 255 - x as u8, (x + y) as u8][k];
                [v, [250, 25, 252, 253, 254, 255][k], 0, 0]
            } else if yuv {
                [
                    [255, 0, 0, 0],
                    [127, 0, 0, 0],
                    [1, 0, 0, 0],
                    [255, 255, 0, 0],
                    [255, 255, 255, 0],
                    [255, 0, 255, 0],
                ][k]
            } else {
                let [r, g, b] = [
                    [1, 255, 2],
                    [4, 5, 255],
                    [255, 6, 7],
                    [8, 9, 255],
                    [253, 10, 11],
                    [13, 252, 12],
                ][k];
                let a = if planar {
                    [240, 128, 241, 242, 243, 244]
                } else {
                    [255, 128, 200, 254, 253, 250]
                };
                [r, g, b, a[k]]
            };
            for (plane, v) in image.planes.iter_mut().zip(rgba) {
                plane[(y * W + x) as usize] = v;
            }
            if !mono && !yuv && !planar {
                packed.extend_from_slice(&rgba[..image.planes.len()]);
            }
        }
    }
    if !packed.is_empty() {
        let imported = Image::from_rgb8(W, H, alpha, W as usize * image.planes.len(), &packed)?;
        assert!(imported.planes == image.planes);
        return Ok(imported);
    }
    Ok(image)
}

/// Recreate the *source* independently of the encoded file produced by
/// libheif. Repacking its decoded planes alone would miss encoder differences.
pub(super) fn encode(name: &str) -> Result<()> {
    let img = if name == "encode_ycbcr420_tiled.heif" {
        encode_tiled()?
    } else if name.starts_with("encode_rrggbb") {
        encode_rgb16(name)?
    } else {
        encode_8bit(name)?
    };
    let short = name.contains("version1");
    let bytes = img.encode_with_short_form(short)?;
    let handle = PrimaryItem::parse(&bytes)?;
    assert_eq!(Image::codec_name(handle.kind), Some("builtin"));
    assert_eq!((handle.width, handle.height), (img.width, img.height));
    assert!(!handle.has_orientation && handle.clean_aperture.is_none());
    assert_eq!(handle.unc_c.ok_or("missing uncC")?[0], u8::from(short));
    assert!(Image::decode(&bytes)? == img, "{name} round trip");
    fs::write("independent", bytes)?;
    dump(&img, 0, &mut fs::File::create("input-pixels")?)
}
