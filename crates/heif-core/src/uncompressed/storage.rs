// SPDX-License-Identifier: LGPL-3.0-or-later
use super::*;
use std::ops::Range;

/// Full chroma planes use rounded-up dimensions. The upstream 128x129
/// fixture instead stores just 64 chroma rows. Accept that representation
/// only when explicitly selected, never for an arbitrary short packet.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum ChromaEdge {
    #[default]
    Complete,
    FloorRows,
}

fn round(n: u64, alignment: u32) -> u64 {
    let a = u64::from(alignment.max(1));
    n.div_ceil(a) * a
}
fn bounded(n: u64) -> Result<usize> {
    if n > MAX_BYTES as u64 {
        Err(Error::Limit)
    } else {
        Ok(n as usize)
    }
}
pub(super) fn zero(n: usize) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    bytes.try_reserve_exact(n).map_err(|_| Error::Limit)?;
    bytes.resize(n, 0);
    Ok(bytes)
}

// A band is a sequence of rows of one or more interleaved components.
// A tile-component stream has one independent sequence of tiles per band.
struct Band {
    components: Range<usize>,
    w: usize,
    h: usize,
    offset: usize,
    row_step: usize,
    tile_step: usize,
    block_pad: usize,
}
struct Plan {
    bands: Vec<Band>,
    size: usize,
}

