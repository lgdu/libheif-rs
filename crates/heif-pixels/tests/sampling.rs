// SPDX-License-Identifier: LGPL-3.0-or-later
// The four upstream test vectors and reference cases below are adapted from
// libheif v1.23.7 tests/conversion.cc, under the following MIT license:
//
// Copyright (c) 2019 Dirk Farin <dirk.farin@gmail.com>
//
// Permission is hereby granted, free of charge, to any person obtaining a copy
// of this software and associated documentation files (the "Software"), to deal
// in the Software without restriction, including without limitation the rights
// to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
// copies of the Software, and to permit persons to whom the Software is
// furnished to do so, subject to the following conditions:
//
// The above copyright notice and this permission notice shall be included in all
// copies or substantial portions of the Software.
//
// THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
// IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
// FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
// AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
// LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
// OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
// SOFTWARE.
use heif_pixels::{
    ChromaFilter::{Average, Bilinear, Nearest},
    ENCODE_COLOR, Format, PixelError, PlanarImage, PlanarInfo,
};

const FORMATS: [[Format; 3]; 3] = [
    [Format::I420, Format::I422, Format::I444],
    [Format::I420p10, Format::I422p10, Format::I444p10],
    [Format::I420p12, Format::I422p12, Format::I444p12],
];

fn image(width: u32, height: u32, format: Format, seed: &mut u32) -> PlanarImage {
    let bits = format.bit_depth();
    let len = PlanarInfo::required_bytes(width, height, format).unwrap();
    let mut bytes = vec![0; len];
    for (i, word) in bytes
        .chunks_exact_mut(format.bytes_per_sample())
        .enumerate()
    {
        let value = if i < (width * height) as usize {
            1 << (bits - 1)
        } else {
            *seed = seed.wrapping_mul(1103515245).wrapping_add(12345);
            (*seed >> 8) & ((1 << bits) - 1)
        };
        word.copy_from_slice(&value.to_le_bytes()[..word.len()]);
    }
    PlanarImage {
        width,
        height,
        source_color: ENCODE_COLOR,
        format,
        bytes,
    }
}

// tests/conversion.cc:777 and :827. The odd result is the upper-left
// 5x5 crop of each expected 6x6 plane.
fn upstream_8bit(size: u32) {
    let mut src = image(size, size, Format::I420, &mut 0);
    let count = (size * size) as usize;
    src.bytes[count..].copy_from_slice(&[
        10, 40, 80, 100, 240, 160, 180, 200, 220, 255, 200, 160, 50, 0, 80, 100, 40, 20,
    ]);
    let expected = [
        [
            10, 18, 33, 50, 70, 80, 33, 47, 76, 93, 98, 100, 78, 106, 162, 178, 153, 140, 120, 148,
            203, 216, 189, 175, 160, 173, 198, 209, 206, 205, 180, 185, 195, 205, 215, 220,
        ],
        [
            255, 241, 214, 190, 170, 160, 204, 190, 163, 148, 143, 140, 101, 88, 63, 63, 88, 100,
            63, 49, 23, 24, 51, 65, 88, 73, 44, 31, 34, 35, 100, 85, 55, 35, 25, 20,
        ],
    ];
    let dst = src.resample_chroma(Format::I444, Bilinear).unwrap();
    assert_eq!(dst.bytes.len(), 3 * count);
    for (plane, expected) in dst.bytes[count..].chunks_exact(count).zip(expected) {
        for y in 0..size as usize {
            let w = size as usize;
            assert_eq!(&plane[y * w..][..w], &expected[y * 6..][..w]);
        }
    }
}

#[test]
fn upstream_bilinear() {
    upstream_8bit(6);
}

#[test]
fn upstream_bilinear_odd() {
    upstream_8bit(5);
}

// tests/conversion.cc:874.
#[test]
fn upstream_bilinear_12bit() {
    let mut src = image(4, 4, Format::I420p12, &mut 0);
    let chroma = [0u16, 4095, 4095, 0, 4095, 1000, 2000, 3000];
    src.bytes[32..].copy_from_slice(&chroma.map(u16::to_le_bytes).concat());
    let dst = src.resample_chroma(Format::I444p12, Bilinear).unwrap();
    assert_eq!(dst.format.bit_depth(), 12);
    let expected = [
        0u16, 1024, 3071, 4095, 1024, 1536, 2559, 3071, 3071, 2559, 1536, 1024, 4095, 3071, 1024,
        0, 4095, 3321, 1774, 1000, 3571, 3053, 2018, 1500, 2524, 2518, 2506, 2500, 2000, 2250,
        2750, 3000,
    ];
    assert_eq!(&dst.bytes[32..], expected.map(u16::to_le_bytes).concat());
}

