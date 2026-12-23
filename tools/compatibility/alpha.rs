// SPDX-License-Identifier: LGPL-3.0-or-later
// This test links only the Rust implementation. Its reference process builds
// against the pinned libheif headers and exchanges tight planes or whole files.
use Format::*;
use codec::{AlphaOptions, DecodeError, EncodeMode, Format, PlanarImage, PlanarInfo, WideFormat};
use heif_core::{FileType, ImageIndex, PrimaryItem};
use std::{
    env, fs,
    io::Write,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

const WIDTH: u32 = 65;
const HEIGHT: u32 = 67;
const FORMATS: [Format; 12] = [
    I400, I420, I422, I444, I400p10, I420p10, I422p10, I444p10, I400p12, I420p12, I422p12, I444p12,
];

#[derive(Clone, Copy, Debug)]
enum Sample {
    Planar(Format),
    Rgb8(Format), // Native layout after conversion to YUV420 or GBR.
}

impl Sample {
    fn format(self) -> Format {
        match self {
            Self::Planar(fmt) | Self::Rgb8(fmt) => fmt,
        }
    }

    fn encode(self, mode: EncodeMode, offset: u32) -> (Vec<u8>, Vec<u8>) {
        match self {
            Self::Planar(format) => {
                let image = pattern(format, false, offset).0;
                let file = codec::encode_planar(&image, mode).unwrap();
                (image.bytes, file)
            }
            Self::Rgb8(_) => {
                let rgb = (0..WIDTH * HEIGHT * 3)
                    .map(|i| (i * 23 + i / 7 + offset) as u8)
                    .collect::<Vec<_>>();
                let file = match mode {
                    EncodeMode::Lossy(q) => codec::encode(&rgb, WIDTH, HEIGHT, q),
                    EncodeMode::Lossless => codec::encode_lossless(&rgb, WIDTH, HEIGHT),
                }
                .unwrap();
                (rgb, file)
            }
        }
    }
}

struct Reference(PathBuf);

impl Drop for Reference {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

impl Reference {
    fn build(fixture: &str) -> Self {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let directory = root.join("target/libheif-bench");
        let program = directory.join(format!("{fixture}-{CONTAINER}-{}", std::process::id()));
        let status = Command::new(env::var_os("CC").unwrap_or_else(|| "cc".into()))
            .current_dir(&directory)
            .args(["-std=c11", "-Wall", "-Wextra", "-Iinstall/include"])
            .arg(format!("-DWIDTH={WIDTH}"))
            .arg(format!("-DHEIGHT={HEIGHT}"))
            .arg(root.join("tools/compatibility/alpha.c"))
            .args([
                "-Linstall/lib",
                "-Wl,-rpath,$ORIGIN/install/lib",
                "-lheif",
                "-o",
            ])
            .arg(&program)
            .status()
            .expect("run benchmarks/libheif/build.sh first");
        assert!(status.success(), "failed to compile the libheif reference");
        Self(program)
    }

    fn run(
        &self,
        samples: &[Sample],
        primary: u32,
        fixture: &str,
        mode: &str,
        input: &[u8],
    ) -> Vec<u8> {
        let mut cmd = Command::new(&self.0);
        cmd.args([CONTAINER, fixture, mode, &primary.to_string()]);
        for sample in samples {
            let format = sample.format();
            cmd.arg(["400", "420", "422", "444"][usize::from(format.chroma_id())]);
            match sample {
                Sample::Planar(_) => cmd.arg(format.bit_depth().to_string()),
                Sample::Rgb8(_) => cmd.arg("rgb"),
            };
        }
        let mut child = cmd
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child.stdin.take().unwrap().write_all(input).unwrap();
        let output = child.wait_with_output().unwrap();
        assert!(
            output.status.success(),
            "{CONTAINER} {samples:?} primary={primary} {fixture} {mode}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        output.stdout
    }
}

fn pattern(format: Format, prem: bool, offset: u32) -> (PlanarImage, Vec<u8>) {
    let max = (1u32 << format.bit_depth()) - 1;
    let push = |bytes: &mut Vec<u8>, sample: u32| {
        bytes.extend_from_slice(&sample.to_le_bytes()[..format.bytes_per_sample()]);
    };
    let opacity = |x: u32, y: u32| match x {
        0..=7 => 0,
        56.. => max,
        _ => (x * 73 + y * 19) & max,
    };
    let mut bytes = Vec::new();
    let mut alpha = Vec::new();
    for plane in 0..format.plane_count() {
        let (dx, dy) = if plane == 0 {
            (1, 1)
        } else {
            (
                format.chroma_divisor() as u32,
                format.chroma_divisor_y() as u32,
            )
        };
        let base = if plane == 0 {
            0
        } else {
            1 << (format.bit_depth() - 1)
        };
        for y in 0..HEIGHT.div_ceil(dy) {
            for x in 0..WIDTH.div_ceil(dx) {
                let a = opacity(x * dx, y * dy);
                if plane == 0 {
                    push(&mut alpha, a);
                }
                let value = (x * 17 + y * 41 + 157 * plane as u32 + offset) & max;
                let sample = if prem {
                    (value * a + base * (max - a) + max / 2) / max
                } else {
                    value
                };
                push(&mut bytes, sample);
            }
        }
    }
    (
        PlanarImage {
            width: WIDTH,
            height: HEIGHT,
            source_color: heif_pixels::ENCODE_COLOR,
            format,
            bytes,
        },
        alpha,
    )
}

fn same_bytes(a: &[u8], b: &[u8], name: &str) {
    if a != b {
        let i = a
            .iter()
            .zip(b)
            .position(|(x, y)| x != y)
            .unwrap_or(a.len().min(b.len()));
        panic!(
            "{name} differs at byte {i}, lengths {} and {}",
            a.len(),
            b.len()
        );
    }
}

fn same_item(a: &[u8], b: &[u8], alpha: bool) {
    let item = |index: &ImageIndex<'_>| {
        let id = index.primary().unwrap().id;
        if alpha {
            index.auxiliary_images(id).next().unwrap()
        } else {
            id
        }
    };
    let left = ImageIndex::parse(a).unwrap();
    let right = ImageIndex::parse(b).unwrap();
    let x = left.resolve(item(&left)).unwrap();
    let y = right.resolve(item(&right)).unwrap();
    assert_eq!(x.hevc_config, y.hevc_config);
    assert_eq!(x.av1_config, y.av1_config);
    same_bytes(
        &x.data,
        &y.data,
        if alpha {
            "alpha payload"
        } else {
            "color payload"
        },
    );
}

#[test]
fn reused_alpha_outputs_are_checked_together() {
    let (source, mask) = pattern(Format::I420, true, 0);
    let options = AlphaOptions {
        threads: Some(1),
        premultiplied: true,
        ..AlphaOptions::new(EncodeMode::Lossless)
    };
    let file = codec::encode_planar_with_alpha(&source, &mask, options).unwrap();
    let opaque = codec::encode_planar(&source, options.color).unwrap();
    let (c, a) = (source.bytes.len(), mask.len());
    let mut color = vec![0x55; c];
    let mut alpha = vec![0xaa; a];
    for (n, m, required) in [(c - 1, a, c), (c, a - 1, a), (0, 0, c)] {
        assert_eq!(
            codec::decode_planar_with_alpha_into(&file, &mut color[..n], &mut alpha[..m]),
            Err(DecodeError::OutputTooSmall { required })
        );
    }
    for threads in [0, 65] {
        assert_eq!(
            codec::decode_planar_with_alpha_into_and_threads(
                &file, &mut color, &mut alpha, threads
            ),
            Err(DecodeError::Invalid("thread count"))
        );
    }
    assert!(codec::decode_planar_with_alpha_into(&opaque, &mut color, &mut alpha).is_err());
    assert!(color.iter().all(|&x| x == 0x55));
    assert!(alpha.iter().all(|&x| x == 0xaa));
    let (info, prem) =
        codec::decode_planar_with_alpha_into_and_threads(&file, &mut color, &mut alpha, 2).unwrap();
    assert!(prem);
    assert_eq!(info.byte_len, c);
    same_bytes(&color, &source.bytes, "reused color");
    same_bytes(&alpha, &mask, "reused alpha");
    #[cfg(feature = "bench")]
    {
        let mut timer = codec::bench::Timing::default();
        let measured = codec::bench::decode_planar_with_alpha_into(
            &file,
            &mut color,
            &mut alpha,
            1,
            Some(&mut timer),
        )
        .unwrap();
        assert_eq!(measured, (info, prem));
        assert!(timer.calls > 0);
    }
}

fn compare(reference: &Reference, format: Format, options: AlphaOptions) {
    use EncodeMode::{Lossless, Lossy};
    let prem = options.premultiplied;
    let fixture = if prem { "prem" } else { "straight" };
    eprintln!("{CONTAINER} {format:?} {options:?}");
    let (source, mask) = pattern(format, prem, 0);
    let input = [source.bytes.as_slice(), mask.as_slice()].concat();
    let encoded = codec::encode_planar_with_alpha(&source, &mask, options).unwrap();
    let samples = [Sample::Planar(format)];
    let encode = |mode| reference.run(&samples, 1, fixture, mode, &input);
    let common_mode = |mode| match mode {
        Lossy(80) => "q80",
        Lossy(42) => "q42",
        Lossless => "lossless",
        _ => unreachable!(),
    };
    match (options.color, options.alpha) {
        (c, a) if c == a => same_bytes(&encoded, &encode(common_mode(c)), "container"),
        (Lossy(80), Lossy(42)) if CONTAINER == "avif" => {
            same_bytes(&encoded, &encode("alpha42"), "alpha-quality")
        }
        (Lossy(80), Lossless) if CONTAINER == "avif" => {
            same_bytes(&encoded, &encode("alpha-lossless"), "lossless-alpha")
        }
        // x265 exposes no separate alpha quality, and libaom cannot disable
        // lossless coding for just the alpha item of a lossless picture.
        // Compare both coded items to independent libheif encodes instead.
        (c, a) => {
            same_item(&encoded, &encode(common_mode(c)), false);
            same_item(&encoded, &encode(common_mode(a)), true);
        }
    }
    let expected = reference.run(&samples, 1, fixture, "decode", &encoded);
    let (color, rest) = expected.split_at(source.bytes.len());
    let (alpha, wide) = rest.split_at(mask.len());
    let image = codec::decode_planar_with_alpha(&encoded).unwrap();
    assert_eq!((image.color.width, image.color.height), (WIDTH, HEIGHT));
    assert_eq!(image.color.format, format);
    assert_eq!(image.color.source_color, source.source_color);
    assert_eq!(image.premultiplied, prem);
    same_bytes(&image.color.bytes, color, "native color");
    same_bytes(&image.alpha, alpha, "native alpha");
    // Exercise odd addresses and preserve the guard bytes around each output.
    let mut pixels = vec![0x55; color.len() + 2];
    let mut coverage = vec![0xaa; alpha.len() + 2];
    let (info, flag) =
        codec::decode_planar_with_alpha_into(&encoded, &mut pixels[1..], &mut coverage[1..])
            .unwrap();
    assert_eq!(flag, prem);
    assert_eq!(
        info,
        PlanarInfo {
            width: WIDTH,
            height: HEIGHT,
            format,
            source_color: source.source_color,
            byte_len: color.len(),
        }
    );
    same_bytes(&pixels[1..=color.len()], color, "reused color");
    same_bytes(&coverage[1..=alpha.len()], alpha, "reused alpha");
    assert_eq!((pixels[0], pixels[color.len() + 1]), (0x55, 0x55));
    assert_eq!((coverage[0], coverage[alpha.len() + 1]), (0xaa, 0xaa));
    if options.color == Lossless {
        same_bytes(color, &source.bytes, "lossless color");
    }
    if options.alpha == Lossless {
        same_bytes(alpha, &mask, "lossless alpha");
    }
    let wide_len = (WIDTH * HEIGHT * 8) as usize;
    assert_eq!(wide.len(), wide_len * 2);
    for (order, data) in [WideFormat::RgbaLe, WideFormat::RgbaBe]
        .into_iter()
        .zip(wide.chunks_exact(wide_len))
    {
        let (output, flag) =
            codec::decode_wide_rgba_with_precision(&encoded, order, codec::AlphaPrecision::Libheif)
                .unwrap();
        assert_eq!((output.width, output.height, flag), (WIDTH, HEIGHT, prem));
        assert_eq!(output.bit_depth, format.bit_depth().max(10));
        assert_eq!(output.source_color, source.source_color);
        assert_eq!(output.format, order);
        same_bytes(&output.bytes, data, "wide RGBA");
    }
}

#[test]
#[ignore = "requires benchmarks/libheif/build.sh and a C compiler"]
fn planar_alpha_matches_libheif() {
    use EncodeMode::{Lossless, Lossy};
    let reference = Reference::build("alpha");
    for format in FORMATS {
        for color in [Lossy(80), Lossless] {
            for premultiplied in [false, true] {
                compare(
                    &reference,
                    format,
                    AlphaOptions {
                        premultiplied,
                        ..AlphaOptions::new(color)
                    },
                );
            }
        }
    }
    for format in [I420, I422p10, I444p12] {
        for (color, alpha) in [
            (Lossy(80), Lossy(42)),
            (Lossy(80), Lossless),
            (Lossless, Lossy(42)),
        ] {
            compare(
                &reference,
                format,
                AlphaOptions {
                    color,
                    alpha,
                    premultiplied: true,
                    threads: None,
                },
            );
        }
    }
}

fn compare_collection(
    reference: &Reference,
    samples: &[Sample],
    mode: EncodeMode,
    primaries: &[u32],
) {
    let quality = match mode {
        EncodeMode::Lossy(80) => "q80",
        EncodeMode::Lossless => "lossless",
        _ => unreachable!(),
    };
    // Distinct pixels expose swapped IDs or repeated extents even when
    // every image has the same property associations.
    let (sources, singles): (Vec<_>, Vec<_>) = samples
        .iter()
        .enumerate()
        .map(|(i, sample)| sample.encode(mode, [0, 71, 137, 229][i]))
        .unzip();
    let files = singles.iter().map(Vec::as_slice).collect::<Vec<_>>();
    let input = sources.concat();
    for &primary in primaries {
        eprintln!("{CONTAINER} {samples:?} {mode:?} collection primary={primary}");
        let run = |command, bytes| reference.run(samples, primary, "collection", command, bytes);
        let original = run(quality, &input);
        let file = heif_core::mux_images(&files, primary).unwrap();
        assert_eq!(
            FileType::parse(&original).unwrap(),
            FileType::parse(files[primary as usize - 1]).unwrap()
        );
        same_bytes(&file, &original, "collection");

        let index = ImageIndex::parse(&original).unwrap();
        assert_eq!(index.primary_id(), primary);
        assert!(
            index
                .top_level_images()
                .map(|item| item.id)
                .eq(1..=samples.len() as u32)
        );
        assert_eq!(index.references().count(), 0);
        let expected = run("decode", &file);
        let mut remaining = expected.as_slice();
        for (id, (&sample, source)) in (1..).zip(samples.iter().zip(&sources)) {
            let format = sample.format();
            let size = PlanarInfo::required_bytes(WIDTH, HEIGHT, format).unwrap();
            let (pixels, rest) = remaining.split_at(size);
            remaining = rest;
            let image = codec::decode_item_planar(&original, id).unwrap();
            assert_eq!((image.width, image.height), (WIDTH, HEIGHT));
            assert_eq!(image.format, format);
            let mut color = heif_pixels::ENCODE_COLOR;
            if matches!(sample, Sample::Rgb8(I444)) {
                color.matrix = 0;
            }
            assert_eq!(image.source_color, color);
            // The RGB8 lossy image omits colr, even beside a planar image
            // with identical decoded NCLX. No item may inherit its neighbour's profile.
            let item = index.resolve(id).unwrap();
            let single = PrimaryItem::parse(files[id as usize - 1]).unwrap();
            assert_eq!(
                item.color,
                (!matches!(sample, Sample::Rgb8(I420))).then_some(color)
            );
            assert_eq!(item.av1_config, single.av1_config);
            assert_eq!(item.hevc_config, single.hevc_config);
            same_bytes(&item.data, &single.data, "collection coded payload");
            same_bytes(&image.bytes, pixels, "collection native planes");
            if id == primary {
                let selected = codec::decode_planar(&original).unwrap();
                assert_eq!(selected.format, format);
                same_bytes(&selected.bytes, pixels, "collection primary planes");
            }
            if mode == EncodeMode::Lossless {
                match sample {
                    Sample::Planar(_) => same_bytes(pixels, source, "lossless collection"),
                    Sample::Rgb8(_) => {
                        let rgb = codec::decode_item(&original, id).unwrap();
                        same_bytes(&rgb.rgb, source, "lossless RGB8");
                    }
                }
            }
        }
        assert!(remaining.is_empty());
    }
}

#[test]
#[ignore = "requires benchmarks/libheif/build.sh and a C compiler"]
fn planar_collection_matches_libheif() {
    let reference = Reference::build("collection");
    for format in FORMATS {
        for mode in [EncodeMode::Lossy(80), EncodeMode::Lossless] {
            compare_collection(&reference, &[Sample::Planar(format); 3], mode, &[2]);
        }
    }
}

#[test]
#[ignore = "requires benchmarks/libheif/build.sh and a C compiler"]
fn mixed_collection_matches_libheif() {
    use Sample::{Planar, Rgb8};
    let reference = Reference::build("mixed");
    for mode in [EncodeMode::Lossy(80), EncodeMode::Lossless] {
        // Every native format serves as primary and shares its collection
        // with three other sampling layouts spanning all three bit depths.
        for group in [
            [I400p10, I420, I422p12, I444p10],
            [I400p12, I420p10, I422, I444p12],
            [I400, I420p12, I422p10, I444],
        ] {
            compare_collection(&reference, &group.map(Planar), mode, &[1, 2, 3, 4]);
        }
        // Distinguish profiles even with matching depth, sampling and size.
        let fmt = if mode == EncodeMode::Lossless {
            I444
        } else {
            I420
        };
        for pair in [
            [Planar(I420), Planar(I444p12)],
            [Rgb8(fmt), Planar(fmt)],
            [Planar(fmt), Rgb8(fmt)],
        ] {
            compare_collection(&reference, &pair, mode, &[1, 2]);
        }
    }
}
