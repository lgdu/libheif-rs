// SPDX-License-Identifier: LGPL-3.0-or-later
//! Additional reversible encoders, including phased grids. Save only to
//! the temporary client directory for the independent file-based readers.
use super::*;
use heif_avc as avc;
use heif_core::{
    DecoderBackend::Ffmpeg,
    PrimaryItem,
    uncompressed::{Layout, Sampling},
};
use heif_j2k::{self as j2k, DecodeLimits, Encoder, GridComponents, HtOptions, ReferenceGrid};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

fn emit(
    key: &str,
    codec: &str,
    f: &str,
    origin: (u32, u32),
    file: &[u8],
    data: &[u8],
    backend: &str,
) -> Result<()> {
    fs::write(format!("{key}.heif"), file)?;
    fs::write(format!("{key}.raw"), data)?;
    let (x, y) = origin;
    println!("{key},{codec},{f},{x},{y},{backend}");
    Ok(())
}

pub(super) fn run() -> Result<()> {
    for f in FORMATS {
        let p = image(f, 1);
        let avc = avc::encode_planar(
            &p,
            avc::EncoderOptions {
                lossless: true,
                ..Default::default()
            },
        );
        if f.bit_depth() <= 10 {
            let avc = avc?;
            let a = avc::decode_planar_with_backend(&avc, Ffmpeg)?;
            plane(&p, &a, true, "x264");
            emit(
                &format!("x264-{f:?}"),
                "x264",
                &format!("{f:?}"),
                (0, 0),
                &avc,
                &p.bytes,
                "exact",
            )?;
        } else {
            assert!(matches!(avc, Err(avc::Error::Unsupported(_))));
        }
        let packed = j2k::encode_planar(&p, Encoder::OpenJpeg(Lossless))?;
        let read = j2k::decode_planar_with_backend(&packed, heif_core::DecoderBackend::OpenJpeg)?;
        plane(&p, &read, true, "OpenJPEG");
        emit(
            &format!("oj-{f:?}"),
            "OpenJPEG",
            &format!("{f:?}"),
            (0, 0),
            &packed,
            &p.bytes,
            "exact",
        )?;
        for origin in [(12, 8), (13, 8), (12, 9), (13, 9)] {
            let key = format!("jph-{f:?}-{}-{}", origin.0, origin.1);
            let mut grid = GridComponents {
                grid: ReferenceGrid {
                    image: origin,
                    tile: (3, 3),
                },
                width: 137,
                height: 111,
                format: f,
                source_color: ENCODE_COLOR,
                bytes: vec![],
            };
            let n = grid.required_bytes()? / f.bytes_per_sample();
            grid.bytes = (0..n)
                .flat_map(|i| {
                    let k = ((i * 1879 + i / 73 * 571 + 97) & ((1 << f.bit_depth()) - 1)) as u16;
                    k.to_le_bytes().into_iter().take(f.bytes_per_sample())
                })
                .collect();
            let file = grid.encode_ht(HtOptions {
                lossless: true,
                decompositions: 3,
                tile: Some((80, 64)),
                tlm: true,
                ..Default::default()
            })?;
            let item = PrimaryItem::parse(&file)?;
            let codestream = j2k::Codestream::parse(&item.data)?;
            assert!(codestream.high_throughput && codestream.reversible && codestream.levels == 3);
            fs::write(format!("{key}.j2k"), &item.data)?;
            let decoded = j2k::decode_resolution(&file, 0, DecodeLimits::default())?;
            assert_eq!(
                (decoded.grid, decoded.width, decoded.height, decoded.format),
                (grid.grid, 137, 111, f)
            );
            assert!(decoded.bytes == grid.bytes, "{key}");
            let status = match j2k::decode_planar_with_backend(&file, Ffmpeg) {
                Ok(other) => {
                    assert!(other.bytes == grid.bytes && other.format == f, "{key}");
                    "exact"
                }
                Err(j2k::Error::UnverifiedReconstruction) => "unverified",
                Err(j2k::Error::Container(heif_core::ItemError::Unsupported(_))) => "phased",
                Err(j2k::Error::Decode(Ffmpeg)) => "decode-error",
                Err(e) => return Err(e.into()),
            };
            emit(
                &key,
                "OpenJPH",
                &format!("{f:?}"),
                origin,
                &file,
                &grid.bytes,
                status,
            )?;
        }
    }
    for (chroma, layout) in [
        ("I400p16", Layout::mono(16)),
        ("I420p16", Layout::yuv(16, Sampling::Yuv420)),
        ("I422p16", Layout::yuv(16, Sampling::Yuv422)),
        ("I444p16", Layout::yuv(16, Sampling::Full)),
    ] {
        let mut p = layout.blank(64, 64)?;
        for (id, v) in p.planes.iter_mut().enumerate() {
            for (i, x) in v.chunks_exact_mut(2).enumerate() {
                x.copy_from_slice(&((i * 2039 + id * 793) as u16).to_le_bytes());
            }
        }
        let file = j2k::encode_native(&p, Encoder::OpenJpeg(Lossless))?;
        let r = j2k::decode_native_with_backend(
            &file,
            heif_core::DecoderBackend::OpenJpeg,
            DecodeLimits::default(),
        )?;
        assert!(r.planes == p.planes);
        emit(
            &format!("oj-{chroma}"),
            "OpenJPEG",
            chroma,
            (0, 0),
            &file,
            &p.planes.concat(),
            "exact",
        )?;
    }
    Ok(())
}
