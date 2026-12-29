// SPDX-License-Identifier: LGPL-3.0-or-later
//! The native oracle writes a table of states, then one visible input image
//! per state and one result per target and policy. No hashes replace pixels.
use super::*;
use std::{
    collections::BTreeMap,
    fs::File,
    io::{BufReader, Read},
    path::PathBuf,
};

#[derive(Default)]
struct Totals {
    pairs: usize,
    common: usize,
    exact: usize,
    extensions: usize,
    partial: usize,
    samples: usize,
    different: usize,
    max_delta: u16,
    alpha_delta: u16,
}

// ARM64 1.23.7 with floating-point contraction enabled rounds this matrix
// transition to 111. Separate operations round to 112 on both architectures.
// The later bit replication maps the one-code difference to 4 or 17.
#[test]
fn bilinear_matrix_transition_rounds_before_depth_expansion() {
    let src = ColorState {
        layout: Ycbcr420,
        alpha: true,
        bit_depth: 8,
        matrix: 7,
        full_range: true,
    };
    let mut samples = Vec::new();
    for c in 0..4 {
        let (w, h) = if matches!(c, 1 | 2) { (7, 5) } else { (13, 9) };
        for y in 0..h {
            for x in 0..w {
                samples.push((17 + 191 * x + 131 * y + 13 * x * y + 523 * c) as u8);
            }
        }
    }
    for (bit_depth, expected) in [(8, 112), (10, 449), (12, 1799)] {
        let dst = ColorState {
            layout: Ycbcr444,
            alpha: false,
            bit_depth,
            matrix: 6,
            full_range: true,
        };
        let unit = if bit_depth == 8 { 1 } else { 2 };
        for down in [Down::Nearest, Down::Average, Down::SharpYuv] {
            let result = src
                .convert_libheif(13, 9, &samples, dst, options(down, Up::Bilinear, true))
                .unwrap();
            assert_eq!(value(&result[99 * unit..100 * unit], dst.layout), expected);
        }
    }
}

// The C operator does not set the final Cb and Cr samples for odd 4:2:2
// widths. Verify every column independently, including that unpaired column.
#[test]
fn average_422_includes_the_last_sample_in_every_row() {
    for bit_depth in [8, 10, 12] {
        for (w, h) in [(1, 1), (1, 9), (13, 1), (13, 8), (13, 9)] {
            let s = ColorState {
                layout: Ycbcr444,
                alpha: false,
                bit_depth,
                matrix: 6,
                full_range: true,
            };
            let t = ColorState {
                layout: Ycbcr422,
                ..s
            };
            let unit = if bit_depth == 8 { 1 } else { 2 };
            let sample = |c: usize, x: usize, y: usize| {
                ((c * 131 + x * 73 + y * 19 + 11) % (1 << bit_depth)) as u16
            };
            let mut data = Vec::new();
            let mut expected = Vec::new();
            for c in 0..3 {
                for y in 0..h {
                    for x in 0..w {
                        let a = sample(c, x, y);
                        data.extend_from_slice(&a.to_le_bytes()[..unit]);
                        let v = if c == 0 || x + 1 == w {
                            a
                        } else if x % 2 == 0 {
                            (a + sample(c, x + 1, y)).div_ceil(2)
                        } else {
                            continue;
                        };
                        expected.extend_from_slice(&v.to_le_bytes()[..unit]);
                    }
                }
            }
            let got = s
                .convert_libheif(
                    w as u32,
                    h as u32,
                    &data,
                    t,
                    options(Down::Average, Up::Bilinear, true),
                )
                .unwrap();
            assert_eq!(expected, got);
        }
    }
}

fn read<const N: usize>(input: &mut impl Read) -> [u8; N] {
    let mut bytes = [0; N];
    input.read_exact(&mut bytes).unwrap();
    bytes
}

fn pixels(input: &mut impl Read, s: ColorState, w: u32, h: u32) -> Vec<u8> {
    let mut bytes = vec![0; s.byte_len(w, h).unwrap()];
    input.read_exact(&mut bytes).unwrap();
    bytes
}

fn value(word: &[u8], layout: heif_pixels::ColorLayout) -> u16 {
    match word {
        [byte] => u16::from(*byte),
        [a, b] if layout == RgbBe => u16::from_be_bytes([*a, *b]),
        [a, b] => u16::from_le_bytes([*a, *b]),
        _ => unreachable!(),
    }
}

fn check_extension(src: ColorState, dst: ColorState, data: &[u8], got: &[u8], n: usize) {
    if matches!((src.bit_depth, dst.bit_depth), (10, 12) | (12, 10)) {
        // The upstream depth operators require an 8-bit endpoint.
        assert!(
            got.chunks_exact(2)
                .all(|p| value(p, dst.layout) < 1 << dst.bit_depth)
        );
        return;
    }
    assert!(
        !src.alpha && dst.alpha && matches!(src.layout, Monochrome | Ycbcr420 | Ycbcr422),
        "{src:?} to {dst:?}"
    );
    assert_eq!(
        src,
        ColorState {
            alpha: false,
            bit_depth: src.bit_depth,
            ..dst
        }
    );
    let from = if src.bit_depth == 8 { 1 } else { 2 };
    let to = if dst.bit_depth == 8 { 1 } else { 2 };
    let (colors, alpha) = got.split_at(got.len() - n * to);
    assert_eq!(colors.len() / to, data.len() / from);
    for (out, input) in colors.chunks_exact(to).zip(data.chunks_exact(from)) {
        let v = value(input, src.layout);
        let shift = dst.bit_depth.abs_diff(src.bit_depth);
        let expected = if dst.bit_depth > src.bit_depth {
            (v << shift) | (v >> (src.bit_depth - shift))
        } else {
            v >> shift
        };
        assert_eq!(value(out, dst.layout), expected);
    }
    assert!(
        alpha
            .chunks_exact(to)
            .all(|word| value(word, dst.layout) == (1 << dst.bit_depth) - 1)
    );
}

