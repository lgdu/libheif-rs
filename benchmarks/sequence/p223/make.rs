// SPDX-License-Identifier: LGPL-3.0-or-later
//! Compare the actual decoded pictures and the signalled channel associations.
use heif_core::{
    AvcEntry,
    DecoderBackend::*,
    Nclx, PrimaryItem, SingleImage,
    jpeg2000::{Channel, Mapping, Property},
};
use heif_pixels::{ENCODE_COLOR, EncodeMode, Format, PlanarImage};
use std::fs::{read, write};
type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

fn ink(name: &str) -> Result<()> {
    use heif_jpeg::ColorModel;
    let bytes = read(format!("{name}.jpg"))?;
    let (header, model) = heif_jpeg::inspect_color(&bytes)?;
    let file = SingleImage::Jpeg {
        prefix: &[],
        packet: &bytes,
    }
    .mux_jpeg(header.width, header.height, false, ENCODE_COLOR)?;
    assert_eq!(PrimaryItem::parse(&file)?.data.as_ref(), bytes);
    write(format!("{name}.heif"), &file)?;
    for (target, backend) in [("jpeg", LibjpegTurbo), ("ffmpeg", Ffmpeg)] {
        let image = heif_jpeg::decode_with_backend(&file, backend)?;
        if backend == Ffmpeg {
            let raw = heif_jpeg::decode_planar_with_backend(&file, backend)?;
            assert_eq!(
                raw.source_color.matrix,
                if model == ColorModel::Ycck { 6 } else { 0 }
            );
            write(format!("{name}.planes"), raw.bytes)?;
        }
        write(format!("{name}.{target}"), image.rgb)?;
    }
    println!(
        "{}",
        match model {
            ColorModel::Ycck => "YCCK",
            ColorModel::Cmyk { .. } => "CMYK",
            _ => return Err("expected ink channels".into()),
        }
    );
    Ok(())
}

fn orders(name: &str) -> Result<()> {
    let data = read(format!("{name}.heif"))?;
    let item = PrimaryItem::parse(&data)?;
    let entry = AvcEntry::parse(item.avc_config.ok_or("missing avcC")?)?;
    assert_eq!(entry.interlaced(), name != "progressive");
    write(format!("{name}.h264"), entry.annex_b(&item.data, true)?)?;
    let (image, order) = heif_avc::decode_with_field_order(&data, Ffmpeg)?;
    assert_eq!((image.width, image.height), (96, 64));
    write(format!("{name}.ffmpeg"), image.bytes)?;
    let movie = read(format!("{name}.avcs"))?;
    let mut seq = heif_avc::SequenceDecoder::with_backend(&movie, 1, 1, Ffmpeg)?;
    assert_eq!(seq.last_field_order(), None);
    let mut frames = Vec::new();
    for i in 0..3 {
        let f = seq.next().ok_or("missing output")??;
        assert_eq!(f.index, i);
        assert_eq!(seq.last_field_order(), Some(order));
        frames.push(f);
    }
    assert!(seq.next().is_none());
    for i in [2, 0, 1] {
        let frame = &frames[i];
        assert_eq!(seq.seek_frame(i as u64)?.image.bytes, frame.image.bytes);
        assert_eq!(seq.last_field_order(), Some(order));
        assert_eq!(
            seq.seek_timestamp(frame.pts)?.image.bytes,
            frame.image.bytes
        );
        assert_eq!(seq.last_field_order(), Some(order));
    }
    let mut bs = Vec::new();
    let mut pixels = Vec::new();
    for f in frames {
        let track = seq.track();
        bs.extend(
            track
                .sample_entry(f.sample_index)
                .ok_or("missing entry")?
                .annex_b(track.samples()[f.sample_index].bytes, true)?,
        );
        pixels.extend(f.image.bytes);
    }
    write(format!("{name}-track.h264"), bs)?;
    write(format!("{name}-track.ffmpeg"), pixels)?;
    println!("{order:?}");
    Ok(())
}

fn opacity(name: &str) -> Result<()> {
    let (kind, depth) = match name {
        "straight" => (1, 12),
        "premultiplied" => (2, 8),
        _ => return Err("palette case".into()),
    };
    let indices = PlanarImage {
        width: 65,
        height: 47,
        format: Format::I400,
        bytes: (0..65 * 47).map(|i| ((i / 65 + i * 2) % 3) as u8).collect(),
        source_color: ENCODE_COLOR,
    };
    let packet =
        heif_j2k::encode_packet(&indices, heif_j2k::Encoder::OpenJpeg(EncodeMode::Lossless))?;
    let mut header = Property::Channels(
        [(2, kind, 0), (3, 0, 2), (0, 0, 3), (1, 0, 1)]
            .map(|(index, kind, association)| Channel {
                index,
                kind,
                association,
            })
            .to_vec(),
    )
    .to_box()?;
    let (mid, max) = if kind == 1 { (2033, 4095) } else { (127, 255) };
    header.extend(
        Property::Palette {
            depths: vec![depth, 8, 8, 8],
            entries: vec![0, 0, 0, 0, mid, 23, 99, 13, max, 211, 7, 252],
        }
        .to_box()?,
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
        .to_box()?,
    );
    let file = SingleImage::Jpeg2000 {
        header: &header,
        packet: &packet,
    }
    .mux_jpeg2000(Nclx {
        primaries: 1,
        transfer: 13,
        matrix: 0,
        full_range: true,
    })?;
    write(format!("{name}.heif"), &file)?;
    for (target, backend) in [("openjpeg", OpenJpeg), ("ffmpeg", Ffmpeg)] {
        let indexed = heif_j2k::decode_indexed_with_backend(&file, backend, Default::default())?;
        assert_eq!(indexed.premultiplied, kind == 2);
        assert_eq!(indexed.image.layout.components[3].depth, u16::from(depth));
        assert!(heif_j2k::decode_planar_with_backend(&file, backend).is_err());
        write(format!("{name}.{target}"), indexed.image.planes.concat())?;
    }
    Ok(())
}

fn main() -> Result<()> {
    let args = std::env::args().collect::<Vec<_>>();
    match args[1].as_str() {
        "ink" => ink(&args[2]),
        "orders" => orders(&args[2]),
        "opacity" => opacity(&args[2]),
        _ => Err("unknown comparison".into()),
    }
}
