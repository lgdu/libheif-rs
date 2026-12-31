// SPDX-License-Identifier: LGPL-3.0-or-later
//! Deferred metadata and bounded composition for images outside the native
//! AV1 and HEVC fast paths. Never resolve a pixel input while walking headers.
use crate::{Error, Failure, context::Handle, decode::Info, image::Image, options::Settings};
use heif_core::ImageIndex;

pub(super) fn directory(index: &ImageIndex<'_>, id: u32, err: Failure) -> Result<Info, Failure> {
    let kind = index.item(id).ok_or(Failure::NoItem)?.kind;
    if !matches!(&kind, b"mski" | b"grid" | b"iden" | b"iovl") {
        return Err(err);
    }
    let mut child = id;
    let mut rgb = false;
    let mut seen = std::collections::BTreeSet::new();
    let leaf = loop {
        if !seen.insert(child) {
            break None;
        }
        match index.item(child).map(|v| v.kind) {
            Some(k) if matches!(&k, b"iovl" | b"grid" | b"iden") => {
                rgb |= &k == b"iovl";
                let Some(edge) = index
                    .references()
                    .find(|e| e.from == child && &e.kind == b"dimg")
                else {
                    break None;
                };
                child = edge.to;
            }
            v => break v,
        }
    };
    let bits = match leaf.as_ref() {
        Some(b"mski") => i32::from(index.directory_geometry(child)?.2.ok_or(Failure::Invalid)?),
        Some(b"unci") => {
            rgb = true;
            index
                .resolve(child)?
                .uncompressed_raster()
                .uncompressed_channels()?
                .0
                .first()
                .map_or(-1, |c| c.depth.into())
        }
        Some(b"j2k1" | b"jpeg" | b"avc1" | b"vvc1") => {
            rgb = true;
            crate::decode::describe(index, child)?.luma
        }
        None if &kind == b"iden" && index.item(child).is_none() => {
            // Only the C directory parser can retain an unavailable hidden
            // identity. Its ispe is queryable. There is no decoder format
            // to infer and the absent target must never be synthesized.
            let (stored, display, _) = index.directory_geometry(id)?;
            let mut info = Info::unfinished_grid(id, display, false);
            (info.ispe_width, info.ispe_height) = stored;
            info.invalid_derivation = true;
            info.luma = -1;
            return Ok(info);
        }
        None if &kind == b"grid" => -1,
        Some(b"av01") if &kind == b"grid" && matches!(err, Failure::Truncated) => 8,
        _ => return Err(err),
    };
    let (stored, display, _) = index.directory_geometry(id)?;
    let mut info = Info::unfinished_grid(id, display, id == index.primary_id());
    (info.ispe_width, info.ispe_height) = stored;
    info.mask = !rgb;
    info.composite = true;
    info.coded = &kind == b"mski";
    info.alpha = index.auxiliary_images(id).next().is_some();
    info.preferred = if rgb { (1, 3) } else { (2, 0) };
    info.luma = bits;
    info.chroma = if rgb { bits } else { -1 };
    Ok(info)
}

use crate::decode::{Output, Plane};
use heif_core::{GridTransform, ItemError, Orientation, uncompressed::RasterTransform};
use std::collections::BTreeSet;
type Size = (u32, u32);
const LIMIT: Error = crate::error(2, 1000, c"Derived image budget exceeded");
const PROPERTY: Error = crate::error(2, 2007, c"Invalid transformative property");
const MISSING: Error = crate::error(2, 119, c"Missing grid image");
const INVALID: Error = crate::error(2, 0, c"Invalid derived image");
const SIZE: Error = crate::error(2, 129, c"Inconsistent image dimensions");
fn map(e: ItemError) -> Error {
    match e {
        ItemError::Limit => LIMIT,
        _ => Failure::from(e).into(),
    }
}
fn children<'i>(index: &'i ImageIndex<'_>, id: u32) -> impl Iterator<Item = u32> + 'i {
    index
        .references()
        .filter(move |r| r.from == id && &r.kind == b"dimg")
        .map(|r| r.to)
}