fn samples(image: &PlanarImage) -> Vec<u32> {
    image
        .bytes
        .chunks_exact(image.format.bytes_per_sample())
        .map(|s| u32::from(s[0]) + 256 * u32::from(s.get(1).copied().unwrap_or(0)))
        .collect()
}

// tests/conversion.cc:942. Preserve its random sequence at 8 and 12 bits,
// then test 10 bits, 4:2:2 and the explicit nearest-neighbour extension.
#[test]
fn upstream_all_small_sizes_and_additional_filters() {
    let mut seed = 12345;
    let mut seed_422 = 37;
    for index in [0, 2, 1] {
        let [i420, i422, i444] = FORMATS[index];
        for from in [i420, i422] {
            for h in 1..=9 {
                for w in 1..=9 {
                    let src = image(
                        w,
                        h,
                        from,
                        if from == i420 {
                            &mut seed
                        } else {
                            &mut seed_422
                        },
                    );
                    let input = samples(&src);
                    let (w, h) = (w as usize, h as usize);
                    let (cw, ch) = (w.div_ceil(2), h.div_ceil(from.chroma_divisor_y()));
                    let taps = |i: usize, n: usize| {
                        let near = i / 2;
                        let far = if i % 2 == 0 {
                            near.saturating_sub(1)
                        } else {
                            (near + 1).min(n - 1)
                        };
                        (near, far)
                    };
                    for filter in [Bilinear, Nearest] {
                        let dst = src.resample_chroma(i444, filter).unwrap();
                        assert_eq!(
                            (dst.width, dst.height, dst.format),
                            (src.width, src.height, i444)
                        );
                        assert_eq!(dst.source_color, src.source_color);
                        let output = samples(&dst);
                        assert_eq!(output.len(), 3 * w * h);
                        assert_eq!(&output[..w * h], &input[..w * h]);
                        for p in 0..2 {
                            let get = |x, y| input[w * h + p * cw * ch + y * cw + x];
                            for y in 0..h {
                                let (ny, fy) = if from == i420 { taps(y, ch) } else { (y, y) };
                                for x in 0..w {
                                    let (nx, fx) = taps(x, cw);
                                    let expected = if filter == Nearest {
                                        get(nx, ny)
                                    } else {
                                        (9 * get(nx, ny)
                                            + 3 * get(fx, ny)
                                            + 3 * get(nx, fy)
                                            + get(fx, fy)
                                            + 8)
                                            / 16
                                    };
                                    assert_eq!(output[(p + 1) * w * h + y * w + x], expected);
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

#[test]
fn averages_round_once_and_keep_partial_edges() {
    for [i420, i422, i444] in FORMATS {
        for (w, h) in [(1, 1), (1, 7), (7, 1), (2, 2), (5, 3), (8, 7)] {
            let src = image(w, h, i444, &mut 739);
            let input = samples(&src);
            let (w, h) = (w as usize, h as usize);
            for target in [i420, i422] {
                let dst = src.resample_chroma(target, Average).unwrap();
                let output = samples(&dst);
                let dy = target.chroma_divisor_y();
                let mut expected = input[..w * h].to_vec();
                for plane in input[w * h..].chunks_exact(w * h) {
                    for y in (0..h).step_by(dy) {
                        for x in (0..w).step_by(2) {
                            let mut sum = 0;
                            let mut n = 0;
                            for row in y..(y + dy).min(h) {
                                for col in x..(x + 2).min(w) {
                                    sum += plane[row * w + col];
                                    n += 1;
                                }
                            }
                            expected.push((sum + n / 2) / n);
                        }
                    }
                }
                // Includes the bottom-right U and V samples on odd-width
                // 4:2:2 output, which have no defined v1.23.7 counterpart.
                assert_eq!(output, expected);
            }
        }
    }
}

#[test]
fn reject_invalid_layout_depth_and_matrix_without_fallback() {
    for [i420, i422, i444] in FORMATS {
        for (from, to, filter) in [
            (i420, i420, Bilinear),
            (i420, i422, Nearest),
            (i422, i420, Average),
            (i444, i422, Bilinear),
            (i420, i444, Average),
            (i444, i420, Nearest),
            (Format::I400, i444, Nearest),
            (i444, Format::I400, Average),
            (Format::I420, Format::I444p12, Bilinear),
            (Format::I444p12, Format::I420p10, Average),
        ] {
            assert!(matches!(
                image(5, 3, from, &mut 0).resample_chroma(to, filter),
                Err(PixelError::Layout)
            ));
        }
        let mut src = image(5, 3, i444, &mut 0);
        src.source_color.matrix = 0;
        assert!(matches!(
            src.resample_chroma(i420, Average),
            Err(PixelError::UnsupportedMatrix)
        ));
        src.source_color = ENCODE_COLOR;
        if i444.bit_depth() > 8 {
            *src.bytes.last_mut().unwrap() |= 1 << (i444.bit_depth() - 8);
            assert!(matches!(
                src.resample_chroma(i420, Average),
                Err(PixelError::Layout)
            ));
        }
        src.bytes.pop();
        assert!(matches!(
            src.resample_chroma(i422, Average),
            Err(PixelError::Layout)
        ));
        src.width = u32::MAX;
        assert!(matches!(
            src.resample_chroma(i420, Average),
            Err(PixelError::Limit)
        ));
    }
}

// Run after benchmarks/libheif/build.sh:
// cargo test --locked -p heif-pixels --test sampling -- --ignored
#[test]
#[ignore = "requires the pinned libheif reference build and a C compiler"]
fn compare_chroma_sampling_with_libheif() {
    use std::io::Write;
    use std::path::Path;
    use std::process::{Command, Stdio};
    use std::{env, fs};

    let install = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/libheif-bench/install");
    let scratch = env::temp_dir().join(format!("heif-sampling-{}", std::process::id()));
    fs::create_dir(&scratch).unwrap();
    let exe = scratch.join("reference");
    let status = Command::new("cc")
        .args(["-std=c11", "-Wall", "-Werror", "tests/sampling.c"])
        .arg("-I")
        .arg(install.join("include"))
        .arg("-L")
        .arg(install.join("lib"))
        .arg(format!("-Wl,-rpath,{}", install.join("lib").display()))
        .args(["-lheif", "-o"])
        .arg(&exe)
        .status()
        .unwrap();
    assert!(status.success());
    let mut seed = 12345;
    for (w, h) in [
        (1, 1),
        (1, 7),
        (6, 1),
        (2, 2),
        (5, 3),
        (4, 7),
        (64, 64),
        (129, 97),
    ] {
        for [i420, i422, i444] in FORMATS {
            for (from, to, filter) in [
                (i420, i444, Bilinear),
                (i422, i444, Bilinear),
                (i444, i420, Average),
                (i444, i422, Average),
            ] {
                let src = image(w, h, from, &mut seed);
                let mut dst = src.resample_chroma(to, filter).unwrap();
                let mut child = Command::new(&exe)
                    .current_dir(&scratch)
                    .args(
                        [
                            w,
                            h,
                            from.bit_depth().into(),
                            from.chroma_id().into(),
                            to.chroma_id().into(),
                        ]
                        .map(|n| n.to_string()),
                    )
                    .stdin(Stdio::piped())
                    .stdout(Stdio::piped())
                    .spawn()
                    .unwrap();
                child.stdin.take().unwrap().write_all(&src.bytes).unwrap();
                let result = child.wait_with_output().unwrap();
                let case = format!("{from:?} -> {to:?} {w}x{h}");
                assert!(result.status.success(), "{case} failed: {}", result.status);
                if to == i422 && w % 2 == 1 {
                    // C skips the last sample of each chroma plane. Check
                    // Rust's deterministic edge copy against the input only.
                    let b = to.bytes_per_sample();
                    let count = (w * h) as usize * b;
                    let chroma = (w.div_ceil(2) * h) as usize * b;
                    for plane in [2, 1] {
                        let end = count + plane * chroma;
                        let input = (plane + 1) * count;
                        assert_eq!(dst.bytes[end - b..end], src.bytes[input - b..input]);
                        dst.bytes.drain(end - b..end);
                    }
                }
                assert!(result.stdout == dst.bytes, "{case} visible samples differ");
            }
        }
    }
    fs::remove_file(scratch.join("synthetic.avif")).unwrap();
    fs::remove_file(&exe).unwrap();
    fs::remove_dir(scratch).unwrap();
}

#[test]
fn encoder_rgb_route_matches_libheif_odd_edges_and_sample_precision() {
    // Weighted sums of all samples after libheif 1.23.7 converted this
    // 65x35 pattern and encoded it with reversible OpenJPEG. Each pair
    // is 420 -> 422 followed by 422 -> 420, at 8, 10 and 12 bits.
    let expected = [
        [1_341_521_817_u64, 766_043_815],
        [5_375_422_392, 3_063_597_205],
        [21_642_165_712, 12_307_361_579],
    ];
    for ([a, b, full], sums) in FORMATS.into_iter().zip(expected) {
        for ((from, to), sum) in [(a, b), (b, a)].into_iter().zip(sums) {
            let mut input = image(65, 35, from, &mut 1);
            let step = from.bytes_per_sample();
            for (k, word) in input.bytes.chunks_exact_mut(step).enumerate() {
                let sample = ((k * 193 + 17 * k * k + 41) % (1 << from.bit_depth())) as u16;
                word.copy_from_slice(&sample.to_le_bytes()[..step]);
            }
            let convert = |only| {
                input
                    .convert_encoder_chroma(to.chroma_id(), only)
                    .unwrap()
                    .unwrap()
            };
            let output = convert(false);
            assert_eq!(output.format, to);
            assert_eq!(output.source_color, input.source_color);
            output.validate().unwrap();
            let actual = output
                .bytes
                .chunks_exact(step)
                .enumerate()
                .map(|(k, word)| {
                    let sample = u16::from_le_bytes([word[0], *word.get(1).unwrap_or(&0)]);
                    (k as u64 + 1) * u64::from(sample)
                })
                .sum::<u64>();
            assert_eq!(actual, sum, "{from:?} to {to:?}");

            let preferred = convert(true);
            let expected = input
                .resample_chroma(full, Bilinear)
                .unwrap()
                .resample_chroma(to, Average)
                .unwrap();
            assert!(preferred.bytes == expected.bytes);
            let y = 65 * 35 * step;
            assert!(output.bytes[..y] != input.bytes[..y]);
            assert!(preferred.bytes[..y] == input.bytes[..y]);
            input.bytes.pop();
            assert!(matches!(
                input.convert_encoder_chroma(to.chroma_id(), false),
                Err(PixelError::Layout)
            ));
        }
    }
}

#[test]
fn encoder_chroma_policy_does_not_change_unrelated_layouts() {
    for from in [
        Format::I400,
        Format::I400p10,
        Format::I400p12,
        Format::I444,
        Format::I444p10,
        Format::I444p12,
    ] {
        let input = image(5, 3, from, &mut 5);
        for target in 1..=3 {
            let default = input.convert_encoder_chroma(target, false).unwrap();
            let old = input.convert_chroma(target).unwrap();
            if from.chroma_id() == 0 || from.chroma_id() == target {
                assert!(default.is_none() && old.is_none());
            } else {
                assert!(default.unwrap().bytes == old.unwrap().bytes);
            }
        }
        assert!(input.convert_encoder_chroma(4, false).is_err());
    }
}

#[test]
fn encoder_unspecified_matrix_uses_distinct_input_and_output_coefficients() {
    // libheif 1.23.7 + reversible OpenJPEG, 64x40 uniform 12-bit planes.
    // Matrix 2 has rounded coefficients on input but resolves to 6 on
    // output. Normalizing both sides early changes G by one code value.
    let mut input = image(64, 40, Format::I420p12, &mut 0);
    let luma = 64 * 40;
    input.bytes = [1900u16, 0, 102]
        .into_iter()
        .zip([luma, luma / 4, luma / 4])
        .flat_map(|(value, count)| value.to_le_bytes().repeat(count))
        .collect();
    for (matrix, expected) in [(2, [2344, 725, 376]), (6, [2345, 725, 375])] {
        input.source_color.matrix = matrix;
        let converted = input.convert_encoder_chroma(2, false).unwrap().unwrap();
        let mut words = converted
            .bytes
            .chunks_exact(2)
            .map(|s| u16::from_le_bytes([s[0], s[1]]));
        for (value, count) in expected.into_iter().zip([luma, luma / 2, luma / 2]) {
            assert!(words.by_ref().take(count).all(|v| v == value));
        }
        assert!(words.next().is_none());
    }
}
