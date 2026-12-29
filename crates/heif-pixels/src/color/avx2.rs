// SPDX-License-Identifier: LGPL-3.0-or-later
use std::arch::x86_64::*;

// Each lane packs 16 RGB8 pixels or 8 wide RGB pixels into three consecutive 16-byte blocks.
// A negative shuffle index zeroes the positions filled by other channels.
const fn mask<const WORD: usize>(block: usize, channel: usize) -> [i8; 32] {
    let mut bytes = [-1; 32];
    let mut i = 0;
    while i < 32 {
        let pos = 16 * block + i % 16;
        if pos / WORD % 3 == channel {
            bytes[i] = (pos / (3 * WORD) * WORD + pos % WORD) as i8;
        }
        i += 1;
    }
    bytes
}

// Expand 32 luma samples to 96 bytes without constructing chroma planes.
#[target_feature(enable = "avx2")]
pub(super) unsafe fn mono<const SHIFT: i32>(dst: &mut Vec<u8>, y: &[u8]) {
    let bytes = if SHIFT != 0 { 2 } else { 1 };
    let width = y.len() / bytes;
    let n = width / 32 * 32;
    let out = dst.spare_capacity_mut()[..3 * n].as_mut_ptr().cast::<u8>();
    // SAFETY: the caller checked AVX2. Each block reads 32 samples within
    // y and writes exactly 96 consecutive bytes in the spare slice.
    unsafe {
        for x in (0..n).step_by(32) {
            let ptr = y.as_ptr().add(x * bytes);
            let gray = if SHIFT != 0 {
                let lo = _mm256_srli_epi16::<SHIFT>(_mm256_loadu_si256(ptr.cast()));
                let hi = _mm256_srli_epi16::<SHIFT>(_mm256_loadu_si256(ptr.add(32).cast()));
                _mm256_permute4x64_epi64::<0xd8>(_mm256_packus_epi16(lo, hi))
            } else {
                _mm256_loadu_si256(ptr.cast())
            };
            store_rgb::<1>(out.add(3 * x), gray, gray, gray);
        }
        dst.set_len(dst.len() + 3 * n);
    }
    super::mono_row::<SHIFT>(super::scalar_buffer(dst, width - n), &y[n * bytes..]);
}

#[target_feature(enable = "avx2")]
pub(super) unsafe fn row<const SHIFT: i32>(
    dst: &mut Vec<u8>,
    y: &[u8],
    u: &[u8],
    v: &[u8],
    coeff: [i32; 4],
) {
    let bytes = if SHIFT != 0 { 2 } else { 1 };
    let width = y.len() / bytes;
    // SAFETY: same AVX2 requirement, with the row bounds checked below.
    let n = unsafe { fixed_blocks::<SHIFT, false>(dst, y, u, v, coeff, None) };
    super::full_row::<SHIFT>(
        super::scalar_buffer(dst, width - n),
        &y[n * bytes..],
        &u[n / 2 * bytes..],
        &v[n / 2 * bytes..],
        coeff,
    );
}

// Full-range 4:2:0 shares the same arithmetic for packed RGB and RGBA.
// Append complete 32-pixel blocks, leaving any scalar tail to the caller.
#[inline]
#[target_feature(enable = "avx2")]
pub(super) unsafe fn fixed_blocks<const SHIFT: i32, const RGBA: bool>(
    dst: &mut Vec<u8>,
    y: &[u8],
    u: &[u8],
    v: &[u8],
    coeff: [i32; 4],
    alpha: Option<&[u8]>,
) -> usize {
    let bytes = if SHIFT != 0 { 2 } else { 1 };
    let channels = if RGBA { 4 } else { 3 };
    let len = y.len() / bytes / 32 * 32 * channels;
    let out = dst.spare_capacity_mut()[..len].as_mut_ptr().cast::<u8>();
    // SAFETY: the checked spare slice fits all complete blocks. The kernel
    // initializes them before we expose the additional bytes through Vec.
    unsafe {
        write_blocks::<SHIFT, RGBA>(out, y, u, v, coeff, alpha, None);
        dst.set_len(dst.len() + len);
    }
    len / channels
}

