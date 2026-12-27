// SPDX-License-Identifier: LGPL-3.0-or-later
use heif_core::{
    PrimaryItem,
    uncompressed::{Compression, Image, Layout, UnciEncodingOptions, UnciParameters},
};

fn tiled() -> UnciParameters {
    UnciParameters {
        image_width: 32,
        image_height: 16,
        tile_width: 16,
        tile_height: 8,
        ..Default::default()
    }
}

#[test]
fn parameter_and_options_versions_are_independent() {
    let mut source = tiled();
    source.compression = Some(Compression::Zlib);
    for src in 0..=2 {
        for dst in 0..=2 {
            source.version = src;
            let initial = UnciParameters {
                version: dst,
                ..Default::default()
            };
            let mut out = initial;
            out.copy_from_versioned(&source);
            let expected = if src.min(dst) == 1 {
                UnciParameters {
                    version: dst,
                    ..source
                }
            } else {
                initial
            };
            assert_eq!(out, expected);
        }
    }
    for src in 6..=9 {
        for dst in 6..=9 {
            let input = UnciEncodingOptions {
                version: src,
                prefer_short_form: false,
                unci_parameters: Some(tiled()),
            };
            let mut out = UnciEncodingOptions {
                version: dst,
                ..Default::default()
            };
            out.copy_from_versioned(&input);
            assert_eq!(out.version, dst);
            assert_eq!(out.prefer_short_form, !matches!(src.min(dst), 7 | 8));
            assert_eq!(out.unci_parameters.is_some(), src.min(dst) == 8);
        }
    }
}

#[test]
fn direct_geometry_overrides_the_nested_options() {
    let mut tile = Layout::rgb(8, false).blank(16, 8).unwrap();
    let mut opt = UnciEncodingOptions::default();
    assert!(opt.add_empty(None, &tile).is_err());
    opt.unci_parameters = Some(tiled());
    assert!(opt.add_empty(None, &tile).is_ok());
    opt.version = 7;
    assert!(opt.add_empty(None, &tile).is_err());
    opt.version = 8;
    opt.unci_parameters = Some(UnciParameters {
        image_width: 31,
        ..tiled()
    });
    assert!(opt.add_empty(None, &tile).is_err());
    for bad in [
        UnciParameters::default(),
        UnciParameters {
            tile_height: 0,
            ..tiled()
        },
        UnciParameters {
            image_width: 0,
            ..tiled()
        },
        UnciParameters {
            image_height: 13,
            ..tiled()
        },
        UnciParameters {
            tile_width: 8,
            ..tiled()
        },
    ] {
        assert!(opt.add_empty(Some(bad), &tile).is_err());
    }
    let mut writer = opt.add_empty(Some(tiled()), &tile).unwrap();
    assert!(writer.set_tile(2, 0, &tile).is_err());
    for (n, (x, y)) in [(1, 1), (0, 0), (0, 1), (1, 0)].into_iter().enumerate() {
        tile.planes[0].fill((n + 1) as u8);
        writer.set_tile(x, y, &tile).unwrap();
    }
    let bytes = writer.finish().unwrap();
    let item = PrimaryItem::parse(&bytes).unwrap();
    assert_eq!(item.uncompressed_tiling().unwrap(), (2, 2));
    let red = Image::decode(&bytes).unwrap().planes.remove(0);
    assert_eq!([red[0], red[16], red[256], red[272]], [2, 4, 3, 1]);
}

#[test]
fn canvas_prototype_keeps_subsampled_tile_offsets_and_rejects_bad_layouts() {
    use heif_core::uncompressed::Sampling;
    let layout = Layout::yuv(8, Sampling::Yuv420);
    let mut canvas = layout.blank(32, 16).unwrap();
    canvas.planes[1].fill(255);
    let options = UnciEncodingOptions::default();
    let mut writer = options.add_empty(Some(tiled()), &canvas).unwrap();
    let mut tile = layout.blank(16, 8).unwrap();
    tile.planes[1].fill(17);
    writer.set_tile(1, 1, &tile).unwrap();
    for wrong in [
        Layout::yuv(8, Sampling::Full),
        Layout::yuv(16, Sampling::Yuv420),
        Layout::rgb(8, false),
    ] {
        let image = wrong.blank(16, 8).unwrap();
        assert!(layout.check_grid_tile(&wrong).is_err());
        assert!(wrong.check_grid_tile(&layout).is_err());
        assert!(writer.set_tile(1, 1, &image).is_err());
    }
    let decoded = Image::decode(&writer.finish().unwrap()).unwrap();
    for (n, v) in decoded.planes[1].iter().enumerate() {
        assert_eq!(*v, if n / 16 >= 4 && n % 16 >= 8 { 17 } else { 0 });
    }
    canvas.planes[0].pop();
    assert!(options.add_empty(Some(tiled()), &canvas).is_err());
}