// Count placements, not distinct IDs. Walk the graph before allocating any
// canvas. An active-path set permits a tile to occur twice but forbids cycles.
fn check(
    h: &Handle,
    index: &ImageIndex<'_>,
    root: u32,
    o: &Settings,
    tiles: u64,
) -> Result<(), Error> {
    let limits = h.limits().snapshot();
    let restricted = limits.max_items != 0;
    let mut calls = if restricted {
        u64::from(limits.max_items) * 2
    } else {
        u64::MAX
    }
    .min(1 << 20);
    let mut pixels = if restricted && limits.max_image_size_pixels != 0 {
        limits.max_image_size_pixels / tiles
    } else {
        u64::MAX
    };
    let mut path = BTreeSet::new();
    let mut stack = vec![(root, 0usize, 0usize, false)];
    while let Some((id, mut transforms, mut levels, exit)) = stack.pop() {
        if exit {
            path.remove(&id);
            continue;
        }
        if !path.insert(id) {
            return Err(INVALID);
        }
        let kind = index.item(id).ok_or(MISSING)?.kind;
        let ((w, ht), _, _) = index.directory_geometry(id).map_err(map)?;
        h.limits().check_pixels(w, ht)?;
        calls = calls.checked_sub(1).ok_or(LIMIT)?;
        pixels = pixels
            .checked_sub(u64::from(w) * u64::from(ht))
            .ok_or(LIMIT)?;
        let props = index.associated_properties(id).map_err(|_| PROPERTY)?;
        for p in [b"clap", b"irot", b"imir"] {
            let count = props.iter().filter(|v| &v.kind == p).count();
            if count > 1 {
                return Err(PROPERTY);
            }
            transforms += count;
        }
        levels += usize::from(&kind == b"iovl");
        if restricted && (levels > 3 || (!o.ignore_transformations && transforms > 32)) {
            return Err(LIMIT);
        }
        stack.push((id, 0, 0, true));
        if index.auxiliary_images(id).next().is_some() {
            if let Some(alpha) = index.alpha_image_id(id).map_err(map)? {
                stack.push((alpha, transforms, levels, false));
            }
        }
        if matches!(&kind, b"grid" | b"iovl" | b"iden") {
            for child in children(index, id) {
                stack.push((child, transforms, levels, false));
            }
        } else if children(index, id).next().is_some() {
            return Err(INVALID);
        }
    }
    Ok(())
}

struct Raster {
    size: Size,
    bits: i32,
    alpha_bits: i32,
    // Full-resolution planar Y or RGB, optionally followed by coverage.
    planes: Vec<Vec<u8>>,
}

fn allocate(n: usize) -> Result<Vec<u8>, Error> {
    let mut v = Vec::new();
    v.try_reserve_exact(n).map_err(|_| LIMIT)?;
    v.resize(n, 0);
    Ok(v)
}

