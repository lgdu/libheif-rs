// SPDX-License-Identifier: LGPL-3.0-or-later
//! libheif 1.23.7 tests/image_description_metadata.cc. Independent
//! components can share the same channel. Their capture IDs cannot.
use super::*;
use crate::{
    metadata::Timestamp,
    profiles::{ContentLight, Mastering},
};
use heif_core::{GridTransform, Nclx, uncompressed::RasterTransform};

const PROFILE: Nclx = Nclx {
    primaries: 9,
    transfer: 16,
    matrix: 9,
    full_range: false,
};
fn unwrap<T>(v: Result<T, Error>) -> T {
    v.unwrap_or_else(|e| panic!("error {}/{}", e.code, e.subcode))
}

fn fixture() -> Image {
    let mut src = Image {
        camera: None,
        components: Default::default(),
        extra: Default::default(),
        warnings: Vec::new(),
        profiles: Default::default(),
        _reservation: None,
        colorspace: 2,
        chroma: 0,
        width: 8,
        height: 4,
        chroma_location: Some(2),
        premultiplied: true,
        channels: Vec::new(),
    };
    for n in 1..=2 {
        let id = unwrap(src.add_extra(Info {
            channel: 0,
            width: 8,
            height: 4,
            kind: 0,
            format: 0,
            bits: 8,
        }));
        assert_eq!(id, n);
        src.components
            .content
            .insert(id, format!("urn:uuid:comp{n}"));
        let plane = src.components.extra.last_mut().unwrap();
        let stride = plane.stride;
        for y in 0..4 {
            for x in 0..8 {
                plane.bytes_mut()[y * stride + x] = n as u8 * 32 + (y * 8 + x) as u8;
            }
        }
    }
    src.profiles.nclx = Some(PROFILE);
    src.profiles.display.pasp = Some((16, 9));
    src.profiles.display.clli = Some(ContentLight {
        max_content_light_level: 1000,
        max_pic_average_light_level: 400,
    });
    src.profiles.display.mdcv = Some(Mastering {
        display_primaries_x: [100, 300, 500],
        display_primaries_y: [200, 400, 600],
        white_point_x: 700,
        white_point_y: 800,
        max_display_mastering_luminance: 90000,
        min_display_mastering_luminance: 100,
    });
    src.extra.tai = Some(Timestamp {
        tai_timestamp: 1234567890,
        synchronization_state: 1,
        ..Default::default()
    });
    src.extra.content = Some(c"urn:uuid:sample-id".to_owned());
    src.extra.duration = 33;
    src.extra.projection = Some(0);
    src.components.pattern = Some(Pattern {
        w: 2,
        h: 2,
        sites: [1, 2, 2, 1]
            .into_iter()
            .map(|id| Site { id, gain: 1. })
            .collect(),
    });
    let sensor = &mut src.components.sensor;
    sensor.polar.push(Polar {
        ids: vec![1],
        w: 2,
        h: 2,
        angles: vec![0., 45., 90., 135.],
    });
    sensor.bad.push(Bad {
        ids: vec![1],
        applied: 0,
        rows: vec![2],
        cols: vec![3],
        pixels: vec![[1, 1]],
    });
    sensor.nuc.push(Nuc {
        ids: vec![2],
        applied: 1,
        w: 4,
        h: 2,
        gains: vec![1.5; 8],
        offsets: vec![0.25; 8],
    });
    src
}

fn check(img: &Image, size: (u32, u32)) {
    assert_eq!((img.width, img.height), size);
    assert!(img.premultiplied);
    assert_eq!(img.profiles.nclx, Some(PROFILE));
    let display = img.profiles.display;
    assert_eq!(display.pasp, Some((16, 9)));
    let clli = display.clli.unwrap();
    assert_eq!(
        (
            clli.max_content_light_level,
            clli.max_pic_average_light_level
        ),
        (1000, 400)
    );
    let m = display.mdcv.unwrap();
    assert_eq!(m.display_primaries_x, [100, 300, 500]);
    assert_eq!(m.display_primaries_y, [200, 400, 600]);
    assert_eq!((m.white_point_x, m.white_point_y), (700, 800));
    assert_eq!(
        (
            m.max_display_mastering_luminance,
            m.min_display_mastering_luminance
        ),
        (90000, 100)
    );
    let tai = img.extra.tai.unwrap();
    assert_eq!(
        (tai.tai_timestamp, tai.synchronization_state),
        (1234567890, 1)
    );
    assert_eq!(img.extra.content.as_deref(), Some(c"urn:uuid:sample-id"));
    assert_eq!(
        (
            img.chroma_location,
            img.extra.duration,
            img.extra.projection
        ),
        (Some(2), 33, Some(0))
    );
    let p = img.components.pattern.as_ref().unwrap();
    assert_eq!((p.w, p.h, p.sites.len()), (2, 2, 4));
    let s = &img.components.sensor;
    assert_eq!((s.polar.len(), s.bad.len(), s.nuc.len()), (1, 1, 1));
    assert_eq!(s.polar[0].w, 2);
    assert_eq!(s.polar[0].angles, [0., 45., 90., 135.]);
    assert_eq!(s.bad[0].rows, [2]);
    assert_eq!(s.bad[0].cols, [3]);
    assert_eq!(s.nuc[0].w, 4);
    assert_eq!(s.nuc[0].gains, [1.5; 8]);
    assert_eq!(img.count(), 2);
    for id in 1..=2 {
        let info = img.component(id).unwrap().0;
        assert_eq!(info.kind, 0);
        assert_eq!((info.width, info.height), size);
        assert_eq!(img.components.content[&id], format!("urn:uuid:comp{id}"));
    }
}

fn clone_image(source: &Image, size: (u32, u32)) -> Image {
    // SAFETY: no external limit pointer. Only independently allocated components.
    unwrap(unsafe { source.clone_at_size(size, Vec::new(), 0, 256 << 20, ptr::null()) })
}
#[test]
fn upstream_rotate_description() {
    let source = fixture();
    let t = RasterTransform::new((8, 4), &[GridTransform::Rotate(1)]).unwrap();
    let mut rotated = clone_image(&source, t.display_size());
    unwrap(rotated.copy_component_area(&source, (0, 0), Some(t)));
    check(&rotated, (4, 8));
    assert_eq!(rotated.components.extra[0].bytes()[0], 39);
    assert_eq!(rotated.components.extra[1].bytes()[0], 71);
    assert!(rotated.check_sensor_state().is_err());
}
#[test]
fn upstream_crop_description() {
    let mut img = fixture();
    assert_eq!(
        crate::image::area::heif_image_crop(Some(&mut img), 0, 4, 0, 2).code,
        0
    );
    check(&img, (4, 2));
    assert_eq!(img.components.extra[0].bytes()[0], 32);
    assert!(img.check_sensor_state().is_err());
}
#[test]
fn upstream_clone_description() {
    check(&clone_image(&fixture(), (16, 8)), (16, 8));
}
