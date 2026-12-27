// SPDX-License-Identifier: LGPL-3.0-or-later
//! Bridges between dense component planes, caller-provided RGB and tile grids.
use super::*;
use storage::zero;

impl Image {
    /// Both uncompressed decoders and encoders are statically available.
    /// Optional generic compression is a separate capability.
    pub fn codec_name(fourcc: [u8; 4]) -> Option<&'static str> {
        matches!(&fourcc, b"unci" | b"uncv").then_some("builtin")
    }

    /// Validate storage before using publicly editable component buffers.
    pub(super) fn validate_pixels(&self) -> Result<()> {
        self.layout.packet_size(self.width, self.height)?;
        self.check_planes()
    }

    /// Import RGB or RGBA pixels. Stride is in bytes, including any row padding.
    pub fn from_rgb8(
        width: u32,
        height: u32,
        alpha: bool,
        stride: usize,
        data: &[u8],
    ) -> Result<Self> {
        Self::import_rgb(width, height, alpha, 8, true, stride, data)
    }

    /// Import interleaved RGB or RGBA in 16-bit words. Samples are right-aligned.
    /// This describes input byte order only. The stored representation uses
    /// the normal uncompressed pixel layout and its byte order.
    pub fn from_rgb16(
        width: u32,
        height: u32,
        alpha: bool,
        depth: u16,
        little_endian: bool,
        stride: usize,
        data: &[u8],
    ) -> Result<Self> {
        if !(9..=16).contains(&depth) {
            return Err(Error::Invalid("16-bit RGB channel depth"));
        }
        Self::import_rgb(width, height, alpha, depth, little_endian, stride, data)
    }

    fn import_rgb(
        width: u32,
        height: u32,
        alpha: bool,
        depth: u16,
        little: bool,
        stride: usize,
        data: &[u8],
    ) -> Result<Self> {
        let bytes = usize::from(depth).div_ceil(8);
        let pixel = (3 + usize::from(alpha)) * bytes;
        let row = (width as usize).checked_mul(pixel).ok_or(Error::Limit)?;
        let rows = height.checked_sub(1).ok_or(BAD)? as usize;
        let need = rows
            .checked_mul(stride)
            .and_then(|n| n.checked_add(row))
            .ok_or(Error::Limit)?;
        if row == 0 || stride < row || data.len() < need {
            return Err(Error::Invalid("RGB stride or buffer"));
        }
        let mut out = Layout::rgb(depth, alpha).blank(width, height)?;
        for (y, line) in data[..need].chunks(stride).enumerate() {
            for (x, p) in line[..row].chunks_exact(pixel).enumerate() {
                let at = (y * width as usize + x) * bytes;
                for (plane, sample) in out.planes.iter_mut().zip(p.chunks_exact(bytes)) {
                    let dst = &mut plane[at..at + bytes];
                    dst.copy_from_slice(sample);
                    if !little {
                        dst.reverse();
                    }
                    if bytes == 2
                        && u32::from(u16::from_le_bytes([dst[0], dst[1]])) >= (1u32 << depth)
                    {
                        return Err(Error::Invalid("RGB sample exceeds declared depth"));
                    }
                }
            }
        }
        Ok(out)
    }

    /// Copy one dense plane to rows with libheif 1.23.7's default byte stride.
    /// This reproduces the row layout, without promising aligned base pointers.
    /// Returns (row stride in bytes, zero-padded data) for the visible rows.
    pub fn padded_plane(&self, index: usize) -> Result<(usize, Vec<u8>)> {
        self.validate_pixels()?;
        let (w, h) = self.layout.dimensions(index, self.width, self.height)?;
        let c = &self.layout.components[index];
        if c.depth > 16 {
            return Err(Error::Unsupported("padded plane precision"));
        }
        let bytes = c.bytes();
        let row = w as usize * bytes;
        let mut stride = ((w as usize).max(64).next_multiple_of(2) * bytes).next_multiple_of(16);
        if stride % 512 == 0 {
            stride += 64;
        }
        let size = stride
            .checked_mul(h as usize)
            .filter(|n| *n <= MAX_BYTES)
            .ok_or(Error::Limit)?;
        let mut out = zero(size)?;
        for (src, dst) in self.planes[index]
            .chunks_exact(row)
            .zip(out.chunks_exact_mut(stride))
        {
            dst[..row].copy_from_slice(src);
        }
        Ok((stride, out))
    }

    /// Replace one dense plane only if its byte length matches this layout,
    /// including chroma subsampling and the channel's storage precision.
    pub fn replace_plane(&mut self, index: usize, pixels: Vec<u8>) -> Result<()> {
        self.validate_pixels()?;
        let plane = self.planes.get_mut(index).ok_or(BAD)?;
        if pixels.len() != plane.len() {
            return Err(Error::Invalid("component plane size"));
        }
        *plane = pixels;
        Ok(())
    }

    /// Allocate a blank grid using this image as the prototype for a single tile.
    /// Every tile has the same dimensions. Blank pixels remain zero until written.
    pub fn blank_tiled(&self, columns: u32, rows: u32) -> Result<Self> {
        self.validate_pixels()?;
        let mut grid = self.layout.clone();
        if (grid.columns, grid.rows) != (1, 1) {
            return Err(BAD);
        }
        grid.columns = columns;
        grid.rows = rows;
        let mut image = grid.blank(
            self.width.checked_mul(columns).ok_or(Error::Limit)?,
            self.height.checked_mul(rows).ok_or(Error::Limit)?,
        )?;
        image.color = self.color;
        Ok(image)
    }

    /// Replace a complete tile in memory. Validate every plane before writing,
    /// and scale the origin independently on each subsampled component grid.
    pub fn set_tile(&mut self, col: u32, row: u32, tile: &Self) -> Result<()> {
        self.validate_pixels()?;
        tile.validate_pixels()?;
        let (cols, rows) = (self.layout.columns, self.layout.rows);
        let mut single = self.layout.clone();
        single.local_tile((self.width, self.height), col, row)?;
        if tile.layout != single
            || tile.color != self.color
            || tile.width != self.width / cols
            || tile.height != self.height / rows
        {
            return Err(Error::Invalid("uncompressed tile"));
        }
        for (i, (source, destination)) in tile.planes.iter().zip(&mut self.planes).enumerate() {
            let (w, h) = single.dimensions(i, tile.width, tile.height)?;
            let row_len = w as usize * single.components[i].bytes();
            for (y, src) in source.chunks_exact(row_len).enumerate() {
                let dest =
                    ((row as usize * h as usize + y) * cols as usize + col as usize) * row_len;
                destination[dest..dest + row_len].copy_from_slice(src);
            }
        }
        Ok(())
    }

    /// Normalize unsigned planes to eight bits, without tone mapping.
    pub fn to_sdr8(&self) -> Result<Self> {
        self.to_bit_depth(8)
    }

    /// Change the precision of unsigned planes independently, preserving
    /// subsampling and component order. Widening repeats high bits instead
    /// of leaving black low bits. Narrowing discards the low bits.
    pub fn to_bit_depth(&self, depth: u16) -> Result<Self> {
        self.validate_pixels()?;
        if !(1..=16).contains(&depth) {
            return Err(Error::Unsupported("output component depth"));
        }
        let mut layout = self.layout.clone();
        for c in &mut layout.components {
            if c.format != SampleFormat::Unsigned || !(1..=16).contains(&c.depth) {
                return Err(Error::Unsupported("input component depth"));
            }
            c.depth = depth;
            c.align = 0;
        }
        layout.interleave = Interleave::Component;
        layout.little_endian = false;
        layout.pixel_size = 0;
        layout.row_align = 0;
        layout.tile_align = 0;
        layout.block_size = 0;
        layout.block_pad_lsb = false;
        layout.block_little_endian = false;
        layout.block_reversed = false;
        layout.pad_unknown = false;
        let mut out = layout.blank(self.width, self.height)?;
        out.color = self.color;
        for ((c, src), dst) in self
            .layout
            .components
            .iter()
            .zip(&self.planes)
            .zip(&mut out.planes)
        {
            let size = usize::from(depth.div_ceil(8));
            for (sample, d) in src.chunks_exact(c.bytes()).zip(dst.chunks_exact_mut(size)) {
                let mut code = u16::from_le_bytes([sample[0], sample.get(1).copied().unwrap_or(0)]);
                if u32::from(code) >= 1u32 << c.depth {
                    return Err(BAD);
                }
                let mut n = c.depth;
                while n < depth {
                    let add = n.min(depth - n);
                    code = (code << add) | (code >> (n - add));
                    n += add;
                }
                code >>= n - depth;
                d.copy_from_slice(&code.to_le_bytes()[..size]);
            }
        }
        Ok(out)
    }

    fn indices(&self, kinds: [u16; 3]) -> Result<[usize; 3]> {
        let mut indices = [0; 3];
        if self.planes.len() != 3 {
            return Err(Error::Unsupported("three colour components required"));
        }
        for (index, k) in indices.iter_mut().zip(kinds) {
            *index = self
                .layout
                .components
                .iter()
                .position(|c| c.kind == k)
                .ok_or(Error::Unsupported("colour components"))?;
        }
        Ok(indices)
    }

    fn convert_bt601_full(&self, depth: u16) -> Result<Self> {
        self.validate_pixels()?;
        if self
            .layout
            .components
            .iter()
            .any(|c| c.depth != depth || c.format != SampleFormat::Unsigned)
        {
            return Err(Error::Unsupported("colour component depth"));
        }
        let [luma, cb, cr] = self.indices([kind::Y, kind::CB, kind::CR])?;
        let (dx, dy) = match self.layout.sampling {
            Sampling::Full => (1, 1),
            Sampling::Yuv422 => (2, 1),
            Sampling::Yuv420 => (2, 2),
            Sampling::Yuv411 => (4, 1),
        };
        let mut layout = Layout::rgb(depth, false);
        layout.interleave = Interleave::Component;
        let mut rgb = layout.blank(self.width, self.height)?;
        rgb.color = self.color.map(|n| Nclx {
            matrix: 0,
            full_range: true,
            ..n
        });
        let w = self.width as usize;
        let stride = w.div_ceil(dx);
        let center = (1u32 << (depth - 1)) as f64;
        let bytes = usize::from(depth) / 8;
        let read = |i: usize, at: usize| {
            let p = &self.planes[i];
            if bytes == 1 {
                f64::from(p[at])
            } else {
                f64::from(u16::from_le_bytes([p[2 * at], p[2 * at + 1]]))
            }
        };
        for y in 0..self.height as usize {
            for x in 0..w {
                let p = y * w + x;
                let c = y / dy * stride + x / dx;
                let y = read(luma, p);
                let u = read(cb, c) - center;
                let v = read(cr, c) - center;
                let values = [
                    y + 1.402 * v,
                    y - 0.344136 * u - 0.714136 * v,
                    y + 1.772 * u,
                ];
                for (plane, val) in rgb.planes.iter_mut().zip(values) {
                    let n = val.round().clamp(0.0, 2.0 * center - 1.0) as u16;
                    plane[p * bytes..(p + 1) * bytes].copy_from_slice(&n.to_le_bytes()[..bytes]);
                }
            }
        }
        Ok(rgb)
    }

    /// Convert three unsigned 16-bit YCbCr planes to planar RGB16 using
    /// full-range BT.601 with nearest-neighbour chroma reconstruction.
    pub fn to_rgb16_bt601_full(&self) -> Result<Self> {
        self.convert_bt601_full(16)
    }

    fn pack_rgb(&self, bytes: usize) -> Result<Vec<u8>> {
        let [r, g, b] = self.indices([kind::RED, kind::GREEN, kind::BLUE])?;
        let mut data = zero(self.planes[r].len() * 3)?;
        for (i, pixel) in data.chunks_exact_mut(3 * bytes).enumerate() {
            for (dst, channel) in pixel.chunks_exact_mut(bytes).zip([r, g, b]) {
                dst.copy_from_slice(&self.planes[channel][i * bytes..(i + 1) * bytes]);
            }
        }
        Ok(data)
    }

    /// Convert three 16-bit YCbCr planes as in [Self::to_rgb16_bt601_full],
    /// returning tightly packed interleaved little-endian RGB words.
    pub fn to_rgb16_le(&self) -> Result<Vec<u8>> {
        self.to_rgb16_bt601_full()?.pack_rgb(2)
    }

    /// Pack unsigned 8–16 bit RGB or full-range BT.601 YCbCr into RGB8.
    /// Mixed precision is reduced per plane before any colour conversion.
    pub fn to_rgb8_interleaved(&self) -> Result<Vec<u8>> {
        let reduced = self.to_sdr8()?;
        if reduced.layout.components.iter().any(Component::is_chroma) {
            reduced.convert_bt601_full(8)?.pack_rgb(1)
        } else {
            reduced.pack_rgb(1)
        }
    }
}

impl Layout {
    /// Return the uniform precision (None for mixed depths or no channels)
    /// and the maximum precision. Padding is never a colour channel.
    pub fn component_depths(&self, include_alpha: bool) -> (Option<u16>, u16) {
        let mut depths = self
            .components
            .iter()
            .filter(|c| c.kind != kind::PADDING && (include_alpha || c.kind != kind::ALPHA))
            .map(|c| c.depth);
        let Some(first) = depths.next() else {
            return (None, 0);
        };
        depths.fold((Some(first), first), |(same, max), d| {
            (same.filter(|v| *v == d), max.max(d))
        })
    }
}

#[cfg(test)]
#[path = "precision_tests.rs"]
mod precision_tests;