// Safety: AVX2 must be available and out must have 3 (4 for RGBA)
// writable bytes per luma sample in complete 32-pixel blocks.
#[inline]
#[target_feature(enable = "avx2")]
unsafe fn write_blocks<const SHIFT: i32, const RGBA: bool>(
    out: *mut u8,
    y: &[u8],
    u: &[u8],
    v: &[u8],
    coeff: [i32; 4],
    alpha: Option<&[u8]>,
    mut second: Option<(&[u8], &mut [u8])>,
) {
    let bytes = if SHIFT != 0 { 2 } else { 1 };
    let width = y.len() / bytes;
    let n = width / 32 * 32;
    assert!(alpha.is_none_or(|a| a.len() >= n));
    if let Some((row, out)) = &second {
        assert!(!RGBA && SHIFT == 0 && row.len() >= n && out.len() / 3 >= n);
    }
    let chroma = width.div_ceil(2) * bytes;
    assert!(u.len() >= chroma && v.len() >= chroma);
    let [r, gu, gv, b] = coeff;
    // SAFETY: the caller checks AVX2 support. Each iteration accesses 32
    // luma, 16 of each chroma, optionally 32 alpha samples, and writes
    // exactly 32 pixels to the reserved RGB or RGBA output.
    // All loads/stores are unaligned and stay inside the checked slices.
    unsafe {
        let center = _mm256_set1_epi16(128);
        let red = _mm256_set1_epi16(r as i16);
        let blue = _mm256_set1_epi16(b as i16);
        let green = _mm256_set1_epi32((gu & 0xffff) | (gv << 16));
        let load16 = |ptr: *const u8| {
            if SHIFT != 0 {
                _mm256_srli_epi16::<SHIFT>(_mm256_loadu_si256(ptr.cast()))
            } else {
                _mm256_cvtepu8_epi16(_mm_loadu_si128(ptr.cast()))
            }
        };
        for x in (0..n).step_by(32) {
            let y8 = if SHIFT != 0 {
                let ptr = y.as_ptr().add(x * 2);
                let packed = _mm256_packus_epi16(load16(ptr), load16(ptr.add(32)));
                _mm256_permute4x64_epi64::<0xd8>(packed)
            } else {
                _mm256_loadu_si256(y.as_ptr().add(x).cast())
            };
            let cb = _mm256_sub_epi16(load16(u.as_ptr().add(x / 2 * bytes)), center);
            let cr = _mm256_sub_epi16(load16(v.as_ptr().add(x / 2 * bytes)), center);

            // Rounded multiply-high with seven extra input bits is exactly
            // (chroma * coefficient + 128) >> 8. Green needs a 32-bit sum.
            let dr = _mm256_mulhrs_epi16(_mm256_slli_epi16::<7>(cr), red);
            let db = _mm256_mulhrs_epi16(_mm256_slli_epi16::<7>(cb), blue);
            let green_offset = |uv| {
                _mm256_srai_epi32::<8>(_mm256_add_epi32(
                    _mm256_madd_epi16(uv, green),
                    _mm256_set1_epi32(128),
                ))
            };
            let dg = _mm256_packs_epi32(
                green_offset(_mm256_unpacklo_epi16(cb, cr)),
                green_offset(_mm256_unpackhi_epi16(cb, cr)),
            );
            // I420 chroma is shared by a vertical pair. Keep both luma
            // expansions in this target-feature function so their offsets
            // stay in registers and the arithmetic matches the row kernel.
            macro_rules! channels {
                ($luma:expr) => {{
                    let y8 = $luma;
                    let lo = _mm256_unpacklo_epi8(y8, _mm256_setzero_si256());
                    let hi = _mm256_unpackhi_epi8(y8, _mm256_setzero_si256());
                    let channel = |d| {
                        _mm256_packus_epi16(
                            _mm256_add_epi16(lo, _mm256_unpacklo_epi16(d, d)),
                            _mm256_add_epi16(hi, _mm256_unpackhi_epi16(d, d)),
                        )
                    };
                    (channel(dr), channel(dg), channel(db))
                }};
            }
            let (red, green, blue) = channels!(y8);
            if RGBA {
                let a = alpha.map_or_else(
                    || _mm256_set1_epi8(-1),
                    |row| _mm256_loadu_si256(row.as_ptr().add(x).cast()),
                );
                store_rgba(out.add(4 * x), red, green, blue, a);
            } else {
                store_rgb::<1>(out.add(3 * x), red, green, blue);
                if let Some((row, dst)) = &mut second {
                    let (r, g, b) = channels!(_mm256_loadu_si256(row.as_ptr().add(x).cast()));
                    store_rgb::<1>(dst.as_mut_ptr().add(3 * x), r, g, b);
                }
            }
        }
    }
}

