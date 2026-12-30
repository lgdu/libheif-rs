// SPDX-License-Identifier: LGPL-3.0-or-later
use heif_core::{
    Nclx, PrimaryItem, SingleImage,
    jpeg2000::{self, Channel, Mapping, Property},
};
use heif_j2k::*;

const RGB: Nclx = Nclx {
    primaries: 1,
    transfer: 13,
    matrix: 0,
    full_range: true,
};
const COLORS: [[u8; 3]; 3] = [[255, 13, 7], [8, 254, 62], [49, 22, 253]];

fn mapped(columns: [u8; 3], depth: u8) -> Vec<u8> {
    let mut header = jpeg2000::header(false);
    header.extend(
        Property::Palette {
            depths: vec![depth; 3],
            entries: COLORS
                .iter()
                .flatten()
                .map(|&v| u16::from(v) << (depth - 8))
                .collect(),
        }
        .to_box()
        .unwrap(),
    );
    header.extend(
        Property::Mapping(
            columns
                .map(|column| Mapping {
                    component: 0,
                    kind: 1,
                    column,
                })
                .to_vec(),
        )
        .to_box()
        .unwrap(),
    );
    header
}

fn indices(format: Format, count: u8) -> (Vec<u8>, Vec<u8>) {
    let indices = (0..65 * 47)
        .map(|i| ((i / 65 + i * 2) % i32::from(count)) as u8)
        .collect::<Vec<_>>();
    let image = PlanarImage {
        width: 65,
        height: 47,
        format,
        source_color: heif_pixels::ENCODE_COLOR,
        bytes: if format == Format::I400 {
            indices.clone()
        } else {
            indices.iter().flat_map(|&v| [v, 0]).collect()
        },
    };
    let packet = encode_packet(&image, Encoder::OpenJpeg(EncodeMode::Lossless)).unwrap();
    (packet, indices)
}

#[test]
fn indexed_rgb_uses_cmap_then_channel_association() {
    for format in [Format::I400, Format::I400p10, Format::I400p12] {
        let (packet, indices) = indices(format, 3);
        for (columns, depth, swap) in [
            ([0, 1, 2], 8, false),
            ([2, 1, 0], 8, false),
            ([2, 0, 1], 10, true),
            ([0, 1, 2], 12, false),
            ([1, 2, 0], 16, false),
        ] {
            let mut header = mapped(columns, depth);
            let mut order = columns;
            if swap {
                let mut changed = Property::Channels(
                    [2, 1, 3]
                        .into_iter()
                        .enumerate()
                        .map(|(i, association)| Channel {
                            index: i as u16,
                            kind: 0,
                            association,
                        })
                        .collect(),
                )
                .to_box()
                .unwrap();
                changed.extend_from_slice(&header[jpeg2000::header(false).len()..]);
                header = changed;
                order.swap(0, 1);
            }
            let data = SingleImage::Jpeg2000 {
                header: &header,
                packet: &packet,
            }
            .mux_jpeg2000(RGB)
            .unwrap();
            assert_eq!(
                PrimaryItem::parse(&data).unwrap().pixel_depths.unwrap(),
                [depth; 3]
            );
            let expected = order.map(|channel| {
                let mut out = Vec::new();
                for &i in &indices {
                    let v = u16::from(COLORS[i as usize][channel as usize]) << (depth - 8);
                    out.extend_from_slice(&v.to_le_bytes()[..if depth == 8 { 1 } else { 2 }]);
                }
                out
            });
            for decoder in available_decoders() {
                let native =
                    decode_native_with_backend(&data, decoder.backend, Default::default()).unwrap();
                assert_eq!(native.color, Some(RGB));
                assert_eq!(native.planes, expected);
                let decoded = decode_planar_with_backend(&data, decoder.backend);
                if depth == 16 {
                    assert!(decoded.is_err());
                    continue;
                }
                let p = decoded.unwrap();
                assert_eq!(p.source_color, RGB);
                assert_eq!(p.format.bit_depth(), depth);
                let mut planes = p.bytes.chunks_exact(expected[0].len());
                for i in [1, 2, 0] {
                    assert_eq!(planes.next().unwrap(), expected[i]);
                }
                assert_eq!(planes.len(), 0);
            }
        }
    }
}

