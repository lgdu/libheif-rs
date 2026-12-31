// SPDX-License-Identifier: LGPL-3.0-or-later
//! Range planning for independently tiled uncompressed image pairs.
use super::{
    AlphaReader, Error, Image, Layout, PrimaryItem, Result, Sampling, compression::Directory,
};
use std::ops::Range;

#[derive(Clone, Copy)]
struct Rect {
    x: u32,
    y: u32,
    right: u32,
    bottom: u32,
}

/// A checked rectangle on an uncompressed color/Alpha pair. Coordinates
/// refer to the stored raster. Both item directories are validated before
/// fetching data, even when their tilings or compression methods differ.
pub struct AlphaRegion<'a> {
    sources: [Source<'a>; 2],
    area: Rect,
    output: Layout,
    budget: usize,
}

impl AlphaReader<'_> {
    /// Plan a crop without expanding either image. An odd right or bottom
    /// edge is allowed. The origin must be on a chroma sample boundary.
    pub fn region(&self, left: u32, top: u32, width: u32, height: u32) -> Result<AlphaRegion<'_>> {
        let (w, h) = self.dimensions();
        if width == 0
            || height == 0
            || left >= w
            || top >= h
            || width > w - left
            || height > h - top
        {
            return Err(Error::Invalid("uncompressed region"));
        }
        let output = self.layout()?;
        let (dx, dy) = match output.sampling {
            Sampling::Full => (1, 1),
            Sampling::Yuv422 => (2, 1),
            Sampling::Yuv420 => (2, 2),
            Sampling::Yuv411 => (4, 1),
        };
        if left % dx != 0 || top % dy != 0 {
            return Err(Error::Unsupported("chroma phase at region origin"));
        }
        let area = Rect {
            x: left,
            y: top,
            right: left + width,
            bottom: top + height,
        };
        let [c, a] = self.rasters();
        let sources = [Source::new(c)?, Source::new(a)?];
        let budget = output
            .plane_bytes(width, height)?
            .checked_add(sources[0].extra.max(sources[1].extra))
            .ok_or(Error::Limit)?;
        Ok(AlphaRegion {
            sources,
            area,
            output,
            budget,
        })
    }
}

struct Source<'a> {
    item: PrimaryItem<'a>,
    storage: Storage,
    local: Layout,
    columns: u32,
    width: u32,
    height: u32,
    packet: usize,
    extra: usize,
}
enum Storage {
    Raw(Vec<(usize, usize)>),
    Compressed(Directory),
}
impl<'a> Source<'a> {
    fn new(item: PrimaryItem<'a>) -> Result<Self> {
        let mut local = item.uncompressed_layout()?;
        let (w, h) = (item.width, item.height);
        let packet = local.packet_size(w, h)?;
        let storage = if let Some(d) =
            Directory::parse(&item, local.columns, local.rows, local.interleave)?
        {
            Storage::Compressed(d)
        } else {
            if packet != item.data.len() {
                return Err(Error::Invalid("uncompressed packet size"));
            }
            Storage::Raw(local.tile_runs(w, h)?)
        };
        // Image-wide compression has only one independently readable
        // packet. Its decoded bytes still use the original internal tiling.
        let whole = matches!(&storage,Storage::Compressed(d) if !d.independent());
        let (columns, rows) = if whole {
            (1, 1)
        } else {
            (local.columns, local.rows)
        };
        let (width, height) = (w / columns, h / rows);
        if !whole {
            local.local_tile((w, h), 0, 0)?;
        }
        let extra = (packet / ((columns * rows) as usize))
            .checked_add(local.plane_bytes(width, height)?)
            .ok_or(Error::Limit)?;
        Ok(Self {
            item,
            storage,
            local,
            columns,
            width,
            height,
            packet,
            extra,
        })
    }