impl Raster {
    fn len((w, h): Size, bits: i32) -> Result<usize, Error> {
        if w == 0 || h == 0 || !(1..=16).contains(&bits) {
            return Err(crate::UNSUPPORTED);
        }
        (w as usize)
            .checked_mul(h as usize)
            .and_then(|n| n.checked_mul(if bits > 8 { 2 } else { 1 }))
            .filter(|&n| n <= 512 << 20)
            .ok_or(LIMIT)
    }
    fn blank(size: Size, bits: i32, count: usize) -> Result<Self, Error> {
        Self::blank_depths(size, bits, count, bits)
    }
    fn blank_depths(size: Size, bits: i32, count: usize, alpha_bits: i32) -> Result<Self, Error> {
        let n = Self::len(size, bits)?;
        let a = Self::len(size, alpha_bits)?;
        let planes = (0..count)
            .map(|i| {
                allocate(if count % 2 == 0 && i + 1 == count {
                    a
                } else {
                    n
                })
            })
            .collect::<Result<_, _>>()?;
        Ok(Self {
            size,
            bits,
            alpha_bits,
            planes,
        })
    }
    fn from_image(image: Image) -> Result<Self, Error> {
        image
            .check_conversion_layout()
            .map_err(|_| crate::UNSUPPORTED)?;
        let channels: &[i32] = match image.colorspace {
            1 => &[3, 4, 5],
            2 => &[0],
            _ => return Err(crate::UNSUPPORTED),
        };
        let size = (image.width, image.height);
        let bits = image.plane(channels[0]).ok_or(INVALID)?.2;
        let mut raster = Self::blank(size, bits, 0)?;
        for &channel in channels
            .iter()
            .chain([6].iter().filter(|_| image.plane(6).is_some()))
        {
            let (bytes, stride, depth, w, h) = image.plane(channel).ok_or(INVALID)?;
            if (w, h) != size || !image.unsigned_channel(channel) || (channel != 6 && depth != bits)
            {
                return Err(crate::UNSUPPORTED);
            }
            if channel == 6 {
                raster.alpha_bits = depth;
            }
            let mut p = allocate(Self::len(size, depth)?)?;
            let width = p.len() / h as usize;
            if stride < width || bytes.len() / stride < h as usize - 1 {
                return Err(INVALID);
            }
            for (y, row) in p.chunks_exact_mut(width).enumerate() {
                row.copy_from_slice(bytes[y * stride..].get(..width).ok_or(INVALID)?);
            }
            raster.planes.push(p);
        }
        Ok(raster)
    }
    fn rgb(&self) -> bool {
        self.planes.len() >= 3
    }
    fn alpha(&self) -> bool {
        self.planes.len() % 2 == 0
    }
    fn depth(&self, c: usize) -> i32 {
        if self.alpha() && c + 1 == self.planes.len() {
            self.alpha_bits
        } else {
            self.bits
        }
    }
    fn pixel(&self, c: usize, i: usize) -> u32 {
        let p = &self.planes[c];
        if self.depth(c) > 8 {
            u16::from_ne_bytes([p[2 * i], p[2 * i + 1]]).into()
        } else {
            p[i].into()
        }
    }
    fn put(&mut self, c: usize, i: usize, v: u32) {
        let wide = self.depth(c) > 8;
        let p = &mut self.planes[c];
        if wide {
            p[2 * i..2 * i + 2].copy_from_slice(&(v as u16).to_ne_bytes())
        } else {
            p[i] = v as u8
        }
    }
    fn attach(&mut self, mask: &mut Self) -> Result<(), Error> {
        if mask.planes.len() != 1 || self.alpha() {
            return Err(INVALID);
        }
        if mask.size == self.size {
            self.alpha_bits = mask.bits;
            self.planes.append(&mut mask.planes);
            return Ok(());
        }
        let (w, h) = self.size;
        let (a, b) = mask.size;
        let c = self.planes.len();
        self.planes
            .push(allocate(Self::len(self.size, mask.bits)?)?);
        self.alpha_bits = mask.bits;
        for y in 0..h {
            let row = u64::from(y) * u64::from(b) / u64::from(h);
            for x in 0..w {
                let column = u64::from(x) * u64::from(a) / u64::from(w);
                self.put(
                    c,
                    (y * w + x) as usize,
                    mask.pixel(0, (row * u64::from(a) + column) as usize),
                );
            }
        }
        Ok(())
    }
    fn transform(self, tr: RasterTransform) -> Result<Self, Error> {
        if self.size != tr.source_size() {
            return Err(SIZE);
        }
        if tr.is_identity() {
            return Ok(self);
        }
        let (w, h) = tr.display_size();
        let mut out = Self::blank_depths((w, h), self.bits, self.planes.len(), self.alpha_bits)?;
        for y in 0..h {
            for x in 0..w {
                let (u, v) = tr.original(x, y);
                let i = v as usize * self.size.0 as usize + u as usize;
                for c in 0..self.planes.len() {
                    out.put(c, (y * w + x) as usize, self.pixel(c, i));
                }
            }
        }
        Ok(out)
    }
    fn paste(&mut self, tile: &Self, x: u32, y: u32) -> Result<(), Error> {
        if self.bits != tile.bits
            || self.alpha_bits != tile.alpha_bits
            || self.planes.len() != tile.planes.len()
            || x >= self.size.0
            || y >= self.size.1
        {
            return Err(SIZE);
        }
        let height = tile.size.1.min(self.size.1 - y);
        for (c, (dst, src)) in self.planes.iter_mut().zip(&tile.planes).enumerate() {
            let step = if tile.depth(c) > 8 { 2 } else { 1 };
            let width = tile.size.0.min(self.size.0 - x) as usize * step;
            for j in 0..height {
                let start = ((y + j) * self.size.0 + x) as usize * step;
                let offset = (j * tile.size.0) as usize * step;
                dst[start..start + width].copy_from_slice(&src[offset..offset + width]);
            }
        }
        Ok(())
    }
    fn promote(mut self, bits: i32) -> Result<Self, Error> {
        if self.bits == bits {
            return Ok(self);
        }
        if self.bits > bits {
            return Err(crate::UNSUPPORTED);
        }
        let mut colors = Self::blank(self.size, bits, if self.rgb() { 3 } else { 1 })?;
        let max = (1u32 << bits) - 1;
        let old = (1u32 << self.bits) - 1;
        for c in 0..colors.planes.len() {
            for i in 0..self.size.0 as usize * self.size.1 as usize {
                colors.put(c, i, self.pixel(c, i).min(old) * max / old);
            }
        }
        if self.alpha() {
            colors.planes.push(self.planes.pop().ok_or(INVALID)?);
            colors.alpha_bits = self.alpha_bits;
        }
        Ok(colors)
    }
    fn overlay(&mut self, layer: &Self, dx: i32, dy: i32) -> Result<(), Error> {
        if layer.bits != self.bits || (!self.rgb() && layer.rgb()) {
            return Err(crate::UNSUPPORTED);
        }
        let max = (1u32 << self.bits) - 1;
        let input_max = (1u32 << layer.alpha_bits) - 1;
        let (dx, dy) = (i64::from(dx), i64::from(dy));
        for y in dy.max(0)..(dy + i64::from(layer.size.1)).min(self.size.1.into()) {
            for x in dx.max(0)..(dx + i64::from(layer.size.0)).min(self.size.0.into()) {
                let i = ((y - dy) * i64::from(layer.size.0) + x - dx) as usize;
                let j = (y * i64::from(self.size.0) + x) as usize;
                let a = if layer.alpha() {
                    layer.pixel(layer.planes.len() - 1, i).min(input_max)
                } else {
                    input_max
                };
                for c in 0..if self.rgb() { 3 } else { 1 } {
                    let v = layer.pixel(if layer.rgb() { c } else { 0 }, i).min(max);
                    self.put(
                        c,
                        j,
                        (v * a + self.pixel(c, j) * (input_max - a)) / input_max,
                    );
                }
            }
        }
        Ok(())
    }
    fn finish(self, info: &Info, o: &Settings, space: i32, chroma: i32) -> Result<Image, Error> {
        // Independent unci color and Alpha items may expose a single logical
        // tile even when their storage layouts differ. Reuse the same planar
        // conversion and Alpha quantization as other RGB decoders.
        if info.unci && self.rgb() && (space == 0 || space == 1 && matches!(chroma, 12..=15)) {
            return self.converted(info, o, space, chroma);
        }
        let mut image = self.image(space, chroma)?;
        if info.unci {
            image.premultiplied = info.premultiplied;
        }
        Ok(image)
    }

