// SPDX-License-Identifier: LGPL-3.0-or-later
use super::{Planes, Result};

// In nearest-neighbour 4:2:0, transposing complete 2x2 luma blocks and
// their chroma before colour conversion is equivalent to transposing RGB.
// RGB writers use short strips. Planar callers keep the result directly.
#[derive(Default)]
pub(super) struct Rotated420 {
    width: usize,
    height: usize,
    pub(super) data: Vec<u8>,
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
    pub(super) fn oriented(
        src: &impl Planes,
        w: usize,
        h: usize,
        reverse: bool,
        up: bool,
    ) -> Result<Self> {
        let mut result = Self::default();
        result.load(src, w, h, reverse, up)?;
        Ok(result)
    }

    pub(super) fn load(
        &mut self,
        src: &impl Planes,
        w: usize,
        h: usize,
        reverse: bool,
        up: bool,
    ) -> Result<()> {
        debug_assert!(w % 2 == 0 && h % 2 == 0);
        let area = w * h;
        let len = area + area / 2;
        if self.data.capacity() < len {
            self.data = heif_pixels::reserve_pixels(len)?;
        }
        self.data.resize(len, 0);
        self.width = h;
        self.height = w;
        let (y, c) = self.data.split_at_mut(area);
        let (u, v) = c.split_at_mut(area / 4);
        for (plane, out) in [y, u, v].into_iter().enumerate() {
            let stride = if plane == 0 { h } else { h / 2 };
            transpose_plane(out, stride, 0, stride, reverse, up, |row| {
                src.row(plane, row)
            });
        }
        Ok(())
    }
}

/// Work along the output rows, so the SIMD writer visits each line of
/// the tile once. Each window starts on a complete 4:2:0 chroma pair.
/// The last window can be shorter than a SIMD block on a cropped edge.
#[cfg(any(
    target_arch = "x86_64",
    all(target_arch = "aarch64", target_endian = "little")
))]
pub(super) fn write_rgb_band(
    src: &impl Planes,
    (w, h): (usize, usize),
    layout: super::Transform,
    color: super::Nclx,
    out: &mut [u8],
    stride: usize,
    left: usize,
) -> Result<bool> {
    struct Columns<'a, P> {
        picture: &'a P,
        start: usize,
        width: usize,
    }
    impl<P: Planes> Planes for Columns<'_, P> {
        fn row(&self, plane: usize, row: usize) -> &[u8] {
            let sub = if plane == 0 { 1 } else { 2 };
            let x = self.start / sub;
            &self.picture.row(plane, row)[x..x + self.width / sub]
        }
    }

    debug_assert!(layout.transpose && h <= 4096 && w % 2 == 0 && h % 2 == 0);
    let x = if layout.flip_x {
        stride / 3 - left - h
    } else {
        left
    };
    // A maximum of 64 KiB of luma and two 16 KiB chroma planes per worker.
    let rows = (64 * 1024 / h).clamp(16, 128) & !15;
    let mut scratch = Rotated420::default();
    for start in (0..w).step_by(rows) {
        let width = (w - start).min(rows);
        let window = Columns {
            picture: src,
            start,
            width,
        };
        scratch.load(&window, width, h, layout.flip_x, layout.flip_y)?;
        let view =
            crate::PlaneView::new(&scratch, h as u32, width as u32, color, super::Format::I420);
        let y = if layout.flip_y {
            w - start - width
        } else {
            start
        };
        if !view.try_write_rgb8_tile(&mut out[y * stride + x * 3..], stride)? {
            return Ok(false);
        }
    }
    Ok(true)
}

