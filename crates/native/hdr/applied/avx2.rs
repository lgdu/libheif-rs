// SPDX-License-Identifier: LGPL-3.0-or-later
use super::{Applied, Column, Transform3};
use crate::hdr::avx2::{store_codes, unpack};
use std::arch::x86_64::*;

pub(super) struct Block {
    at: usize,
    taps: [u8; 16],
    weights: [u8; 16],
}

// One 16-byte window per component. Any span too wide for a shuffle
// or too near the right edge goes to the scalar implementation.
pub(super) fn blocks(columns: &[Column], dx: u64, stride: usize) -> Vec<Block> {
    let mut blocks = Vec::with_capacity(columns.len() / 8);
    for chunk in columns.chunks_exact(8) {
        let at = chunk[0].left;
        if at + 18 > stride || chunk[7].right > at + 15 {
            break;
        }
        let mut taps = [0; 16];
        let mut weights = [0; 16];
        for (i, c) in chunk.iter().enumerate() {
            taps[2 * i] = (c.left - at) as u8;
            taps[2 * i + 1] = (c.right - at) as u8;
            weights[2 * i] = (dx - c.frac) as u8;
            weights[2 * i + 1] = c.frac as u8;
        }
        blocks.push(Block { at, taps, weights });
    }
    blocks
}

impl<const N: usize> Applied<'_, N> {
    #[target_feature(enable = "avx2")]
    pub(super) unsafe fn avx2<const FRAC: bool>(
        &self,
        x: usize,
        src: &[u8],
        dst: &mut [u8],
        (a, b, dy): (&[u8], &[u8], usize),
    ) {
        // SAFETY: span checks the CPU, slice lengths and dy. Each
        // horizontal sum is <=127*255, and each 32-bit weighted sum
        // is <=127*127*255. Only the table for the chosen scale is used.
        unsafe {
            let p = &self.plan;
            let m = &p.metadata;
            assert_eq!(N, 3);
            assert!(
                p.base
                    .iter()
                    .all(|t| t.len() == if p.depth == 10 { 1024 } else { 256 })
            );
            let d = _mm256_set1_pd((self.dx * self.dy) as f64);
            let wy = _mm256_set1_epi32(((dy as i32) << 16) | (self.dy as i32 - dy as i32));
            let matrix = |v: [__m256d; 3], mat: &Transform3| match mat {
                None => v,
                Some(rows) => rows.map(|[r, g, b]| {
                    let mul = |x, c| _mm256_mul_pd(x, _mm256_set1_pd(c));
                    _mm256_add_pd(_mm256_add_pd(mul(v[0], r), mul(v[1], g)), mul(v[2], b))
                }),
            };
            // Each call reads exactly eight triplets, with the 10-bit
            // mask bounding indices for both transfer and gain tables.
            let codes = |row: &[u8], at: usize, wide: bool| {
                if wide {
                    crate::hdr::avx2::unpack16(&row[6 * at..])
                        .map(|words| _mm256_and_si256(words, _mm256_set1_epi32(1023)))
                } else {
                    unpack(row.as_ptr().add(3 * at), false)
                }
            };
            for (i, out) in dst.chunks_exact_mut(48).enumerate() {
                let rgb = codes(src, 8 * i, p.depth == 10);
                let indices = if self.scale == 1 {
                    codes(a, x + 8 * i, self.wide)
                } else {
                    let block = &self.blocks[x / 8 + i];
                    let offsets = _mm_loadu_si128(block.taps.as_ptr().cast());
                    let wx = _mm_loadu_si128(block.weights.as_ptr().cast());
                    [0, 1, 2].map(|c| {
                        let row = |s: &[u8]| {
                            let bytes = _mm_loadu_si128(s.as_ptr().add(block.at + c).cast());
                            _mm_maddubs_epi16(_mm_shuffle_epi8(bytes, offsets), wx)
                        };
                        let (u, v) = (row(a), row(b));
                        let pairs =
                            _mm256_set_m128i(_mm_unpackhi_epi16(u, v), _mm_unpacklo_epi16(u, v));
                        _mm256_madd_epi16(pairs, wy)
                    })
                };
                let four = |high: bool| {
                    let half = |v| {
                        if high {
                            _mm256_extracti128_si256::<1>(v)
                        } else {
                            _mm256_castsi256_si128(v)
                        }
                    };
                    let mut base = [0, 1, 2]
                        .map(|c| _mm256_i32gather_pd::<8>(p.base[c].as_ptr(), half(rgb[c])));
                    if p.hlg {
                        let mul = |x, c| _mm256_mul_pd(x, _mm256_set1_pd(c));
                        let rg = _mm256_add_pd(mul(base[0], 0.2627), mul(base[1], 0.678));
                        let y = _mm256_add_pd(rg, mul(base[2], 0.0593));
                        let mut lanes = [0.; 4];
                        _mm256_storeu_pd(lanes.as_mut_ptr(), y);
                        let gain = _mm256_loadu_pd(lanes.map(super::hlg_ootf).as_ptr());
                        base = base.map(|v| _mm256_mul_pd(v, gain));
                    }
                    let value = matrix(base, &p.before);
                    let applied = [0, 1, 2].map(|c| {
                        let table = self.lut[c].as_ptr();
                        let idx = half(indices[c]);
                        // The fractional position is in [0,16320]. The
                        // duplicated endpoint also covers the adjacent load.
                        let gain = if FRAC {
                            let pos =
                                _mm256_div_pd(_mm256_cvtepi32_pd(_mm_slli_epi32::<6>(idx)), d);
                            let j = _mm256_cvttpd_epi32(pos);
                            let t = _mm256_sub_pd(pos, _mm256_cvtepi32_pd(j));
                            let l = _mm256_i32gather_pd::<8>(table, j);
                            let r = _mm256_i32gather_pd::<8>(table.add(1), j);
                            _mm256_add_pd(l, _mm256_mul_pd(t, _mm256_sub_pd(r, l)))
                        } else {
                            _mm256_i32gather_pd::<8>(table, idx)
                        };
                        let v = _mm256_add_pd(value[c], _mm256_set1_pd(m.base_offset[c]));
                        _mm256_sub_pd(
                            _mm256_mul_pd(v, gain),
                            _mm256_set1_pd(m.alternate_offset[c]),
                        )
                    });
                    matrix(applied, &p.after).map(|v| {
                        let z = _mm256_add_pd(
                            _mm256_mul_pd(v, _mm256_set1_pd(self.quant)),
                            _mm256_set1_pd(0.5),
                        );
                        _mm256_cvttpd_epi32(_mm256_min_pd(z, _mm256_set1_pd(65535.)))
                    })
                };
                let lo = four(false);
                let hi = four(true);
                store_codes([0, 1, 2].map(|c| _mm256_set_m128i(hi[c], lo[c])), out);
            }
        }
    }
}