    fn converted(
        &self,
        info: &Info,
        o: &Settings,
        space: i32,
        chroma: i32,
    ) -> Result<Image, Error> {
        use crate::decode::output;
        use heif_pixels::{ENCODE_COLOR, PlanarInfo, PlaneView, Planes};
        struct Rows<'a>(&'a Raster, bool);
        impl Planes for Rows<'_> {
            fn row(&self, i: usize, y: usize) -> &[u8] {
                let data = &self.0.planes[if self.1 { 3 } else { [1, 2, 0][i] }];
                let stride = data.len() / self.0.size.1 as usize;
                &data[y * stride..(y + 1) * stride]
            }
        }
        let (w, h) = self.size;
        let mut signal = info.profile.unwrap_or(ENCODE_COLOR);
        signal.matrix = 0;
        signal.full_range = true;
        let rgb = Rows(self, false);
        let alpha = Rows(self, true);
        let fmt = output::format(3, u8::try_from(self.bits).map_err(|_| INVALID)?)?;
        PlanarInfo::required_bytes(w, h, fmt).ok_or(LIMIT)?;
        let color = PlaneView::new(&rgb, w, h, signal, fmt);
        let mask = if self.alpha() {
            let fmt = output::format(0, u8::try_from(self.alpha_bits).map_err(|_| INVALID)?)?;
            PlanarInfo::required_bytes(w, h, fmt).ok_or(LIMIT)?;
            Some(PlaneView::new(&alpha, w, h, ENCODE_COLOR, fmt))
        } else {
            None
        };
        Ok(Image::new(output::render(
            color,
            mask,
            info.premultiplied,
            space,
            chroma,
            o,
            true,
        )?)?)
    }

    fn image(self, space: i32, chroma: i32) -> Result<Image, Error> {
        let rgb = match space {
            99 => self.rgb(),
            1 => true,
            2 if !self.rgb() => false,
            _ => return Err(crate::UNSUPPORTED),
        };
        let (width, height) = self.size;
        let chroma = if chroma == 99 {
            if rgb { 3 } else { 0 }
        } else {
            chroma
        };
        let planes = match (rgb, chroma) {
            (true, 10 | 11) => {
                let n = if chroma == 11 { 4 } else { 3 };
                let mut pixels = allocate(Self::len(self.size, 8)?.checked_mul(n).ok_or(LIMIT)?)?;
                for (i, p) in pixels.chunks_exact_mut(n).enumerate() {
                    for (c, v) in p.iter_mut().enumerate() {
                        let src = if c == 3 {
                            if !self.alpha() {
                                *v = 255;
                                continue;
                            }
                            self.planes.len() - 1
                        } else if self.rgb() {
                            c
                        } else {
                            0
                        };
                        let depth = self.depth(src);
                        let value = self.pixel(src, i).min((1 << depth) - 1);
                        *v = if depth < 8 {
                            (value * 255 / ((1 << depth) - 1)) as u8
                        } else {
                            (value >> (depth - 8)) as u8
                        };
                    }
                }
                vec![Plane {
                    channel: 10,
                    width,
                    height,
                    bits: (8 * n) as i32,
                    range: 8,
                    pixels,
                }]
            }
            (true, 3) | (false, 0) => {
                let mut data = self.planes;
                if rgb && data.len() < 3 {
                    data.insert(0, data[0].clone());
                    data.insert(0, data[0].clone());
                }
                data.into_iter()
                    .enumerate()
                    .map(|(i, pixels)| {
                        let alpha = i == if rgb { 3 } else { 1 };
                        let range = if alpha { self.alpha_bits } else { self.bits };
                        Plane {
                            channel: if alpha {
                                6
                            } else if rgb {
                                3 + i as i32
                            } else {
                                0
                            },
                            width,
                            height,
                            bits: if range > 8 { 16 } else { 8 },
                            range,
                            pixels,
                        }
                    })
                    .collect()
            }
            _ => return Err(crate::UNSUPPORTED),
        };
        Ok(Image::new(Output {
            nclx: None,
            colorspace: if rgb { 1 } else { 2 },
            chroma,
            planes,
            premultiplied: false,
        })?)
    }
}