#[test]
#[ignore = "run benchmarks/c-api/p201_color.py with a pinned upstream build"]
fn compare_reference() {
    let dir = PathBuf::from(std::env::var_os("P201_DIR").unwrap());
    let mut input = BufReader::new(File::open(dir.join("edges.bin")).unwrap());
    assert_eq!(read::<4>(&mut input), *b"P201");
    let [width, height, pattern, count] = read(&mut input);
    let (w, h) = (u32::from(width), u32::from(height));
    let n = (w * h) as usize;
    let mut expected: BTreeMap<_, _> = states_at(&[8, 10, 12])
        .into_iter()
        .map(|s| (key(s), s))
        .collect();
    assert_eq!(expected.len(), 112);
    let mut states = Vec::new();
    for _ in 0..count {
        let code = read::<6>(&mut input).map(|v| v.to_string()).join(":");
        states.push(
            expected
                .remove(&code)
                .unwrap_or_else(|| panic!("duplicate or unknown state {code}")),
        );
    }
    assert!(expected.is_empty());
    let mut totals = BTreeMap::new();
    let mut mismatches = 0;
    let mut details = BufWriter::new(
        File::options()
            .create(true)
            .append(true)
            .open(dir.join("differences.log"))
            .unwrap(),
    );
    for &s in &states {
        let data = pixels(&mut input, s, w, h);
        for &t in &states {
            let unit = if t.bit_depth == 8 { 1 } else { 2 };
            for policy in 0..7u8 {
                let [id, supported] = read(&mut input);
                assert_eq!(id, policy);
                assert!(supported <= 2);
                let index = policy.saturating_sub(1) as usize;
                let d = [Down::Nearest, Down::Average, Down::SharpYuv][index / 2];
                let u = [Up::Nearest, Up::Bilinear][index % 2];
                let pref = options(d, u, policy > 0);
                let row: &mut Totals = totals
                    .entry((u8::from(policy > 0), d as u8, u as u8, t.bit_depth))
                    .or_default();
                row.pairs += 1;
                let result = s.convert_libheif(w, h, &data, t, pref);
                if supported == 0 {
                    match result {
                        Ok(bytes) => {
                            check_extension(s, t, &data, &bytes, n);
                            row.extensions += 1;
                        }
                        Err(ColorConversionError::Pixels(err)) => {
                            panic!("{s:?} {t:?} {pref:?} {err:?}")
                        }
                        Err(_) => (),
                    }
                    continue;
                }
                let original = pixels(&mut input, t, w, h);
                let mut output =
                    result.unwrap_or_else(|err| panic!("{s:?} {t:?} {pref:?} {err:?}"));
                assert_eq!(original.len(), output.len());
                row.common += 1;
                row.samples += original.len() / unit;
                if supported == 2 {
                    assert!(w % 2 == 1 && t.layout == Ycbcr422 && d == Down::Average);
                    let uv = (w.div_ceil(2) * h) as usize;
                    for i in [n + uv - 1, n + 2 * uv - 1] {
                        let range = i * unit..(i + 1) * unit;
                        assert!(value(&output[range.clone()], t.layout) < (1 << t.bit_depth));
                        output[range].fill(0);
                    }
                    row.partial += 1;
                    row.samples -= 2;
                }
                if original == output {
                    row.exact += 1;
                    continue;
                }
                mismatches += 1;
                let mut first = true;
                for (i, (a, b)) in original
                    .chunks_exact(unit)
                    .zip(output.chunks_exact(unit))
                    .enumerate()
                {
                    let (a, b) = (value(a, t.layout), value(b, t.layout));
                    if a == b {
                        continue;
                    }
                    let alpha = t.alpha
                        && if matches!(t.layout, RgbLe | RgbBe) {
                            i % 4 == 3
                        } else {
                            i >= output.len() / unit - n
                        };
                    row.different += 1;
                    row.max_delta = row.max_delta.max(a.abs_diff(b));
                    if alpha {
                        row.alpha_delta = row.alpha_delta.max(a.abs_diff(b));
                    }
                    if first && mismatches <= 100 {
                        writeln!(details, "{w}x{h} p{pattern} {} -> {} policy={policy} sample={i} C={a} Rust={b} alpha={alpha}",key(s),key(t)).unwrap();
                        first = false;
                    }
                }
            }
        }
    }
    assert_eq!(input.read(&mut [0]).unwrap(), 0);
    let mut out = BufWriter::new(File::create(dir.join("counts.csv")).unwrap());
    writeln!(
        out,
        "strict,down,up,bits,pairs,common,exact,extensions,partial,samples,different,max_delta,alpha_delta"
    )
    .unwrap();
    for ((strict, d, u, bits), t) in totals {
        writeln!(
            out,
            "{strict},{d},{u},{bits},{},{},{},{},{},{},{},{},{}",
            t.pairs,
            t.common,
            t.exact,
            t.extensions,
            t.partial,
            t.samples,
            t.different,
            t.max_delta,
            t.alpha_delta
        )
        .unwrap();
    }
}
