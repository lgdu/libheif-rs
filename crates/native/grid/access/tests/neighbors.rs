// SPDX-License-Identifier: LGPL-3.0-or-later
use super::*;
use heif_core::{
    GridTransform::{Crop, Mirror, Rotate},
    GridView, mux_grid_with_transforms,
};
use heif_pixels::{ChromaFilter, ENCODE_COLOR, PlanarInfo};

fn picture(format: Format, seed: usize) -> Vec<u8> {
    let unit = format.bytes_per_sample();
    let n = PlanarInfo::required_bytes(64, 64, format).unwrap() / unit;
    let mut bytes = Vec::new();
    for i in 0..n {
        let code = (seed + i * 73 + i / 19 + (i / 4096) * 103) % (1 << format.bit_depth());
        bytes.extend_from_slice(&code.to_le_bytes()[..unit]);
    }
    encode_planar(
        &PlanarImage {
            width: 64,
            height: 64,
            format,
            source_color: ENCODE_COLOR,
            bytes,
        },
        EncodeMode::Lossless,
    )
    .unwrap()
}

fn expanded(p: PlanarImage) -> PlanarImage {
    let format = match p.format.bit_depth() {
        8 => Format::I444,
        10 => Format::I444p10,
        _ => Format::I444p12,
    };
    if p.format == format {
        p
    } else {
        p.resample_chroma(format, ChromaFilter::Bilinear).unwrap()
    }
}

fn matches_canvas(d: &GridDecoder<'_>, x: u32, y: u32, whole: &PlanarImage) {
    let Some((l, t, w, h)) = d.tiling().visible_rect(x, y) else {
        assert!(d.decode_visible_tile_interpolated(x, y).is_err());
        return;
    };
    let tile = d.decode_visible_tile_interpolated(x, y).unwrap();
    assert_eq!(
        (tile.width, tile.height, tile.format, tile.source_color),
        (w, h, whole.format, whole.source_color)
    );
    let reference = whole.extract_area(l, t, w, h).unwrap();
    assert!(
        tile.bytes == reference.bytes,
        "({x},{y}), format={:?}, crop={l},{t} {w}x{h} first differing byte={:?}",
        tile.format,
        tile.bytes
            .iter()
            .zip(&reference.bytes)
            .position(|(a, b)| a != b)
    );
}

#[test]
fn p201_interpolated_tiles_match_canvas_across_apertures_and_orientations() {
    for format in [
        Format::I420,
        Format::I420p10,
        Format::I420p12,
        Format::I422,
        Format::I422p10,
        Format::I422p12,
    ] {
        let a = picture(format, 3);
        let b = picture(format, 177);
        let tiles: Vec<_> = (0..16)
            .map(|i| {
                if i % 2 == i / 4 % 2 {
                    a.as_slice()
                } else {
                    b.as_slice()
                }
            })
            .collect();
        let odd = Crop {
            left: 3,
            top: 5,
            width: 245,
            height: 239,
        };
        let even = Crop {
            left: 4,
            top: 6,
            width: 239,
            height: 237,
        };
        let cases: &[&[_]] = &[
            &[],
            &[odd],
            &[even, Rotate(1)],
            &[Mirror(1), odd],
            &[Rotate(3), even, Mirror(0)],
            &[Rotate(2), Mirror(0)],
            &[
                Crop {
                    left: 67,
                    top: 65,
                    width: 111,
                    height: 113,
                },
                Rotate(2),
            ],
        ];
        let mut ops: [&[_]; 16] = [&[]; 16];
        ops[5] = &[Rotate(2)];
        ops[10] = &[Mirror(1)];
        for &canvas in cases {
            let file = mux_grid_with_transforms(
                &tiles,
                GridView {
                    size: (254, 250),
                    canvas,
                    tiles: &ops,
                },
                None,
            )
            .unwrap();
            let d = GridDecoder::new(&file, true).unwrap();
            let whole = expanded(d.decode_planar().unwrap());
            for (x, y) in [(0, 0), (1, 1), (2, 2), (3, 3), (3, 0), (0, 3)] {
                matches_canvas(&d, x, y, &whole);
            }
            if canvas.is_empty() {
                let at = d.request(1, 1, true).unwrap();
                let mut seen = Vec::new();
                let tile = d
                    .color
                    .neighbors(at, 5, |i| {
                        seen.push(i);
                        planar::child(&d.color.grid, i, None)
                    })
                    .unwrap();
                seen.sort_unstable();
                if format.chroma_id() == 1 {
                    assert_eq!(seen, [0, 1, 2, 4, 5, 6, 8, 9, 10]);
                } else {
                    assert_eq!(seen, [4, 5, 6]);
                }
                let independent = expanded(d.decode_visible_tile_planar(1, 1).unwrap());
                assert!(independent.bytes != tile.bytes);
            }
        }
    }
}

#[test]
fn p201_mask_depth_and_association_survive_neighbor_interpolation() {
    let tile = picture(Format::I420p10, 195);
    let mask = picture(Format::I400p12, 233);
    let tiles = [tile.as_slice(); 4];
    let masks = [mask.as_slice(); 4];
    for premultiplied in [false, true] {
        let file = mux_grid_with_transforms(
            &tiles,
            GridView::new((122, 112)),
            Some((&masks, premultiplied)),
        )
        .unwrap();
        let d = GridDecoder::new(&file, true).unwrap();
        let area = d.decode_visible_tile_interpolated_with_alpha(1, 1).unwrap();
        let plain = d.decode_visible_tile_planar_with_alpha(1, 1).unwrap();
        let native = crate::decode_planar_with_alpha(&file).unwrap();
        let reference = expanded(native.color).extract_area(64, 64, 58, 48).unwrap();
        assert_eq!(area.premultiplied, premultiplied);
        assert_eq!(area.alpha_bit_depth, 12);
        assert_eq!(area.color.format, Format::I444p10);
        assert!(area.color.bytes == reference.bytes);
        assert_eq!(area.alpha, plain.alpha);
        assert!(d.decode_visible_tile_interpolated(1, 1).is_err());
    }
}