impl Layout {
    pub fn dimensions(&self, index: usize, w: u32, h: u32) -> Result<(u32, u32)> {
        let c = self.components.get(index).ok_or(BAD)?;
        let (dx, dy) = if c.is_chroma() {
            match self.sampling {
                Sampling::Full => (1, 1),
                Sampling::Yuv422 => (2, 1),
                Sampling::Yuv420 => (2, 2),
                Sampling::Yuv411 => (4, 1),
            }
        } else {
            (1, 1)
        };
        Ok((w.div_ceil(dx), h.div_ceil(dy)))
    }
    pub(super) fn plane_bytes(&self, w: u32, h: u32) -> Result<usize> {
        self.check()?;
        if w == 0 || h == 0 || w % self.columns != 0 || h % self.rows != 0 {
            return Err(BAD);
        }
        if u64::from(w) * u64::from(h) > crate::item::MAX_DERIVED_PIXELS {
            return Err(Error::Limit);
        }
        let mut total = 0;
        for (i, c) in self.components.iter().enumerate() {
            let (pw, ph) = self.dimensions(i, w, h)?;
            let (tw, th) = self.dimensions(i, w / self.columns, h / self.rows)?;
            if tw.checked_mul(self.columns) != Some(pw) || th.checked_mul(self.rows) != Some(ph) {
                return Err(Error::Unsupported("tile boundary splits chroma"));
            }
            total += u64::from(pw) * u64::from(ph) * c.bytes() as u64;
        }
        bounded(total)
    }
    fn plan(&self, width: u32, height: u32, edge: ChromaEdge) -> Result<Plan> {
        self.plane_bytes(width, height)?;
        if edge == ChromaEdge::FloorRows
            && (self.sampling != Sampling::Yuv420
                || height % 2 == 0
                || height == 1
                || width % 2 != 0
                || self.rows != 1
                || self.columns != 1
                || self.interleave != Interleave::Component)
        {
            return Err(Error::Unsupported("floor chroma layout"));
        }
        let mut bands = Vec::new();
        let mut i = 0;
        let mut offset = 0u64;
        let tile_count = u64::from(self.columns) * u64::from(self.rows);
        while i < self.components.len() {
            let (w, mut h) = self.dimensions(i, width / self.columns, height / self.rows)?;
            if edge == ChromaEdge::FloorRows && self.components[i].is_chroma() {
                h -= 1;
            }
            let end = match self.interleave {
                Interleave::Pixel => self.components.len(),
                Interleave::Mixed if self.components[i].is_chroma() => i + 2,
                _ => i + 1,
            };
            let group = &self.components[i..end];
            let packed = |mut at: u64| {
                for c in group {
                    if c.align == 0 {
                        at += u64::from(c.depth)
                    } else {
                        at = round(at, 8) + 8 * u64::from(c.align)
                    }
                }
                at
            };
            let bits = packed(0);
            let mut pad = 0;
            let row_bits = if self.block_size != 0 {
                let block = u64::from(self.block_size) * 8;
                if bits > block
                    || (self.pixel_size != 0 && self.pixel_size != u32::from(self.block_size))
                {
                    return Err(BAD);
                }
                if 2 * bits <= block && self.pixel_size == 0 {
                    return Err(Error::Unsupported("multiple samples per block"));
                }
                if !self.block_pad_lsb {
                    pad = block - bits
                }
                block * u64::from(w)
            } else if self.pixel_size != 0 {
                let size = u64::from(self.pixel_size) * 8;
                if size < bits {
                    return Err(BAD);
                }
                size * u64::from(w)
            } else {
                // After the first aligned field the phase repeats each pixel.
                bits + (packed(bits) - bits) * u64::from(w - 1)
            };
            let stride = round(row_bits.div_ceil(8), self.row_align);
            bounded(stride)?;
            let span = match self.interleave {
                Interleave::Row => stride,
                Interleave::TileComponent => round(stride * u64::from(h), self.tile_align),
                _ => stride * u64::from(h),
            };
            bands.push(Band {
                components: i..end,
                w: w as usize,
                h: h as usize,
                offset: bounded(offset)?,
                row_step: stride as usize,
                tile_step: bounded(span)?,
                block_pad: pad as usize,
            });
            offset += if self.interleave == Interleave::TileComponent {
                span * tile_count
            } else {
                span
            };
            bounded(offset)?;
            i = end;
        }
        if self.interleave != Interleave::TileComponent {
            if self.interleave == Interleave::Row {
                for b in &mut bands {
                    b.row_step = offset as usize
                }
                offset *= u64::from(height / self.rows);
                bounded(offset)?;
            }
            let tile = round(offset, self.tile_align);
            for b in &mut bands {
                b.tile_step = bounded(tile)?
            }
            offset = tile * tile_count;
        }
        Ok(Plan {
            size: bounded(offset)?,
            bands,
        })
    }
    // With image_tile compression, each unit holds one complete tile.
    // Tile-component interleave otherwise stores all tiles of the first
    // component before the second component. Keep per-component padding.
    fn grouped_plan(&self, width: u32, height: u32) -> Result<Plan> {
        let mut plan = self.plan(width, height, ChromaEdge::Complete)?;
        if self.interleave == Interleave::TileComponent {
            let tile_size = plan.size / (self.columns * self.rows) as usize;
            let mut pos = 0;
            for band in &mut plan.bands {
                band.offset = pos;
                pos += band.tile_step;
                band.tile_step = tile_size;
            }
            debug_assert_eq!(pos, tile_size);
        }
        Ok(plan)
    }
    // In tile-component order one tile is spread over several bands.
    // Each band still has a constant stride including its alignment bytes.
    pub(super) fn tile_runs(&self, w: u32, h: u32) -> Result<Vec<(usize, usize)>> {
        let plan = self.plan(w, h, ChromaEdge::Complete)?;
        if self.interleave == Interleave::TileComponent {
            Ok(plan
                .bands
                .into_iter()
                .map(|b| (b.offset, b.tile_step))
                .collect())
        } else {
            Ok(vec![(0, plan.size / (self.columns * self.rows) as usize)])
        }
    }