// Write a full-range I420 row into an already initialized canvas.
#[target_feature(enable = "avx2")]
pub(super) unsafe fn tile_row(dst: &mut [u8], y: &[u8], u: &[u8], v: &[u8], coeff: [i32; 4]) {
    assert_eq!(dst.len() / 3, y.len());
    let n = y.len() / 32 * 32;
    // SAFETY: the caller checked AVX2. The full row fits the destination,
    // and write_blocks checks the chroma extents before its first load.
    unsafe { write_blocks::<0, false>(dst.as_mut_ptr(), y, u, v, coeff, None, None) };
    super::full_row::<0>(&mut dst[3 * n..], &y[n..], &u[n / 2..], &v[n / 2..], coeff);
}

#[target_feature(enable = "avx2")]
pub(super) unsafe fn tile_pair(
    stride: usize,
    dst: &mut [u8],
    y: &[u8],
    next: &[u8],
    u: &[u8],
    v: &[u8],
    coeff: [i32; 4],
) {
    assert_eq!(y.len(), next.len());
    let (a, b) = dst.split_at_mut(stride);
    let line = y.len() * 3;
    let (a, b) = (&mut a[..line], &mut b[..line]);
    // SAFETY: Both destinations contain exactly three bytes per pixel.
    // The caller checked AVX2 and write_blocks checks both chroma extents.
    unsafe { write_blocks::<0, false>(a.as_mut_ptr(), y, u, v, coeff, None, Some((next, b))) };
    let n = y.len() / 32 * 32;
    for (row, plane) in [(a, y), (b, next)] {
        super::full_row::<0>(
            &mut row[n * 3..],
            &plane[n..],
            &u[n / 2..],
            &v[n / 2..],
            coeff,
        );
    }
}

// Safety: AVX2 must be available and out must have 128 writable bytes.
#[inline]
#[target_feature(enable = "avx2")]
unsafe fn store_rgba(out: *mut u8, r: __m256i, g: __m256i, b: __m256i, a: __m256i) {
    // Unpack channels within each 128-bit lane, then put the two halves
    // of the row back into consecutive pixel order.
    // SAFETY: the caller checked AVX2. Four unaligned 32-byte writes
    // exactly cover the caller's 128-byte output block.
    unsafe {
        let lo = (_mm256_unpacklo_epi8(r, g), _mm256_unpacklo_epi8(b, a));
        let hi = (_mm256_unpackhi_epi8(r, g), _mm256_unpackhi_epi8(b, a));
        for (i, (rg, ba)) in [lo, hi].into_iter().enumerate() {
            let p = _mm256_unpacklo_epi16(rg, ba);
            let q = _mm256_unpackhi_epi16(rg, ba);
            _mm256_storeu_si256(
                out.add(i * 32).cast(),
                _mm256_permute2x128_si256::<0x20>(p, q),
            );
            _mm256_storeu_si256(
                out.add(64 + i * 32).cast(),
                _mm256_permute2x128_si256::<0x31>(p, q),
            );
        }
    }
}