/// Write one transposed plane directly into a band. Input rows can have
/// padding or pixels past the visible edge. The output band has one row
/// per visible input column.
pub(super) fn transpose_plane<'a>(
    out: &mut [u8],
    stride: usize,
    left: usize,
    h: usize,
    reverse: bool,
    up: bool,
    row: impl Fn(usize) -> &'a [u8],
) {
    let w = out.len() / stride;
    let x = if reverse { stride - left - h } else { left };
    let source_row = |i| row(if reverse { h - 1 - i } else { i });
    let source_x = |i| if up { w - 1 - i } else { i };
    for first in (0..h & !7).step_by(8) {
        let rows = std::array::from_fn(|k| &source_row(first + k)[..w]);
        if up {
            transpose8::<true>(rows, out, stride, x + first);
        } else {
            transpose8::<false>(rows, out, stride, x + first);
        }
        for j in w & !7..w {
            let start = j * stride + x + first;
            let column = rows.map(|r| r[source_x(j)]);
            out[start..start + 8].copy_from_slice(&column);
        }
    }
    for i in h & !7..h {
        let src = source_row(i);
        for (j, dst) in out.chunks_exact_mut(stride).enumerate() {
            dst[x + i] = src[source_x(j)];
        }
    }
}

#[inline]
fn transpose8<const UP: bool>(rows: [&[u8]; 8], out: &mut [u8], stride: usize, x: usize) {
    // One size check per eight input rows. A column in the source
    // corresponds to exactly one row in the output plane.
    assert!(stride >= 8 && x <= stride - 8);
    let width = out.len() / stride;
    assert!(rows.iter().all(|row| row.len() == width));
    let block_size = stride.checked_mul(8).expect("eight rows fit");
    for (i, block) in out.chunks_exact_mut(block_size).enumerate() {
        let start = if UP { width - 8 * (i + 1) } else { 8 * i };
        let r = rows.map(|row| {
            // SAFETY: each block covers eight whole strides, hence
            // 8*(i+1) <= width. [u8; 8] has alignment one.
            unsafe { row.as_ptr().add(start).cast::<[u8; 8]>().read() }
        });
        let mut columns = transpose_block(r);
        if UP {
            columns.reverse();
        }
        for (j, col) in columns.into_iter().enumerate() {
            // SAFETY: j < 8, x+8 <= stride, and the block is exactly
            // eight strides. Adjacent iterations write distinct rows.
            unsafe {
                block
                    .as_mut_ptr()
                    .add(j * stride + x)
                    .cast::<[u8; 8]>()
                    .write(col)
            };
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
            for (flip, up) in [(false, false), (true, false), (false, true), (true, true)] {
                let out = Rotated420::oriented(&src, 48, h, flip, up).unwrap();
                for p in 0..3 {
                    let div = if p == 0 { 1 } else { 2 };
                    let n = h / div;
                    for y in 0..48 / div {
                        let row = out.row(p, y);
                        assert_eq!(row.len(), n);
                        for (x, &actual) in row.iter().enumerate() {
                            let sy = if flip { n - 1 - x } else { x };
                            let sx = if up { 48 / div - 1 - y } else { y };
                            assert_eq!(actual, src.row(p, sy)[sx]);
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn luma_band_clips_padding_and_keeps_both_neighbors() {
        // Every residue modulo the SIMD block size, including axes
        // shorter than one block and reversed partial trailing blocks.
        for w in 1..=17 {
            for h in 1..=17 {
                let stride = h + 11;
                let source: Vec<_> = (0..(w + 3) * h).map(|n| (n * 23 + n / 9) as u8).collect();
                let row = |r: usize| &source[r * (w + 3)..(r + 1) * (w + 3)];
                for (reverse, up) in [(true, false), (false, true), (true, true), (false, false)] {
                    let mut out = vec![0x79; w * stride];
                    transpose_plane(&mut out, stride, 4, h, reverse, up, row);
                    let mut expected = vec![0x79; w * stride];
                    for sy in 0..h {
                        for sx in 0..w {
                            let dx = if reverse { stride - 5 - sy } else { 4 + sy };
                            let dy = if up { w - 1 - sx } else { sx };
                            expected[dy * stride + dx] = row(sy)[sx];
                        }
                    }
                    assert_eq!(out, expected, "{w}×{h} reverse={reverse} up={up}");
                }
            }
        }
    }

    #[cfg(any(
        target_arch = "x86_64",
        all(target_arch = "aarch64", target_endian = "little")
    ))]
    #[test]
    fn rotated_rgb_windows_preserve_reversed_edges_and_neighbouring_columns() {
        use super::super::{Format, Transform};
        let src = Picture(std::array::from_fn(|p| {
            (0..53 * 4096)
                .map(|i| (i * 83 + p * 59 + i / 13) as u8)
                .collect()
        }));
        let color = super::super::Nclx {
            matrix: 6,
            full_range: true,
            ..heif_pixels::ENCODE_COLOR
        };
        for (w, h) in [(2, 64), (46, 70), (48, 896), (46, 1602), (48, 4096)] {
            let rgb =
                heif_pixels::render_format(&src, 48, h as u32, color, false, Format::I420).unwrap();
            let stride = (h + 9) * 3;
            for (flip_x, flip_y) in [(false, false), (false, true), (true, false), (true, true)] {
                let layout = Transform {
                    transpose: true,
                    flip_x,
                    flip_y,
                };
                let mut out = vec![0x79; w * stride];
                let mut expected = out.clone();
                let wrote =
                    write_rgb_band(&src, (w, h), layout, color, &mut out, stride, 4).unwrap();
                assert_eq!(wrote, heif_pixels::color_kernel() != "scalar");
                if wrote {
                    for i in 0..w {
                        for j in 0..h {
                            let x = if flip_x { 5 + h - 1 - j } else { 4 + j };
                            let y = if flip_y { w - 1 - i } else { i };
                            let start = y * stride + x * 3;
                            let offset = (j * 48 + i) * 3;
                            expected[start..start + 3]
                                .copy_from_slice(&rgb.bytes[offset..offset + 3]);
                        }
                    }
                }
                assert!(out == expected, "{w}×{h} {flip_x} {flip_y}");
            }
        }
    }

    #[cfg(feature = "encode")]
    #[test]
    fn transposed_rgb_strips_cover_both_flips_and_partial_edges() {
        use super::super::{Grid, Nclx, Orientation, Target, render_grid};
        // Multiple strips in the top row, a clipped right column and
        // a partial 16-row block in the last row.
        let (w, h) = (240, 410);
        let pixels: Vec<_> = (0..w * h)
            .flat_map(|i| [(i / w) as u8, (i % w) as u8, (i / 11) as u8])
            .collect();
        let options = crate::GridEncodeOptions {
            tile_size: (128, 320),
            ..Default::default()
        };
        let file = crate::encode_grid(&pixels, w, h, options).unwrap();
        let mut grid = Grid::parse(&file).unwrap();
        let (w, h) = (w as usize, h as usize);
        for full_range in [false, true] {
            grid.color = Some(Nclx {
                primaries: 1,
                transfer: 13,
                matrix: 1,
                full_range,
            });
            grid.orientation.clear();
            let source = render_grid(&grid, 1, None, Target::Rgb).unwrap();
            assert_eq!(source.format, super::super::Format::I420);
            for turn in [1, 3] {
                for mirror in [false, true] {
                    grid.orientation = vec![Orientation::Rotate(turn)];
                    if mirror {
                        grid.orientation.push(Orientation::Mirror(1));
                    }
                    let out = render_grid(&grid, 4, None, Target::Rgb).unwrap();
                    assert_eq!((out.width as usize, out.height as usize), (h, w));
                    for (i, rgb) in out.bytes.chunks_exact(3).enumerate() {
                        let (x, y) = (i % h, i / h);
                        let sx = if turn == 1 { w - 1 - y } else { y };
                        let sy = if (turn == 3) ^ mirror { h - 1 - x } else { x };
                        let start = 3 * (sy * w + sx);
                        assert_eq!(rgb, &source.bytes[start..start + 3], "pixel {x},{y}");
                    }
                }
            }
        }
    }
}
