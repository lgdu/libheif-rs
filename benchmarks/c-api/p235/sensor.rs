// SPDX-License-Identifier: LGPL-3.0-or-later
//! One contiguous signal, independently compressed storage, non-raster tile order.
use heif_core::{
    GridTransform::Crop,
    uncompressed::{
        BayerPattern, Component, Compression, Image, Interleave, Layout, RasterTransform, Site,
        UnciEncodingOptions, UnciParameters, boxes::Property, kind,
    },
};
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let (w, h) = (16u32, 12u32);
    let mut l = Layout::new(
        vec![Component::unsigned(kind::FILTER_ARRAY, 12)],
        Interleave::Component,
    );
    l.pattern = Some(BayerPattern {
        width: 2,
        height: 2,
        sites: [kind::RED, kind::GREEN, kind::GREEN, kind::BLUE]
            .into_iter()
            .enumerate()
            .map(|(i, k)| Site {
                kind: k,
                gain_bits: (1. + i as f32 * 0.25).to_bits(),
            })
            .collect(),
    });
    let mut raw = l.blank(w, h)?;
    raw.planes[0] = (0..w * h)
        .flat_map(|n| ((n * 17 + 13) as u16).to_le_bytes())
        .collect();
    for (cols, rows) in [(2, 2), (4, 4)] {
        let (tw, th) = (w / cols, h / rows);
        for (method, compression) in [
            ("raw", None),
            ("deflate", Some(Compression::Deflate)),
            ("zlib", Some(Compression::Zlib)),
            ("brotli", Some(Compression::Brotli)),
        ] {
            let params = UnciParameters {
                version: 1,
                image_width: w,
                image_height: h,
                tile_width: tw,
                tile_height: th,
                compression,
            };
            let mut writer = UnciEncodingOptions::default().add_empty(Some(params), &raw)?;
            writer.set_sensors(vec![
                Property::BadPixels {
                    ids: vec![],
                    applied: true,
                    rows: vec![0, 1, 5, 11],
                    columns: vec![0, 2, 9, 15],
                    pixels: vec![[0, 1], [1, 0], [1, 1], [3, 4], [7, 11], [11, 15]],
                },
                Property::NonUniformity {
                    ids: vec![],
                    applied: false,
                    width: w,
                    height: h,
                    gains: (0..w * h).map(|i| (i as f32 + 0.25).to_bits()).collect(),
                    offsets: (0..w * h).map(|i| (-(i as f32) - 0.5).to_bits()).collect(),
                },
            ]);
            for i in (0..cols * rows).rev() {
                let (x, y) = (i % cols, i / cols);
                let t = RasterTransform::new(
                    (w, h),
                    &[Crop {
                        left: x * tw,
                        top: y * th,
                        width: tw,
                        height: th,
                    }],
                )?;
                writer.set_tile(x, y, &raw.clone().into_display(t)?)?;
            }
            let data = writer.finish()?;
            let decoded = Image::decode(&data)?;
            assert_eq!(raw.planes, decoded.planes);
            assert_eq!(raw.layout.pattern, decoded.layout.pattern);
            std::fs::write(format!("sensor-{cols}-{method}.heif"), data)?;
        }
    }
    Ok(())
}