// Keep the shuffles in an AVX2 function. In rustc 1.85 a closure here can
// lose the target feature and call through a stack slot for each intrinsic.
// The block and channel are constants so all nine masks live in rodata.
#[inline]
#[target_feature(enable = "avx2")]
unsafe fn interleave<const WORD: usize, const BLOCK: usize>(
    r: __m256i,
    g: __m256i,
    b: __m256i,
) -> __m256i {
    // SAFETY: caller enabled AVX2. Each unaligned load reads exactly
    // the 32 bytes of a mask. The three channels occupy disjoint bytes.
    unsafe {
        let rm = _mm256_loadu_si256(const { mask::<WORD>(BLOCK, 0) }.as_ptr().cast());
        let gm = _mm256_loadu_si256(const { mask::<WORD>(BLOCK, 1) }.as_ptr().cast());
        let bm = _mm256_loadu_si256(const { mask::<WORD>(BLOCK, 2) }.as_ptr().cast());
        let rg = _mm256_or_si256(_mm256_shuffle_epi8(r, rm), _mm256_shuffle_epi8(g, gm));
        _mm256_or_si256(rg, _mm256_shuffle_epi8(b, bm))
    }
}

// Safety: AVX2 must be available and out must have 96 writable bytes.
#[inline]
#[target_feature(enable = "avx2")]
pub(super) unsafe fn store_rgb<const WORD: usize>(
    out: *mut u8,
    red: __m256i,
    green: __m256i,
    blue: __m256i,
) {
    // SAFETY: interleave has the same AVX2 precondition. The stores
    // exactly cover the output range guaranteed by the caller.
    unsafe {
        let a = interleave::<WORD, 0>(red, green, blue);
        let b = interleave::<WORD, 1>(red, green, blue);
        let c = interleave::<WORD, 2>(red, green, blue);
        _mm256_storeu_si256(out.cast(), _mm256_permute2x128_si256::<0x20>(a, b));
        _mm256_storeu_si256(out.add(32).cast(), _mm256_permute2x128_si256::<0x30>(c, a));
        _mm256_storeu_si256(out.add(64).cast(), _mm256_permute2x128_si256::<0x31>(b, c));
    }
}