#[test]
fn whole_item_uses_source_geometry_and_derives_the_profile() {
    let tile = Layout::rgb(8, false).blank(16, 8).unwrap();
    let opt = UnciEncodingOptions {
        version: 7,
        prefer_short_form: false,
        unci_parameters: Some(UnciParameters {
            compression: Some(Compression::Zlib),
            ..tiled()
        }),
    };
    let bytes = opt.encode(&tile).unwrap();
    assert_eq!(bytes, tile.encode().unwrap());
    let item = PrimaryItem::parse(&bytes).unwrap();
    assert_eq!(item.unc_c.unwrap()[0], 1);
    assert!(item.cmp_c.is_none());
    assert_eq!(Image::decode(&bytes).unwrap(), tile);
    assert_ne!(bytes, tile.encode_with_short_form(false).unwrap());
}

#[cfg(feature = "compression")]
#[test]
fn nested_compression_preserves_the_rgb_profile_and_tile_boundaries() {
    let tile = Layout::rgb(8, true).blank(16, 8).unwrap();
    for method in [Compression::Deflate, Compression::Zlib, Compression::Brotli] {
        let opt = UnciEncodingOptions {
            unci_parameters: Some(UnciParameters {
                compression: Some(method),
                ..tiled()
            }),
            ..Default::default()
        };
        let bytes = opt.encode(&tile).unwrap();
        let item = PrimaryItem::parse(&bytes).unwrap();
        assert_eq!(item.unc_c.unwrap()[0], 1);
        assert!(item.cmp_c.is_some());
        assert_eq!(item.decode_uncompressed().unwrap(), tile);
        let bytes = opt.add_empty(None, &tile).unwrap().finish().unwrap();
        let item = PrimaryItem::parse(&bytes).unwrap();
        assert_eq!(item.uncompressed_tiling().unwrap(), (2, 2));
        assert_eq!(item.decode_uncompressed_tile(1, 1).unwrap(), tile);
    }
}

#[test]
fn listed_parameter_is_not_a_layout_override() {
    use heif_core::{ItemError::Unsupported, uncompressed::Interleave};
    let mut options = UnciEncodingOptions {
        unci_parameters: Some(tiled()),
        ..Default::default()
    };
    let original = options;
    assert_eq!(
        UnciEncodingOptions::STRING_PARAMETERS,
        &[("interleave", "planar")]
    );
    assert!(options.has_default("interleave"));
    assert_eq!(options.valid_string_values("interleave").unwrap(), None);
    for name in ["interleave", "Interleave", "quality", "lossless", ""] {
        if name != "interleave" {
            assert!(!options.has_default(name));
            assert!(matches!(
                options.valid_string_values(name),
                Err(Unsupported(_))
            ));
        }
        for value in ["planar", "pixel", "row", "mixed", "0", ""] {
            assert!(matches!(
                options.set_parameter(name, value),
                Err(Unsupported(_))
            ));
            assert!(matches!(options.get_parameter(name), Err(Unsupported(_))));
            assert_eq!(options, original);
        }
    }
    for interleave in [Interleave::Component, Interleave::Pixel, Interleave::Row] {
        let mut layout = Layout::rgb(8, false);
        layout.interleave = interleave;
        let mut image = layout.blank(16, 8).unwrap();
        for (i, plane) in image.planes.iter_mut().enumerate() {
            for (j, x) in plane.iter_mut().enumerate() {
                *x = (i * 31 + j * 3) as u8;
            }
        }
        let bytes = options.encode(&image).unwrap();
        let item = PrimaryItem::parse(&bytes).unwrap();
        assert_eq!(item.uncompressed_layout().unwrap().interleave, interleave);
        assert_eq!(item.decode_uncompressed().unwrap(), image);
        let mut tiled = options.add_empty(None, &image).unwrap();
        tiled.set_tile(1, 0, &image).unwrap();
        let bytes = tiled.finish().unwrap();
        let item = PrimaryItem::parse(&bytes).unwrap();
        assert_eq!(item.uncompressed_layout().unwrap().interleave, interleave);
        assert_eq!(item.decode_uncompressed_tile(1, 0).unwrap(), image);
    }
}