    pub fn packet_size(&self, width: u32, height: u32) -> Result<usize> {
        Ok(self.plan(width, height, ChromaEdge::Complete)?.size)
    }
    pub fn blank(&self, width: u32, height: u32) -> Result<Image> {
        self.plane_bytes(width, height)?;
        let mut planes = Vec::with_capacity(self.components.len());
        for (i, c) in self.components.iter().enumerate() {
            let (w, h) = self.dimensions(i, width, height)?;
            planes.push(zero(w as usize * h as usize * c.bytes())?);
        }
        Ok(Image {
            width,
            height,
            layout: self.clone(),
            planes,
            color: None,
        })
    }
    pub fn decode_packet(&self, width: u32, height: u32, data: &[u8]) -> Result<Image> {
        self.read(width, height, data, ChromaEdge::Complete, None)
    }
    pub fn decode_with_edges(
        &self,
        width: u32,
        height: u32,
        data: &[u8],
        edge: ChromaEdge,
    ) -> Result<Image> {
        self.read(width, height, data, edge, None)
    }
    /// Decode only the requested tile, using the complete sample's offsets.
    pub fn decode_tile(
        &self,
        width: u32,
        height: u32,
        data: &[u8],
        col: u32,
        row: u32,
    ) -> Result<Image> {
        if col >= self.columns || row >= self.rows {
            return Err(Error::Invalid("uncompressed tile index"));
        }
        self.read(width, height, data, ChromaEdge::Complete, Some((col, row)))
    }
    fn read(
        &self,
        width: u32,
        height: u32,
        data: &[u8],
        edge: ChromaEdge,
        tile: Option<(u32, u32)>,
    ) -> Result<Image> {
        let plan = self.plan(width, height, edge)?;
        self.read_plan(width, height, data, tile, &plan)
    }

    pub(super) fn decode_grouped(&self, width: u32, height: u32, data: &[u8]) -> Result<Image> {
        let plan = self.grouped_plan(width, height)?;
        self.read_plan(width, height, data, None, &plan)
    }

    fn read_plan(
        &self,
        width: u32,
        height: u32,
        data: &[u8],
        tile: Option<(u32, u32)>,
        plan: &Plan,
    ) -> Result<Image> {
        if data.len() != plan.size {
            return Err(Error::Invalid("uncompressed packet size"));
        }
        let mut out = if let Some((col, row)) = tile {
            let mut single = self.clone();
            single.local_tile((width, height), col, row)?;
            single.blank(width / self.columns, height / self.rows)?
        } else {
            self.blank(width, height)?
        };
        self.visit(plan, tile, |i, at, field| {
            let dest = &mut out.planes[i][at..at + field.c.bytes()];
            field.read(data, dest);
            Ok(())
        })?;
        Ok(out)
    }