// 16 limited-range I420 pixels in each of two rows. One lane of chroma
// contributes to four pixels. Keep the two green additions in source order.
#[target_feature(enable = "avx2")]
pub(super) unsafe fn limited_blocks<const SHIFT: i32>(
    dst: &mut [std::mem::MaybeUninit<u8>],
    rows: [&[u8]; 2],
    u: &[u8],
    v: &[u8],
    [r, gu, gv, b]: [f32; 4],
) {
    let bytes = if SHIFT == 0 { 1 } else { 2 };
    let width = rows[0].len() / bytes;
    let n = width / 16 * 16;
    assert!(rows[1].len() >= n * bytes && dst.len() >= 6 * width);
    assert!(u.len() >= n / 2 * bytes && v.len() >= n / 2 * bytes);
    let out = dst.as_mut_ptr().cast::<u8>();
    // SAFETY: called only on AVX2. Every group consumes 16 luma samples
    // per row and 8 Cb/Cr samples. The six unaligned stores initialize
    // exactly 48 bytes in each row, leaving any final tail for scalar code.
    unsafe {
        let scale = (1 << SHIFT) as f32;
        let offsets = |p: *const u8| {
            let samples = if SHIFT == 0 {
                _mm256_cvtepu8_epi32(_mm_loadl_epi64(p.cast()))
            } else {
                _mm256_cvtepu16_epi32(_mm_loadu_si128(p.cast()))
            };
            let centered = _mm256_sub_ps(_mm256_cvtepi32_ps(samples), _mm256_set1_ps(128. * scale));
            _mm256_mul_ps(centered, _mm256_set1_ps(1.1429))
        };
        let order = _mm256_broadcastsi128_si256(_mm_setr_epi8(
            0, 4, 1, 5, 2, 6, 3, 7, 8, 12, 9, 13, 10, 14, 11, 15,
        ));
        for x in (0..n).step_by(16) {
            let cb = offsets(u.as_ptr().add(x / 2 * bytes));
            let cr = offsets(v.as_ptr().add(x / 2 * bytes));
            let red = _mm256_mul_ps(cr, _mm256_set1_ps(r));
            let green_u = _mm256_mul_ps(cb, _mm256_set1_ps(gu));
            let green_v = _mm256_mul_ps(cr, _mm256_set1_ps(gv));
            let blue = _mm256_mul_ps(cb, _mm256_set1_ps(b));
            let mut packed = [[_mm256_setzero_si256(); 3]; 2];
            for (row, result) in rows.iter().zip(&mut packed) {
                let p = row.as_ptr().add(x * bytes);
                let (even, odd) = if SHIFT == 0 {
                    let pairs = _mm256_cvtepu16_epi32(_mm_loadu_si128(p.cast()));
                    (
                        _mm256_and_si256(pairs, _mm256_set1_epi32(255)),
                        _mm256_srli_epi32::<8>(pairs),
                    )
                } else {
                    let pairs = _mm256_loadu_si256(p.cast());
                    (
                        _mm256_and_si256(pairs, _mm256_set1_epi32(65535)),
                        _mm256_srli_epi32::<16>(pairs),
                    )
                };
                let mut sides = [[_mm256_setzero_si256(); 3]; 2];
                for (y, side) in [even, odd].into_iter().zip(&mut sides) {
                    let l = _mm256_sub_ps(_mm256_cvtepi32_ps(y), _mm256_set1_ps(16. * scale));
                    let l = _mm256_mul_ps(l, _mm256_set1_ps(1.1689));
                    let round = |c| {
                        let value = _mm256_cvttps_epi32(_mm256_add_ps(c, _mm256_set1_ps(0.5)));
                        _mm256_srai_epi32::<SHIFT>(value)
                    };
                    *side = [
                        round(_mm256_add_ps(l, red)),
                        round(_mm256_add_ps(_mm256_add_ps(l, green_u), green_v)),
                        round(_mm256_add_ps(l, blue)),
                    ];
                }
                for c in 0..3 {
                    result[c] = _mm256_packs_epi32(sides[0][c], sides[1][c]);
                }
            }
            // One 128-bit lane per row, in pixel order after undoing
            // both the 64-bit lane interleave and the even/odd split.
            let rgb = |c: usize| {
                let bytes = _mm256_packus_epi16(packed[0][c], packed[1][c]);
                _mm256_shuffle_epi8(_mm256_permute4x64_epi64::<0xd8>(bytes), order)
            };
            let (r, g, b) = (rgb(0), rgb(1), rgb(2));
            let chunks = [
                interleave::<1, 0>(r, g, b),
                interleave::<1, 1>(r, g, b),
                interleave::<1, 2>(r, g, b),
            ];
            for (i, block) in chunks.into_iter().enumerate() {
                let p = out.add(x * 3 + 16 * i);
                _mm_storeu_si128(p.cast(), _mm256_castsi256_si128(block));
                _mm_storeu_si128(
                    p.add(3 * width).cast(),
                    _mm256_extracti128_si256::<1>(block),
                );
            }
        }
    }
}