struct Renderer<'a> {
    h: &'a Handle,
    o: &'a Settings,
    data: &'a [u8],
    index: ImageIndex<'a>,
}
impl Renderer<'_> {
    fn render(
        &self,
        mut id: u32,
        depth: u32,
        raw: bool,
        tile: Option<Size>,
    ) -> Result<Raster, Error> {
        if depth >= 32 {
            return Err(LIMIT);
        }
        let root = id;
        let mut chain = Vec::new();
        let kind = loop {
            let kind = self.index.item(id).ok_or(MISSING)?.kind;
            chain.push(id);
            if &kind != b"iden" {
                break kind;
            }
            let mut edges = children(&self.index, id);
            id = edges.next().ok_or(INVALID)?;
            if edges.next().is_some() {
                return Err(INVALID);
            }
            // An identity has no packet. In an idat table a zero-length
            // entry can legally point at the end of the previous payload.
            let identity = *chain.last().ok_or(INVALID)?;
            self.index
                .visit_extents(|i, _, _, _, len, _, _| {
                    if identity == i && len != 0 {
                        return Err(ItemError::Invalid("identity data"));
                    }
                    Ok(())
                })
                .map_err(map)?;
        };
        let (size, _, bits) = self.index.directory_geometry(id).map_err(map)?;
        // The outer reservation covers the root's source and destination.
        // Intermediate canvases must share its context budget. Sibling
        // placements are processed sequentially and release their charge.
        let _work = if depth != 0 {
            Some(self.h.limits().reserve_raster(
                size,
                bits,
                self.index.auxiliary_images(id).next().is_some(),
            )?)
        } else {
            None
        };
        let mut raster = match &kind {
            b"mski" => {
                let bits = bits
                    .filter(|b| matches!(b, 8 | 16))
                    .ok_or(crate::UNSUPPORTED)?
                    .into();
                let n = Raster::len(size, bits)?;
                let bytes = self.index.raw_item_data(id, n).map_err(map)?;
                if bytes.len() != n {
                    return Err(Failure::Truncated.into());
                }
                Raster {
                    size,
                    bits,
                    alpha_bits: bits,
                    planes: vec![bytes.into_owned()],
                }
            }
            b"av01" => {
                // Deferred AV1 extent failure. Return the original I/O
                // diagnostic before a decoder can see incomplete input.
                self.index.resolve(id).map_err(map)?;
                return Err(crate::UNSUPPORTED);
            }
            b"unci" => {
                let item = self.index.resolve(id).map_err(map)?;
                let coded = item.uncompressed_raster();
                let image = match tile {
                    Some((x, y)) => coded.decode_uncompressed_tile(x, y),
                    None => coded.decode_uncompressed(),
                }
                .map_err(map)?;
                let (cs, ch) =
                    crate::image::unci::format(&image.layout.components, image.layout.sampling);
                Raster::from_image(crate::image::unci::from_raw(image, cs, ch)?)?
            }
            b"j2k1" | b"jpeg" | b"avc1" | b"vvc1" => {
                let handle = self.h.related(id)?;
                // SAFETY: a null options pointer selects the configured default.
                let plugin = unsafe { crate::plugins::select(&handle, std::ptr::null()) }
                    .ok_or(crate::UNSUPPORTED)?;
                Raster::from_image(plugin.decode(&handle, self.data, self.o, 1, 3)?)?
            }
            b"iovl" => {
                let (background, layers) = self.index.overlay_placements(id).map_err(map)?;
                let mut canvas = None;
                for layer in layers {
                    let src = self.render(layer.id, depth + 1, false, None)?;
                    if canvas.is_none() {
                        let mut dst = Raster::blank(size, src.bits, 3)?;
                        for (c, value) in background.into_iter().take(3).enumerate() {
                            crate::image::fill_channel(
                                dst.planes.get_mut(c).map(Vec::as_mut_slice),
                                src.bits,
                                u64::from(value >> (16 - src.bits)),
                            )?;
                        }
                        canvas = Some(dst);
                    }
                    let dst = canvas.as_mut().ok_or(INVALID)?;
                    dst.overlay(&src.promote(dst.bits)?, layer.x, layer.y)?;
                }
                canvas.ok_or(INVALID)?
            }
            b"grid" => {
                let (rows, cols, ids) = self.index.grid_inputs(id).map_err(map)?;
                let mut canvas = None;
                let mut extent = (0, 0);
                for (i, child) in ids.into_iter().enumerate() {
                    if !self.o.strict
                        && self.index.item(child).is_some_and(|x| &x.kind == b"grid")
                        && matches!(
                            self.index.grid_inputs(child),
                            Err(ItemError::Unsupported("grid version or flags"))
                        )
                    {
                        self.o
                            .grid_warnings
                            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        continue;
                    }
                    let src = self.render(child, depth + 1, false, None)?;
                    if canvas.is_none() {
                        extent = src.size;
                        if size.0.div_ceil(extent.0) != cols || size.1.div_ceil(extent.1) != rows {
                            return Err(SIZE);
                        }
                        canvas = Some(Raster::blank_depths(
                            size,
                            src.bits,
                            src.planes.len(),
                            src.alpha_bits,
                        )?);
                    }
                    if src.size != extent {
                        return Err(SIZE);
                    }
                    canvas.as_mut().ok_or(INVALID)?.paste(
                        &src,
                        i as u32 % cols * extent.0,
                        i as u32 / cols * extent.1,
                    )?;
                }
                canvas.ok_or(INVALID)?
            }
            _ => return Err(crate::UNSUPPORTED),
        };
        for node in chain.into_iter().rev() {
            if tile.is_none() && raster.size != self.index.directory_geometry(node).map_err(map)?.0
            {
                return Err(SIZE);
            }
            if self.index.auxiliary_images(node).next().is_some() {
                if let Some(alpha) = self.index.alpha_image_id(node).map_err(map)? {
                    raster.attach(&mut self.render(alpha, depth + 1, true, tile)?)?;
                }
            }
            if !(self.o.ignore_transformations || raw && node == root) {
                raster = raster.transform(self.index.raster_transform(node).map_err(map)?)?;
            }
        }
        Ok(raster)
    }
}