#[test]
fn invalid_index_or_channel_cannot_be_interpreted_as_luma() {
    let (packet, _) = indices(Format::I400, 4);
    let header = mapped([2, 0, 1], 8);
    let s = jpeg2000::Codestream::parse(&packet).unwrap();
    assert!(s.check_header(&header).is_err());
    let item = || SingleImage::Jpeg2000 {
        header: &header,
        packet: &packet,
    };
    let data = item().mux_jpeg2000(RGB).unwrap();
    assert!(matches!(
        decode_planar(&data),
        Err(Error::Container(heif_core::ItemError::Invalid(
            "pclr index"
        )))
    ));
    for color in [
        None,
        Some(Nclx {
            full_range: false,
            ..RGB
        }),
        Some(heif_pixels::ENCODE_COLOR),
    ] {
        assert!(item().mux_jpeg2000_with_profile(color).is_err());
    }
    for invalid in [
        mapped([2, 0, 3], 8),
        mapped([0, 1, 2], 9),
        [header.clone(), header.clone()].concat(),
    ] {
        assert!(s.still_palette(&invalid, Some(RGB)).is_err());
    }
    let mut invalid = header.clone();
    let cmap = invalid.windows(4).position(|b| b == b"cmap").unwrap();
    invalid[cmap + 5] = 1;
    assert!(s.still_palette(&invalid, Some(RGB)).is_err());
    assert!(s.still_palette(&invalid[..cmap - 4], Some(RGB)).is_err());
    let mut duplicate = header;
    duplicate[20..22].copy_from_slice(&1u16.to_be_bytes());
    assert!(s.still_palette(&duplicate, Some(RGB)).is_err());
}

fn rgba_table(kind: u16, association: u16, rgb: u8, alpha: u8) -> (Vec<u8>, [[u16; 4]; 3]) {
    let max = u16::MAX >> (16 - rgb);
    let a = u16::MAX >> (16 - alpha);
    // The first stored column is opacity. It is the third mapped channel
    // and the second definition. Neither file order implies channel order.
    let rgba = [
        [0, 0, 0, 0],
        [max / 3, max / 4, max / 5, a - a / 3],
        [7, 0, max, a],
    ];
    let mut header = Property::Channels(
        [(3, 0, 2), (2, kind, association), (0, 0, 3), (1, 0, 1)]
            .map(|(index, kind, association)| Channel {
                index,
                kind,
                association,
            })
            .to_vec(),
    )
    .to_box()
    .unwrap();
    header.extend(
        Property::Palette {
            depths: vec![alpha, rgb, rgb, rgb],
            entries: rgba.iter().flat_map(|&[r, g, b, a]| [a, g, r, b]).collect(),
        }
        .to_box()
        .unwrap(),
    );
    header.extend(
        Property::Mapping(
            [3, 2, 0, 1]
                .map(|column| Mapping {
                    component: 0,
                    kind: 1,
                    column,
                })
                .to_vec(),
        )
        .to_box()
        .unwrap(),
    );
    (header, rgba)
}

#[test]
fn indexed_opacity_preserves_precision_order_and_association() {
    let (packet, indices) = indices(Format::I400p10, 3);
    for kind in [1, 2] {
        for (rgb, alpha) in [(8, 1), (8, 12), (10, 8), (12, 16), (16, 10)] {
            let (header, rgba) = rgba_table(kind, 0, rgb, alpha);
            let data = SingleImage::Jpeg2000 {
                header: &header,
                packet: &packet,
            }
            .mux_jpeg2000(RGB)
            .unwrap();
            let depths = [rgb, rgb, rgb, alpha];
            assert_eq!(
                PrimaryItem::parse(&data).unwrap().pixel_depths.unwrap(),
                depths
            );
            let expected = std::array::from_fn::<_, 4, _>(|c| {
                let bytes = usize::from(depths[c]).div_ceil(8);
                let mut out = Vec::new();
                for &i in &indices {
                    out.extend_from_slice(&rgba[i as usize][c].to_le_bytes()[..bytes]);
                }
                out
            });
            for decoder in available_decoders() {
                let decoded =
                    decode_indexed_with_backend(&data, decoder.backend, DecodeLimits::default())
                        .unwrap();
                assert_eq!(decoded.image.planes, expected);
                assert_eq!(decoded.premultiplied, kind == 2);
                let native =
                    decode_native_with_backend(&data, decoder.backend, DecodeLimits::default());
                if kind == 1 {
                    assert_eq!(native.unwrap(), decoded.image);
                } else {
                    assert!(native.is_err());
                }
                assert!(decode_planar_with_backend(&data, decoder.backend).is_err());
            }
            let mut bad = data;
            let pixi = bad.windows(4).position(|w| w == b"pixi").unwrap();
            bad[pixi + 12] = if alpha == 8 { 12 } else { 8 };
            assert!(
                decode_indexed_with_backend(&bad, DecoderBackend::Auto, DecodeLimits::default())
                    .is_err()
            );
        }
    }
}

#[test]
fn indexed_alpha_requires_one_whole_image_association_and_a_valid_index() {
    let (packet, _) = indices(Format::I400, 4);
    for (kind, assoc) in [(1, 1), (2, 3), (1, u16::MAX), (0, 1), (3, 0)] {
        let (header, _) = rgba_table(kind, assoc, 8, 8);
        assert!(
            SingleImage::Jpeg2000 {
                header: &header,
                packet: &packet
            }
            .mux_jpeg2000(RGB)
            .is_err()
        );
    }
    let (header, _) = rgba_table(1, 0, 8, 8);
    let data = SingleImage::Jpeg2000 {
        header: &header,
        packet: &packet,
    }
    .mux_jpeg2000(RGB)
    .unwrap();
    assert!(
        decode_indexed_with_backend(&data, DecoderBackend::Auto, DecodeLimits::default()).is_err()
    );
}
