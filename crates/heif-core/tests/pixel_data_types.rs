// SPDX-License-Identifier: MIT
/*
  libheif unit tests

  MIT License

  Copyright (c) 2024 Dirk Farin <dirk.farin@gmail.com>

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
// Ported from libheif 1.23.7 tests/pixel_data_types.cc.
use heif_core::{
    Orientation::{Mirror, Rotate},
    uncompressed::{
        BayerPattern, Component, Image, Interleave, Layout, SampleFormat, Site,
        components::{Channel, InterleavedRgb},
        kind,
    },
};

fn custom(kind: u16, depth: u16, format: SampleFormat) -> Image {
    let component = Component {
        format,
        ..Component::unsigned(kind, depth)
    };
    let image = Layout::new(vec![component], Interleave::Component)
        .blank(3, 2)
        .unwrap();
    let descriptions = image.component_descriptions().unwrap();
    assert_eq!(descriptions.entries.len(), 1);
    let d = descriptions.get(1).unwrap();
    assert_eq!(d.kind, kind);
    assert_eq!(d.depth, depth);
    assert_eq!(d.format, format);
    assert_eq!(d.channel, Channel::Plane(0));
    assert_eq!((d.width, d.height), (3, 2));
    assert_eq!(image.planes[0].len() * 8, 6 * usize::from(depth));
    image
}

fn initialize(image: &mut Image, samples: [u32; 6]) {
    let mut c = image.component_mut(1).unwrap();
    assert_eq!(c.stride, 3 * 4);
    for (i, word) in samples.into_iter().enumerate() {
        c.set_u32(i as u32 % 3, i as u32 / 3, word).unwrap();
    }
    assert_eq!(c.get_u32(1, 0).unwrap(), samples[1]);
    assert!(c.set_u32(3, 0, 0).is_err());
    assert!(c.get_complex64(0, 0).is_err());
}

fn expect(image: &mut Image, width: u32, height: u32, samples: &[u32]) {
    assert_eq!((image.width, image.height), (width, height));
    let mut c = image.component_mut(1).unwrap();
    assert_eq!(c.stride, width as usize * 4);
    for y in 0..height {
        for x in 0..width {
            assert_eq!(c.get_u32(x, y).unwrap(), samples[(y * width + x) as usize]);
        }
    }
}

#[test]
fn uint32_t() {
    let m = u32::MAX;
    let mut source = custom(kind::Y, 32, SampleFormat::Unsigned);
    initialize(&mut source, [0, m, 1000, m, 0, 2000]);
    let mut rotated = source.crop_oriented((0, 0, 3, 2), Rotate(1)).unwrap();
    expect(&mut rotated, 2, 3, &[1000, 2000, m, 0, 0, m]);
    let mut horizontal = rotated.crop_oriented((0, 0, 2, 3), Mirror(1)).unwrap();
    expect(&mut horizontal, 2, 3, &[2000, 1000, 0, m, m, 0]);
    let mut vertical = horizontal.crop_oriented((0, 0, 2, 3), Mirror(0)).unwrap();
    expect(&mut vertical, 2, 3, &[m, 0, 0, m, 2000, 1000]);
    let mut row = source.crop_oriented((1, 1, 2, 1), Rotate(0)).unwrap();
    expect(&mut row, 2, 1, &[0, 2000]);
    let mut square = source.crop_oriented((0, 0, 2, 2), Rotate(0)).unwrap();
    expect(&mut square, 2, 2, &[0, m, m, 0]);
    assert!(
        source
            .crop_oriented((u32::MAX, 0, 1, 2), Rotate(0))
            .is_err()
    );
}

#[test]
fn complex64_t() {
    let mut source = custom(kind::Y, 128, SampleFormat::Complex);
    let mut c = source.component_mut(1).unwrap();
    assert_eq!(c.stride, 3 * 16);
    let values = [
        (0., -1.),
        (1., 2.),
        (2., -1.),
        (0.25, 0.5),
        (0., 0.),
        (-0.75, 0.125),
    ];
    for (i, z) in values.into_iter().enumerate() {
        c.set_complex64(i as u32 % 3, i as u32 / 3, z).unwrap();
    }
    for (i, z) in values.into_iter().enumerate() {
        assert_eq!(c.get_complex64(i as u32 % 3, i as u32 / 3).unwrap(), z);
    }
    assert!(c.set_u32(0, 0, 4).is_err());
    assert_eq!(Image::decode(&source.encode().unwrap()).unwrap(), source);
}

#[test]
fn image_datatype_through_public_api() {
    let mut source = custom(kind::MONO, 32, SampleFormat::Unsigned);
    let values = [u32::MAX, 0, 1000, u32::MAX, 200, 5];
    initialize(&mut source, values);
    expect(&mut source, 3, 2, &values);
    assert!(source.component_mut(0).is_err());
    assert!(source.component_mut(2).is_err());
}

fn check_rgb(size: u32, alpha: bool) {
    let count = if alpha { 4 } else { 3 };
    let stride = size as usize * count;
    let bytes = vec![0; size as usize * stride];
    let image = InterleavedRgb::new(&bytes, size, size, stride, alpha).unwrap();
    let d = image.components;
    assert_eq!(image.bytes.as_ptr(), bytes.as_ptr());
    assert_eq!(image.stride, stride);
    assert_eq!(d.entries.len(), count);
    for (i, c) in d.entries.iter().enumerate() {
        assert_eq!(c.id, i as u32 + 1);
        assert_eq!(c.kind, [kind::RED, kind::GREEN, kind::BLUE, kind::ALPHA][i]);
        assert_eq!(c.channel, Channel::Interleaved);
        assert_eq!((c.width, c.height), (size, size));
        assert_eq!(c.depth, 8);
        assert_eq!(c.format, SampleFormat::Unsigned);
    }
    assert!(InterleavedRgb::new(&bytes[1..], size, size, stride, alpha).is_err());
}

#[test]
fn interleaved_rgb_component_descriptions() {
    check_rgb(100, false);
}

#[test]
fn interleaved_rgba_component_descriptions() {
    check_rgb(50, true);
}

#[test]
fn bayer_shared_component_id() {
    let mut layout = Layout::new(
        vec![Component::unsigned(kind::FILTER_ARRAY, 14)],
        Interleave::Component,
    );
    layout.pattern = Some(BayerPattern {
        width: 2,
        height: 2,
        sites: [kind::RED, kind::GREEN, kind::GREEN, kind::BLUE]
            .map(|kind| Site {
                kind,
                gain_bits: 1f32.to_bits(),
            })
            .to_vec(),
    });
    let mut image = layout.blank(4, 4).unwrap();
    let d = image.component_descriptions().unwrap();
    assert_eq!(d.entries.len(), 4);
    assert_eq!(d.site_ids, [2, 3, 3, 4]);
    assert_eq!(d.entries[0].channel, Channel::Plane(0));
    assert_eq!(d.entries[0].depth, 14);
    assert_eq!(image.planes.len(), 1);
    for id in 2..=4 {
        assert_eq!(d.get(id).unwrap().channel, Channel::Reference);
        assert!(image.component_mut(id).is_err());
    }
}
