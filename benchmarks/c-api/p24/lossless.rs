// SPDX-License-Identifier: LGPL-3.0-or-later
//! Alternate codecs and lossless switches within one process. Compare the
//! original item planes before requesting any RGB or alpha conversions.
use heif_avif::{self as av, EncoderBackend as A};
use heif_core::ImageIndex;
use heif_heic::{self as hv, EncoderBackend as H};
use heif_pixels::{
    AlphaOptions, ENCODE_COLOR,
    EncodeMode::{Lossless, Lossy},
    Format::{self, *},
    PlanarImage,
};
use std::fs;

const FORMATS: [Format; 12] = [
    I400, I420, I422, I444, I400p10, I420p10, I422p10, I444p10, I400p12, I420p12, I422p12, I444p12,
];
const MASKS: [Format; 3] = [I400p12, I400, I400p10];

fn image(format: Format, salt: usize) -> PlanarImage {
    let n = [4096, 6144, 8192, 12288][format.chroma_id() as usize];
    let mask = (1 << format.bit_depth()) - 1;
    let bytes = (0..n)
        .flat_map(|i| {
            let v: usize = match i % 257 {
                0 => 0,
                1 => mask,
                _ => (i * 817 + i / 64 * 79 + salt * 37) & mask,
            };
            (v as u16)
                .to_le_bytes()
                .into_iter()
                .take(format.bytes_per_sample())
        })
        .collect();
    PlanarImage {
        width: 64,
        height: 64,
        format,
        bytes,
        source_color: ENCODE_COLOR,
    }
}

fn plane(expected: &PlanarImage, actual: &PlanarImage, exact: bool, key: &str) {
    assert_eq!(
        (actual.width, actual.height, actual.format),
        (64, 64, expected.format),
        "{key}"
    );
    assert_eq!(expected.bytes.len(), actual.bytes.len());
    assert_eq!(
        expected.bytes == actual.bytes,
        exact,
        "{key} {:?}",
        expected.format
    );
}

enum Pair {
    Avif(A, A),
    Heic(H, H),
}

fn check(pair: Pair, f: Format, m: Format, s: u8, accept: bool) {
    let p = image(f, 1);
    let a = image(m, 2);
    let o = AlphaOptions {
        color: if s & 1 != 0 { Lossless } else { Lossy(43) },
        alpha: if s & 2 != 0 { Lossless } else { Lossy(43) },
        threads: Some(1),
        premultiplied: false,
    };
    let (name, mask) = match pair {
        Pair::Avif(x, y) => (format!("{x:?}"), format!("{y:?}")),
        Pair::Heic(x, y) => (format!("{x:?}"), format!("{y:?}")),
    };
    let key = format!("ll-{name}-{mask}-{f:?}-{m:?}-{s}");
    let (data, reader) = match pair {
        Pair::Avif(x, y) => {
            let r = av::encode_planar_with_alpha_backends(&p, &a, o, x.into(), y.into());
            if !accept {
                assert!(matches!(r, Err(av::EncodeError::Invalid(_))), "{key}");
                (None, false)
            } else {
                (Some(r.unwrap_or_else(|e| panic!("{key}: {e:?}"))), false)
            }
        }
        Pair::Heic(x, y) => {
            let r = hv::encode_planar_with_alpha_backends(&p, &a, o, x.into(), y.into());
            if !accept {
                assert!(matches!(r, Err(hv::EncodeError::Invalid(_))), "{key}");
                (None, true)
            } else {
                (Some(r.unwrap_or_else(|e| panic!("{key}: {e:?}"))), true)
            }
        }
    };
    let row = format!("{name},{mask},{f:?},{m:?},{s}");
    if let Some(file) = data {
        let index = ImageIndex::parse(&file).unwrap();
        let primary = index.primary_id();
        let aux = index.alpha_image_id(primary).unwrap().unwrap();
        assert_ne!(primary, aux);
        let read = |c: heif_pixels::PlaneView<'_>, a: heif_pixels::PlaneView<'_>, premul: bool| {
            assert!(!premul);
            (c.to_planar().unwrap(), a.to_planar().unwrap())
        };
        let (color, alpha) = if reader {
            hv::with_decoded_alpha_planes(&file, read).unwrap_or_else(|e| panic!("{key}: {e:?}"))
        } else {
            av::with_decoded_alpha_planes(&file, read).unwrap_or_else(|e| panic!("{key}: {e:?}"))
        };
        plane(&p, &color, s & 1 != 0, &key);
        plane(&a, &alpha, s & 2 != 0, &key);
        fs::write(format!("{key}.heif"), file).unwrap();
        fs::write(format!("{key}.raw"), [color.bytes, alpha.bytes].concat()).unwrap();
        println!("{row},{primary},{aux},accepted");
    } else {
        println!("{row},,,rejected");
    }
}

#[cfg(p24_codecs)]
mod reversible;
fn main() {
    #[cfg(p24_codecs)]
    if std::env::args().nth(1).as_deref() == Some("--wavelet") {
        reversible::run().unwrap();
        return;
    }
    if std::env::args().nth(1).as_deref() == Some("--optional") {
        for backend in [A::Rav1e, A::Svt] {
            assert!(backend.available());
        }
        assert!(H::Kvazaar.available());
        let svt = A::Svt.version().unwrap();
        eprintln!("SVT {svt}");
        let modern = svt
            .trim_start_matches('v')
            .split('.')
            .next()
            .unwrap()
            .parse::<u32>()
            .unwrap()
            >= 3;
        assert_eq!(
            av::Av1EncoderParameters::new(A::Svt)
                .unwrap()
                .supports_lossless(),
            modern,
            "mismatched SVT headers and runtime {svt}"
        );
        for f in FORMATS {
            for m in MASKS {
                check(
                    Pair::Heic(H::Kvazaar, H::X265),
                    f,
                    m,
                    3,
                    matches!(f, I400 | I420),
                );
                check(Pair::Heic(H::X265, H::Kvazaar), f, m, 3, m == I400);
                check(Pair::Avif(A::Rav1e, A::Aom), f, m, 3, false);
                check(
                    Pair::Avif(A::Svt, A::Aom),
                    f,
                    m,
                    3,
                    modern && matches!(f, I420 | I420p10),
                );
                check(Pair::Avif(A::Aom, A::Svt), f, m, 3, false);
                check(Pair::Avif(A::Aom, A::Rav1e), f, m, 3, false);
            }
        }
        for f in [I400, I420] {
            for s in [3, 1, 0, 2] {
                check(Pair::Heic(H::Kvazaar, H::Kvazaar), f, I400, s, true);
            }
        }
    } else {
        for f in FORMATS {
            for m in MASKS {
                for s in [3, 1, 0, 2] {
                    check(Pair::Heic(H::X265, H::X265), f, m, s, true);
                    check(Pair::Avif(A::Aom, A::Aom), f, m, s, true);
                }
            }
        }
    }
}
