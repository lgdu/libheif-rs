// SPDX-License-Identifier: LGPL-3.0-or-later
//! The client on the other side of these files is compiled against libheif.
use heif_core::{
    AvcEntry,
    DecoderBackend::*,
    Nclx, PrimaryItem, SingleImage,
    jpeg2000::{self, Mapping, Property},
    uncompressed::*,
};
use heif_j2k::{Encoder, HtOptions};
use heif_pixels::{ENCODE_COLOR, EncodeMode, Format, PlanarImage};
use std::fs::{read, write};
type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

fn jpeg() -> Result<()> {
    for n in 0..2 {
        let bytes = read(format!("ink{n}.jpg"))?;
        let (h, model) = heif_jpeg::inspect_color(&bytes)?;
        assert_eq!(model, heif_jpeg::ColorModel::Cmyk { adobe: n == 1 });
        let file = SingleImage::Jpeg {
            prefix: &[],
            packet: &bytes,
        }
        .mux_jpeg(h.width, h.height, false, ENCODE_COLOR)?;
        write(format!("ink{n}.heif"), &file)?;
        for (name, backend) in [("jpeg", LibjpegTurbo), ("ffmpeg", Ffmpeg)] {
            let p = heif_jpeg::decode_with_backend(&file, backend)?;
            write(format!("ink{n}.{name}"), p.rgb)?;
        }
    }
    Ok(())
}

fn avc() -> Result<()> {
    for kind in ["progressive", "interlaced", "fake-interlaced"] {
        let data = read(format!("{kind}.heif"))?;
        let item = PrimaryItem::parse(&data)?;
        let entry = AvcEntry::parse(item.avc_config.ok_or("missing avcC")?)?;
        assert_eq!(entry.interlaced(), kind != "progressive");
        assert_eq!(entry.dimensions(), (96, 64));
        write(format!("{kind}.h264"), entry.annex_b(&item.data, true)?)?;
        let image = heif_avc::decode_planar_with_backend(&data, Ffmpeg)?;
        assert_eq!((image.width, image.height), (96, 64));
        if entry.interlaced() {
            assert!(matches!(
                heif_avc::decode_planar_with_backend(&data, OpenH264),
                Err(heif_avc::Error::Unsupported(_))
            ));
        }
        write(format!("{kind}.ffmpeg"), image.bytes)?;
    }
    Ok(())
}

fn palette() -> Result<()> {
    let indices = PlanarImage {
        width: 65,
        height: 47,
        format: Format::I400,
        bytes: (0..65 * 47).map(|i| ((i / 65 + 2 * i) % 3) as u8).collect(),
        source_color: ENCODE_COLOR,
    };
    let packet = heif_j2k::encode_packet(&indices, Encoder::OpenJpeg(EncodeMode::Lossless))?;
    let nclx = Nclx {
        primaries: 1,
        transfer: 13,
        matrix: 0,
        full_range: true,
    };
    for (k, cols) in [[0, 1, 2], [2, 1, 0]].into_iter().enumerate() {
        let mut header = jpeg2000::header(false);
        header.extend(
            Property::Palette {
                depths: vec![8; 3],
                entries: vec![255, 13, 7, 8, 254, 62, 49, 22, 253],
            }
            .to_box()?,
        );
        header.extend(
            Property::Mapping(
                cols.map(|column| Mapping {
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
        .mux_jpeg2000(nclx)?;
        write(format!("index{k}.heif"), &file)?;
        for (name, backend) in [("openjpeg", OpenJpeg), ("ffmpeg", Ffmpeg)] {
            let decoded = heif_j2k::decode_native_with_backend(&file, backend, Default::default())?;
            write(format!("index{k}.{name}"), decoded.to_rgb8_interleaved()?)?;
        }
    }
    Ok(())
}

fn ht() -> Result<()> {
    let mut src = PlanarImage {
        width: 129,
        height: 65,
        format: Format::I444p10,
        bytes: Vec::new(),
        source_color: ENCODE_COLOR,
    };
    for p in 0..3 {
        for y in 0..65 {
            for x in 0..129 {
                let v = (x / 16 * 113 + p * 193 + if y == 64 { 17 } else { 0 }) % 1024;
                src.bytes.extend((v as u16).to_le_bytes());
            }
        }
    }
    let ht = heif_j2k::encode_planar(
        &src,
        Encoder::OpenJph(HtOptions {
            lossless: true,
            ..Default::default()
        }),
    )?;
    write("ht.heif", &ht)?;
    write("ht.j2k", &PrimaryItem::parse(&ht)?.data)?;
    let oj = heif_j2k::decode_planar_with_backend(&ht, OpenJpeg)?;
    assert!(oj.bytes == src.bytes);
    write("ht.openjpeg", &oj.bytes)?;
    match heif_j2k::decode_planar_with_backend(&ht, Ffmpeg) {
        Ok(p) => {
            assert!(p.bytes == src.bytes);
            write("ht.ffmpeg", p.bytes)?;
        }
        Err(heif_j2k::Error::UnverifiedReconstruction) => write("ht.ffmpeg", [])?,
        Err(e) => return Err(e.into()),
    }
    Ok(())
}

fn unci() -> Result<()> {
    let [c, a] = [Layout::yuv(10, Sampling::Yuv420), Layout::mono(12)].map(|mut l| {
        l.columns = 2;
        l.rows = 2;
        let mut image = l.blank(36, 20).unwrap();
        for (k, plane) in image.planes.iter_mut().enumerate() {
            for (i, v) in plane.chunks_exact_mut(2).enumerate() {
                let code = ((i * 47 + k * 927 + 131) % (1 << l.components[k].depth)) as u16;
                v.copy_from_slice(&code.to_le_bytes());
            }
        }
        image
    });
    for (name, method) in [
        ("zlib", Compression::Zlib),
        ("defl", Compression::Deflate),
        ("brotli", Compression::Brotli),
    ] {
        let file = c.encode_with_external_alpha(&a, false, Some((method, Units::Tile)))?;
        let pair = AlphaReader::parse(&file)?;
        let tile = pair.decode_tile(1, 1)?;
        assert_eq!((tile.width, tile.height), (18, 10));
        let decoded = pair.decode()?;
        assert!(decoded.planes[..3] == c.planes && decoded.planes[3] == a.planes[0]);
        write(format!("{name}.heif"), file)?;
        write(format!("{name}.rust"), decoded.planes.concat())?;
    }
    Ok(())
}
fn main() -> Result<()> {
    avc()?;
    jpeg()?;
    palette()?;
    ht()?;
    unci()
}