pub(super) fn decode(
    h: &Handle,
    data: &[u8],
    o: &Settings,
    space: i32,
    chroma: i32,
) -> Result<Image, Error> {
    let index = ImageIndex::parse_for_libheif(data).map_err(map)?;
    check(h, &index, h.info.id, o, 1)?;
    Renderer { h, o, data, index }
        .render(h.info.id, 0, false, None)?
        .finish(&h.info, o, space, chroma)
}

#[allow(clippy::too_many_arguments)]
pub(super) fn tile(
    h: &Handle,
    o: &Settings,
    space: i32,
    chroma: i32,
    tile: Option<u32>,
    xy: Size,
    layout: crate::relations::Tiling,
    ops: &[Orientation],
) -> Result<Image, Error> {
    let data = h.decode_data()?;
    let index = ImageIndex::parse_for_libheif(&data).map_err(map)?;
    let id = tile.unwrap_or(h.info.id);
    let count = u64::from(layout.num_columns) * u64::from(layout.num_rows);
    check(h, &index, id, o, count)?;
    let mut shape = h.info.clone();
    shape.width = layout.tile_width;
    shape.height = layout.tile_height;
    shape.ispe_width = shape.width;
    shape.ispe_height = shape.height;
    let reservation = h.limits().reserve_decode(&shape, chroma, &data)?;
    let renderer = Renderer {
        h,
        o,
        data: &data,
        index,
    };
    let raster = renderer.render(
        id,
        0,
        tile.is_none(),
        (tile.is_none() && count > 1).then_some(xy),
    )?;
    let ops: Vec<_> = ops
        .iter()
        .map(|op| match *op {
            Orientation::Rotate(r) => GridTransform::Rotate(r),
            Orientation::Mirror(m) => GridTransform::Mirror(m),
        })
        .collect();
    let tr = RasterTransform::new(raster.size, &ops).map_err(map)?;
    let mut image = raster.transform(tr)?.finish(&h.info, o, space, chroma)?;
    image._reservation = Some(reservation.into_image());
    image.warnings.extend(crate::warnings::collect(h, o)?);
    image.set_profiles(h)?;
    Ok(image)
}

#[cfg(test)]
mod tests;