    fn tiles(&self, area: Rect) -> impl Iterator<Item = (usize, u32, u32)> + '_ {
        let cols = area.x / self.width..area.right.div_ceil(self.width);
        let rows = area.y / self.height..area.bottom.div_ceil(self.height);
        rows.flat_map(move |row| {
            cols.clone().map(move |col| {
                (
                    (row * self.columns + col) as usize,
                    col * self.width,
                    row * self.height,
                )
            })
        })
    }

    fn ranges(&self, n: usize, mut emit: impl FnMut(Range<usize>) -> Result<()>) -> Result<()> {
        match &self.storage {
            Storage::Raw(runs) => {
                for &(offset, size) in runs {
                    let base = offset + n * size;
                    emit(base..base + size)?;
                }
            }
            Storage::Compressed(dir) => {
                for unit in dir.selected(Some(n))? {
                    emit(unit.offset as usize..(unit.offset + unit.size) as usize)?;
                }
            }
        }
        Ok(())
    }

    fn tile<'b>(
        &self,
        n: usize,
        mut read: impl FnMut(u32, Range<usize>) -> Result<&'b [u8]>,
    ) -> Result<Image> {
        let mut get = |range: Range<usize>| {
            let len = range.len();
            let data = read(self.item.id, range)?;
            if data.len() != len {
                return Err(Error::Truncated);
            }
            Ok(data)
        };
        let (w, h) = (self.width, self.height);
        let data = match &self.storage {
            Storage::Compressed(dir) => {
                let data = dir.expand(Some(n), self.packet, get)?;
                if !dir.independent() {
                    return self.local.decode_packet(w, h, &data);
                }
                data
            }
            Storage::Raw(runs) => {
                if let [(offset, size)] = runs.as_slice() {
                    let base = offset + n * size;
                    return self.local.decode_packet(w, h, get(base..base + size)?);
                }
                let mut packet = Vec::new();
                packet
                    .try_reserve_exact(self.local.packet_size(w, h)?)
                    .map_err(|_| Error::Limit)?;
                self.ranges(n, |range| {
                    packet.extend_from_slice(get(range)?);
                    Ok(())
                })?;
                packet
            }
        };
        self.local.decode_grouped(w, h, &data)
    }
}

impl AlphaRegion<'_> {
    /// Required bytes under [Image::decode_with_byte_budget]'s accounting:
    /// all joined destination planes plus one unpacked storage tile and
    /// its dense planes. Input, directory and codec scratch are separate.
    pub fn required_bytes(&self) -> usize {
        self.budget
    }

    /// Visit item IDs and item-relative byte ranges in exact read order.
    /// A tile-component packet can require multiple disjoint ranges.
    pub fn visit_ranges(
        &self,
        mut visit: impl FnMut(u32, Range<usize>) -> Result<()>,
    ) -> Result<()> {
        for s in &self.sources {
            for (n, ..) in s.tiles(self.area) {
                s.ranges(n, |r| visit(s.item.id, r))?;
            }
        }
        Ok(())
    }

    /// Read from the resolved items, reusing the validated plan.
    pub fn decode(&self, limit: usize) -> Result<Image> {
        self.decode_with(limit, |id, r| {
            let s = &self.sources[usize::from(id != self.sources[0].item.id)];
            s.item.data.get(r).ok_or(Error::Truncated)
        })
    }

    /// Read from a caller's cache. Return the exact slice for each request.
    /// No request occurs if the joint budget fails. A failed call returns
    /// no partial image and the plan can immediately be used again.
    pub fn decode_with<'b>(
        &self,
        limit: usize,
        mut read: impl FnMut(u32, Range<usize>) -> Result<&'b [u8]>,
    ) -> Result<Image> {
        if limit < self.budget {
            return Err(Error::Limit);
        }
        let area = self.area;
        let mut joined = self
            .output
            .blank(area.right - area.x, area.bottom - area.y)?;
        joined.color = self.sources[0].item.color;
        let mut base = 0;
        for s in &self.sources {
            for (n, x, y) in s.tiles(area) {
                let tile = s.tile(n, &mut read)?;
                copy(&tile, x, y, area, &mut joined, base)?;
            }
            base += s.local.components.len();
        }
        Ok(joined)
    }
}

fn copy(tile: &Image, x: u32, y: u32, area: Rect, out: &mut Image, base: usize) -> Result<()> {
    let (u, v) = (x.max(area.x), y.max(area.y));
    let (width, height) = (
        (x + tile.width).min(area.right) - u,
        (y + tile.height).min(area.bottom) - v,
    );
    for (i, plane) in tile.planes.iter().enumerate() {
        // Tile and crop origins are both chroma-aligned, hence so is
        // their intersection. Only its right and bottom can need ceil.
        let (sx, sy) = tile.layout.dimensions(i, u - x, v - y)?;
        let (dx, dy) = tile.layout.dimensions(i, u - area.x, v - area.y)?;
        let (w, h) = tile.layout.dimensions(i, width, height)?;
        let src_pitch = tile.layout.dimensions(i, tile.width, tile.height)?.0;
        let dst_pitch = out.layout.dimensions(base + i, out.width, out.height)?.0;
        let bytes = tile.layout.components[i].bytes();
        for j in 0..h {
            let start = ((sy + j) * src_pitch + sx) as usize * bytes;
            let dest = ((dy + j) * dst_pitch + dx) as usize * bytes;
            let len = w as usize * bytes;
            out.planes[base + i][dest..dest + len].copy_from_slice(&plane[start..start + len]);
        }
    }
    Ok(())
}