    fn visit(
        &self,
        plan: &Plan,
        tile: Option<(u32, u32)>,
        mut sample: impl FnMut(usize, usize, Field<'_>) -> Result<()>,
    ) -> Result<()> {
        let cols = self.columns as usize;
        let tiles = match tile {
            Some((x, y)) => {
                let t = y as usize * cols + x as usize;
                t..t + 1
            }
            None => 0..cols * self.rows as usize,
        };
        for t in tiles {
            let (tx, ty, ncols) = if tile.is_some() {
                (0, 0, 1)
            } else {
                (t % cols, t / cols, cols)
            };
            for band in &plan.bands {
                let start = band.offset + t * band.tile_step;
                for y in 0..band.h {
                    let base = start + y * band.row_step;
                    let mut bits = 0;
                    let first = ((ty * band.h + y) * ncols + tx) * band.w;
                    for dst in first..first + band.w {
                        let pixel = bits;
                        bits += band.block_pad;
                        for j in band.components.clone() {
                            let i = if self.block_reversed {
                                band.components.end - 1 - (j - band.components.start)
                            } else {
                                j
                            };
                            let c = &self.components[i];
                            let depth = c.depth as usize;
                            let at = if c.align != 0 {
                                bits = bits.next_multiple_of(8);
                                let start = bits;
                                bits += usize::from(c.align) * 8;
                                if self.little_endian {
                                    start
                                } else {
                                    bits - depth
                                }
                            } else {
                                bits += depth;
                                bits - depth
                            };
                            sample(
                                i,
                                dst * c.bytes(),
                                Field {
                                    c,
                                    base,
                                    at,
                                    little: self.little_endian,
                                    reverse: if self.block_little_endian {
                                        self.block_size as usize
                                    } else {
                                        0
                                    },
                                },
                            )?;
                        }
                        if self.block_size != 0 {
                            bits = pixel + usize::from(self.block_size) * 8
                        } else if self.pixel_size != 0 {
                            bits = pixel + self.pixel_size as usize * 8
                        }
                    }
                }
            }
        }
        Ok(())
    }
}
impl Image {
    pub fn encode_packet(&self) -> Result<Vec<u8>> {
        self.encode_with_plan(
            self.layout
                .plan(self.width, self.height, ChromaEdge::Complete)?,
        )
    }
    pub(super) fn encode_grouped(&self) -> Result<Vec<u8>> {
        self.encode_with_plan(self.layout.grouped_plan(self.width, self.height)?)
    }
    /// Validate plane lengths after validating the layout and canvas bounds.
    pub(super) fn check_planes(&self) -> Result<()> {
        let l = &self.layout;
        if self.planes.len() != l.components.len() {
            return Err(BAD);
        }
        for (i, (plane, c)) in self.planes.iter().zip(&l.components).enumerate() {
            let (w, h) = l.dimensions(i, self.width, self.height)?;
            if plane.len() != w as usize * h as usize * c.bytes() {
                return Err(Error::Invalid("component plane size"));
            }
        }
        Ok(())
    }
    fn encode_with_plan(&self, plan: Plan) -> Result<Vec<u8>> {
        self.check_planes()?;
        let l = &self.layout;
        let mut out = zero(plan.size)?;
        l.visit(&plan, None, |i, at, field| {
            let value = &self.planes[i][at..at + field.c.bytes()];
            field.write(&mut out, value)
        })?;
        Ok(out)
    }
}

struct Field<'a> {
    c: &'a Component,
    base: usize,
    at: usize,
    little: bool,
    reverse: usize,
}
impl Field<'_> {
    fn index(&self, byte: usize) -> usize {
        self.base
            + if self.reverse == 0 {
                byte
            } else {
                let offset = byte % self.reverse;
                byte - offset + (self.reverse - 1 - offset)
            }
    }
    // Byte order applies to the two floating-point parts separately.
    fn memory_byte(&self, n: usize) -> usize {
        let bytes = self.c.bytes();
        let unit = if self.c.format == SampleFormat::Complex {
            bytes / 2
        } else {
            bytes
        };
        if self.little {
            n
        } else {
            n / unit * unit + unit - 1 - n % unit
        }
    }
    fn read(&self, src: &[u8], dst: &mut [u8]) {
        let n = usize::from(self.c.depth);
        if self.at % 8 == 0 && (n % 8 == 0 || self.little && self.c.align != 0) {
            for i in 0..dst.len() {
                dst[self.memory_byte(i)] = src[self.index(self.at / 8 + i)]
            }
            if n % 8 != 0 {
                dst[dst.len() - 1] &= (1 << (n % 8)) - 1;
            }
        } else {
            for k in 0..n {
                let pos = self.at + k;
                let shift = if n % 8 == 0 {
                    self.memory_byte(k / 8) * 8 + 7 - k % 8
                } else {
                    n - 1 - k
                };
                dst[shift / 8] |= ((src[self.index(pos / 8)] >> (7 - pos % 8)) & 1) << (shift % 8);
            }
        }
    }
    fn write(&self, dst: &mut [u8], src: &[u8]) -> Result<()> {
        let n = usize::from(self.c.depth);
        if n % 8 != 0 && src[src.len() - 1] >> (n % 8) != 0 {
            return Err(Error::Invalid("component value exceeds precision"));
        }
        if self.at % 8 == 0 && (n % 8 == 0 || self.little && self.c.align != 0) {
            for i in 0..src.len() {
                dst[self.index(self.at / 8 + i)] = src[self.memory_byte(i)]
            }
        } else {
            for k in 0..n {
                let pos = self.at + k;
                let shift = if n % 8 == 0 {
                    self.memory_byte(k / 8) * 8 + 7 - k % 8
                } else {
                    n - 1 - k
                };
                dst[self.index(pos / 8)] |= ((src[shift / 8] >> (shift % 8)) & 1) << (7 - pos % 8);
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tiled_uncv_visits_each_sample_byte_once() {
        let mut l = Layout::rgb(8, false);
        l.interleave = Interleave::Component;
        l.columns = 2;
        l.rows = 2;
        let plan = l.plan(4, 4, ChromaEdge::Complete).unwrap();
        let mut reads = [0; 48];
        l.visit(&plan, None, |_, _, field| {
            reads[field.index(field.at / 8)] += 1;
            Ok(())
        })
        .unwrap();
        assert_eq!(reads, [1; 48]);
    }
}
