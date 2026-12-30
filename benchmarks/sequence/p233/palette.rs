// SPDX-License-Identifier: LGPL-3.0-or-later
//! Keep the HEIF CDEF, CMAP and PCLR orders deliberately different.
use crate::Result;
use heif_core::{
    Nclx, PrimaryItem, SingleImage,
    jpeg2000::{Channel, Mapping, PaletteColumn, PaletteTable, Property},
    uncompressed::SampleFormat,
};
use heif_j2k::*;
use std::fs::write;

pub fn run() -> Result<()> {
    let rgb = Nclx {
        primaries: 1,
        transfer: 13,
        matrix: 0,
        full_range: true,
    };
    let columns = [(5, false), (10, true), (16, true), (1, true)]
        .map(|(depth, signed)| PaletteColumn { depth, signed });
    let rows = [[0, 1, 2, 1], [31, 1023, 65535, 0], [17, 512, 32768, 1]];
    let table = PaletteTable::new(&columns, rows.into_iter().flatten().collect())?;
    for alpha in [1, 2] {
        let mut header = Property::Channels(
            [(3, 0, 2), (2, alpha, 0), (0, 0, 3), (1, 0, 1)]
                .map(|(index, kind, association)| Channel {
                    index,
                    kind,
                    association,
                })
                .to_vec(),
        )
        .to_box()?;
        header.extend(table.to_box());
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
            .to_box()?,
        );
        for format in [Format::I400, Format::I400p10, Format::I400p12] {
            let depth = format.bit_depth();
            for (case, signed, values) in [
                ("indices", false, [1, 2, 0, 1, 0]),
                ("high", false, [1, 3, 0, 1, 2]),
                ("signed", true, [2, 0, 1, 1, 2]),
                ("negative", true, [-1, 0, 1, 2, 0]),
                ("both", true, [-3, 0, 1, 2, 3]),
            ] {
                let name = format!("pclr-{depth}-{alpha}-{case}");
                let shift = if signed { 1_i32 << (depth - 1) } else { 0 };
                let image = PlanarImage {
                    width: 33,
                    height: 16,
                    format,
                    source_color: heif_pixels::ENCODE_COLOR,
                    bytes: (0..33 * 16)
                        .flat_map(|i| {
                            ((values[(i / 33 + 2 * i) % 5] + shift) as u16)
                                .to_le_bytes()
                                .into_iter()
                                .take(format.bytes_per_sample())
                        })
                        .collect(),
                };
                let mut packet = encode_packet(&image, Encoder::OpenJpeg(EncodeMode::Lossless))?;
                assert_eq!(packet[42] + 1, depth);
                if signed {
                    packet[42] |= 128;
                }
                write(format!("{name}.j2k"), &packet)?;
                let file = SingleImage::Jpeg2000 {
                    header: &header,
                    packet: &packet,
                }
                .mux_jpeg2000(rgb)?;
                let precision = PrimaryItem::parse(&file)?.pixel_depths.unwrap();
                assert_eq!(precision, [16, 10, 1, 5]);
                let valid = values.iter().all(|v| (0..3).contains(v));
                let strict =
                    decode_indexed_with_backend(&file, DecoderBackend::Auto, Default::default());
                assert_eq!(strict.is_ok(), valid);
                let out = decode_indexed_with_policy(
                    &file,
                    DecoderBackend::OpenJpeg,
                    Default::default(),
                    IndexPolicy::Clamp,
                )?;
                assert_eq!(out.premultiplied, alpha == 2);
                for (i, c) in out.image.layout.components.iter().enumerate() {
                    assert_eq!(c.depth, u16::from(precision[i]));
                    assert_eq!(
                        c.format,
                        if i == 3 {
                            SampleFormat::Unsigned
                        } else {
                            SampleFormat::Signed
                        }
                    );
                }
                if let Ok(correct) = strict {
                    assert_eq!(correct.image, out.image);
                }
                let ffmpeg = decode_indexed_with_policy(
                    &file,
                    DecoderBackend::Ffmpeg,
                    Default::default(),
                    IndexPolicy::Clamp,
                );
                if signed {
                    assert!(ffmpeg.is_err());
                } else {
                    assert_eq!(ffmpeg?.image, out.image);
                }
                assert!(decode_planar(&file).is_err());
                write(format!("{name}.planes"), out.image.planes.concat())?;
                write(format!("{name}.heif"), &file)?;
                println!("{name} {depth} {alpha} {case} {signed} {valid}");
            }
        }
    }
    Ok(())
}