#[target_feature(enable = "avx2")]
pub(super) unsafe fn float<const SHIFT: i32, const SUB: bool>(
    dst: &mut Vec<u8>,
    y: &[u8],
    u: &[u8],
    v: &[u8],
    [r, gu, gv, b]: [f32; 4],
    full: bool,
) {
    let bytes = if SHIFT != 0 { 2 } else { 1 };
    let div = if SUB { 2 } else { 1 };
    let width = y.len() / bytes;
    let n = width / 32 * 32;
    let chroma = width.div_ceil(div) * bytes;
    let out = dst.spare_capacity_mut()[..3 * n].as_mut_ptr().cast::<u8>();
    assert!(u.len() >= chroma && v.len() >= chroma);
    // SAFETY: the caller checks AVX2. Each group reads exactly 8 luma
    // samples and 4 or 8 chroma samples per channel, with unaligned loads.
    // Each output block holds all 96 bytes produced by store_rgb.
    unsafe {
        let scale = (1 << SHIFT) as f32;
        let load = |p: *const u8, double: bool| {
            let values = match (SHIFT != 0, double) {
                (true, true) => {
                    let four = _mm_loadl_epi64(p.cast());
                    _mm256_cvtepu16_epi32(_mm_unpacklo_epi16(four, four))
                }
                (true, false) => _mm256_cvtepu16_epi32(_mm_loadu_si128(p.cast())),
                (false, true) => {
                    let four = _mm_cvtsi32_si128(p.cast::<i32>().read_unaligned());
                    _mm256_cvtepu8_epi32(_mm_unpacklo_epi8(four, four))
                }
                (false, false) => _mm256_cvtepu8_epi32(_mm_loadl_epi64(p.cast())),
            };
            _mm256_cvtepi32_ps(values)
        };
        let chroma = |ptr: *const u8| {
            let c = _mm256_sub_ps(load(ptr, SUB), _mm256_set1_ps(128.0 * scale));
            if full {
                c
            } else {
                _mm256_mul_ps(c, _mm256_set1_ps(1.1429))
            }
        };
        // Match the reference's order of operations. Shift only after
        // rounding to an RGB integer at source depth.
        let round = |f| {
            let rounded = _mm256_cvttps_epi32(_mm256_add_ps(f, _mm256_set1_ps(0.5)));
            _mm256_srai_epi32::<SHIFT>(rounded)
        };
        for x in (0..n).step_by(32) {
            // Keep the conversion inside the AVX2 function. On rustc 1.85 a
            // separate closure for eight pixels loses the target feature
            // and calls each vector intrinsic through a stack slot.
            let mut groups = [[_mm256_setzero_si256(); 3]; 4];
            for (index, group) in groups.iter_mut().enumerate() {
                let i = x + index * 8;
                let luma = load(y.as_ptr().add(i * bytes), false);
                let l = if full {
                    luma
                } else {
                    _mm256_mul_ps(
                        _mm256_sub_ps(luma, _mm256_set1_ps(16.0 * scale)),
                        _mm256_set1_ps(1.1689),
                    )
                };
                let cb = chroma(u.as_ptr().add(i / div * bytes));
                let cr = chroma(v.as_ptr().add(i / div * bytes));
                let add = |base, c, d| _mm256_add_ps(base, _mm256_mul_ps(_mm256_set1_ps(c), d));
                *group = [
                    round(add(l, r, cr)),
                    round(add(add(l, gu, cb), gv, cr)),
                    round(add(l, b, cb)),
                ];
            }
            let [a, b, c, d] = groups;
            let pack = |j: usize| {
                let low = _mm256_packs_epi32(a[j], b[j]);
                let high = _mm256_packs_epi32(c[j], d[j]);
                // packs interleaves the 128-bit halves. Restore pixel order.
                _mm256_permutevar8x32_epi32(
                    _mm256_packus_epi16(low, high),
                    _mm256_setr_epi32(0, 4, 1, 5, 2, 6, 3, 7),
                )
            };
            store_rgb::<1>(out.add(3 * x), pack(0), pack(1), pack(2));
        }
        // Each store_rgb initializes 96 bytes, with no gaps or overlap.
        // The spare slice above guarantees capacity for all n pixels.
        dst.set_len(dst.len() + 3 * n);
    }
    super::float_row::<SHIFT, SUB>(
        super::scalar_buffer(dst, width - n),
        &y[n * bytes..],
        &u[n / div * bytes..],
        &v[n / div * bytes..],
        [r, gu, gv, b],
        full,
    );
}
