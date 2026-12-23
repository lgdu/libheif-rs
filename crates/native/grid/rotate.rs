// SPDX-License-Identifier: LGPL-3.0-or-later
use super::{Planes, Result};

// In nearest-neighbour 4:2:0, transposing complete 2x2 luma blocks and
// their chroma before colour conversion is equivalent to transposing RGB.
// Work on short strips; no full-frame temporary is needed.
pub(super) struct Rotated420 {
    width: usize,
    height: usize,
    data: Vec<u8>,
}

impl Planes for Rotated420 {
    fn row(&self, plane: usize, row: usize) -> &[u8] {
        let area = self.width * self.height;
        let (base, stride) = match plane {
            0 => (0, self.width),
            1 => (area, self.width / 2),
            _ => (area + area / 4, self.width / 2),
        };
        let start = base + row * stride;
        &self.data[start..start + stride]
    }
}

impl Rotated420 {
    pub(super) fn new(src: &impl Planes, w: usize, h: usize, reverse: bool) -> Result<Self> {
        debug_assert!(w % 16 == 0 && h % 16 == 0);
        let area = w * h;
        let mut data = heif_pixels::reserve_pixels(area + area / 2)?;
        data.resize(area + area / 2, 0);
        let (y, c) = data.split_at_mut(area);
        let (u, v) = c.split_at_mut(area / 4);
        for (plane, out) in [y, u, v].into_iter().enumerate() {
            let stride = if plane == 0 { h } else { h / 2 };
            for first in (0..stride).step_by(8) {
                let rows: [&[u8]; 8] = std::array::from_fn(|k| {
                    let sy = if reverse {
                        stride - 1 - first - k
                    } else {
                        first + k
                    };
                    src.row(plane, sy)
                });
                transpose8(rows, out, stride, first);
            }
        }
        Ok(Self {
            width: h,
            height: w,
            data,
        })
    }
}

#[inline]
fn transpose8(rows: [&[u8]; 8], out: &mut [u8], stride: usize, x: usize) {
    for (i, block) in out.chunks_exact_mut(8 * stride).enumerate() {
        let r = std::array::from_fn(|k| <[u8; 8]>::try_from(&rows[k][8 * i..8 * i + 8]).unwrap());
        let columns = transpose_block(r);
        for (dst, col) in block.chunks_exact_mut(stride).zip(columns) {
            dst[x..x + 8].copy_from_slice(&col);
        }
    }
}

#[cfg(target_arch = "x86_64")]
#[inline]
fn transpose_block(rows: [[u8; 8]; 8]) -> [[u8; 8]; 8] {
    use std::arch::x86_64::*;
    // SAFETY: SSE2 is baseline on x86-64. The eight-byte rows are
    // passed by value. Unpack adjacent rows in 1, 2, then 4 byte groups.
    unsafe {
        let r = rows.map(|r| _mm_cvtsi64_si128(i64::from_le_bytes(r)));
        let a = _mm_unpacklo_epi8(r[0], r[1]);
        let b = _mm_unpacklo_epi8(r[2], r[3]);
        let c = _mm_unpacklo_epi8(r[4], r[5]);
        let d = _mm_unpacklo_epi8(r[6], r[7]);
        let ab0 = _mm_unpacklo_epi16(a, b);
        let cd0 = _mm_unpacklo_epi16(c, d);
        let ab1 = _mm_unpackhi_epi16(a, b);
        let cd1 = _mm_unpackhi_epi16(c, d);
        let pairs = [
            _mm_unpacklo_epi32(ab0, cd0),
            _mm_unpackhi_epi32(ab0, cd0),
            _mm_unpacklo_epi32(ab1, cd1),
            _mm_unpackhi_epi32(ab1, cd1),
        ];
        std::mem::transmute::<[__m128i; 4], [[u8; 8]; 8]>(pairs)
    }
}

#[cfg(all(
    target_arch = "aarch64",
    target_feature = "neon",
    target_endian = "little"
))]
#[inline]
fn transpose_block(rows: [[u8; 8]; 8]) -> [[u8; 8]; 8] {
    use std::arch::aarch64::*;
    // SAFETY: NEON is enabled at compile time. Transpose first bytes,
    // then pairs, then groups of four. Each load and store spans one row.
    unsafe {
        let r = rows.map(|row| vld1_u8(row.as_ptr()));
        let a = vtrn_u8(r[0], r[1]);
        let b = vtrn_u8(r[2], r[3]);
        let c = vtrn_u8(r[4], r[5]);
        let d = vtrn_u8(r[6], r[7]);
        let tr16 = |x, y| vtrn_u16(vreinterpret_u16_u8(x), vreinterpret_u16_u8(y));
        let ab0 = tr16(a.0, b.0);
        let ab1 = tr16(a.1, b.1);
        let cd0 = tr16(c.0, d.0);
        let cd1 = tr16(c.1, d.1);
        let tr32 = |x, y| vtrn_u32(vreinterpret_u32_u16(x), vreinterpret_u32_u16(y));
        let p = tr32(ab0.0, cd0.0);
        let q = tr32(ab1.0, cd1.0);
        let r = tr32(ab0.1, cd0.1);
        let s = tr32(ab1.1, cd1.1);
        [p.0, q.0, r.0, s.0, p.1, q.1, r.1, s.1].map(|col| {
            let mut bytes = [0; 8];
            vst1_u8(bytes.as_mut_ptr(), vreinterpret_u8_u32(col));
            bytes
        })
    }
}

#[cfg(not(any(
    target_arch = "x86_64",
    all(
        target_arch = "aarch64",
        target_feature = "neon",
        target_endian = "little"
    )
)))]
fn transpose_block(rows: [[u8; 8]; 8]) -> [[u8; 8]; 8] {
    std::array::from_fn(|j| std::array::from_fn(|k| rows[k][j]))
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Picture([Vec<u8>; 3]);

    impl Planes for Picture {
        fn row(&self, plane: usize, row: usize) -> &[u8] {
            let width = if plane == 0 { 48 } else { 24 };
            let offset = (width + 5) * row;
            &self.0[plane][offset..offset + width]
        }
    }

    #[test]
    fn padded_planes_match_coordinate_transform_in_both_directions() {
        let src = Picture(std::array::from_fn(|p| {
            (0..53 * 256)
                .map(|i| (i * 83 + p * 59 + i / 13) as u8)
                .collect()
        }));
        for h in [16, 32, 176, 256] {
            for flip in [false, true] {
                let out = Rotated420::new(&src, 48, h, flip).unwrap();
                for p in 0..3 {
                    let div = if p == 0 { 1 } else { 2 };
                    let n = h / div;
                    for y in 0..48 / div {
                        let row = out.row(p, y);
                        assert_eq!(row.len(), n);
                        for (x, &actual) in row.iter().enumerate() {
                            let sy = if flip { n - 1 - x } else { x };
                            assert_eq!(actual, src.row(p, sy)[y]);
                        }
                    }
                }
            }
        }
    }
}
