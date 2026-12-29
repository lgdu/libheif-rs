// SPDX-License-Identifier: LGPL-3.0-or-later
//! Optional standalone HEIC decoder for profiles unavailable through
//! WebCodecs. Build with benchmarks/sequence/build-web-software.sh.
use de265_core::{
    Frame,
    bitstream::BitReader,
    nal::{InputTag, NalParser},
    params::{Chroma, SpsPrefix},
    video::Decoder,
};
use heif_core::{
    FileType, HevcEntry, ImageIndex, ItemError as Error, Nclx, PrimaryItem, scan_nal_units,
    uncompressed::RasterTransform,
};
use heif_pixels::{ENCODE_COLOR, Format, PlanarInfo, PlaneView, Planes};
use std::cell::RefCell;

#[path = "software/color.rs"]
mod color;
#[path = "software/edits.rs"]
mod edits;
#[path = "software/movie.rs"]
mod movie;
#[allow(dead_code)]
mod plan;

type Result<T> = std::result::Result<T, Error>;
type Size = (u32, u32);
const MAX_PIXELS: usize = 64 << 20;
const BAD: Error = Error::Invalid("HEVC picture");

#[derive(Clone, Copy, Default)]
struct Options {
    srgb: bool,
    max_output: usize,
}

impl Options {
    fn check_size(self, size: Size) -> Result<()> {
        if area(size)? > self.max_output / 4 {
            return Err(Error::Limit);
        }
        Ok(())
    }
}

fn area((w, h): Size) -> Result<usize> {
    (w as usize)
        .checked_mul(h as usize)
        .filter(|v| *v > 0 && *v <= MAX_PIXELS)
        .ok_or(Error::Limit)
}
fn empty(n: usize) -> Result<Vec<u8>> {
    let mut v = Vec::new();
    v.try_reserve_exact(n).map_err(|_| Error::Limit)?;
    v.resize(n, 0);
    Ok(v)
}

struct Picture(Frame);
impl Planes for Picture {
    fn row(&self, c: usize, row: usize) -> &[u8] {
        let (w, _) = self.0.plane_dimensions(c).unwrap();
        let stride = w * usize::from(self.0.format.luma_depth.div_ceil(8));
        &self.0.plane(c).unwrap()[stride * row..stride * (row + 1)]
    }
}

fn push_nal(
    parser: &mut NalParser,
    decoder: &mut Decoder,
    size: Size,
    nal: &[u8],
    tag: InputTag,
) -> Result<()> {
    parser.push_nal(nal, tag).map_err(|_| BAD)?;
    let unit = parser.pop().ok_or(BAD)?;
    let header = unit.header().map_err(|_| BAD)?;
    // Do not rely on ispe to bound the decoder's coded picture buffers.
    // Check in-band parameter sets as well as the initial hvcC.
    if header.unit_type == 33 && header.layer_id == 0 {
        let sps = SpsPrefix::read(&mut BitReader::new(unit.rbsp())).map_err(|_| BAD)?;
        area((sps.coded_width, sps.coded_height))?;
        if (sps.width, sps.height) != size {
            return Err(Error::Invalid("HEVC parameter dimensions"));
        }
    }
    decoder.push(&unit).map_err(|_| BAD)?;
    Ok(())
}

fn decode(item: &PrimaryItem<'_>) -> Result<Picture> {
    if &item.kind != b"hvc1" {
        return Err(Error::Unsupported("HEVC still codec"));
    }
    let entry = HevcEntry::parse(item.hevc_config.ok_or(Error::Missing("hvcC"))?)?;
    if !entry.is_irap(&item.data)? {
        return Err(BAD);
    }
    let mut decoder = Decoder::default();
    let mut parser = NalParser::default();
    let mut picture = None;
    let mut push = |nal: &[u8]| {
        push_nal(
            &mut parser,
            &mut decoder,
            (item.width, item.height),
            nal,
            InputTag::default(),
        )?;
        if let Some(frame) = decoder.pop() {
            if picture.replace(frame).is_some() {
                return Err(BAD);
            }
        }
        Ok(())
    };
    for &nal in entry.config_nals() {
        push(nal)?;
    }
    scan_nal_units(&item.data, entry.nal_length_size, push)?;
    decoder.flush().map_err(|_| BAD)?;
    let output = picture.or_else(|| decoder.pop()).ok_or(BAD)?;
    if output.faulty || decoder.pop().is_some() {
        return Err(BAD);
    }
    let frame = output.frame;
    if (frame.width, frame.height) != (item.width as usize, item.height as usize) {
        return Err(Error::Invalid("HEVC visible dimensions"));
    }
    Ok(Picture(frame))
}

struct Budget {
    pixels: usize,
    calls: u32,
}

struct Raster {
    size: Size,
    data: Vec<u8>,
    step: usize,
    color: Option<Nclx>,
}

impl Raster {
    fn display(self, t: RasterTransform) -> Result<Self> {
        if t.source_size() != self.size {
            return Err(BAD);
        }
        if t.is_identity() {
            return Ok(self);
        }
        let size = t.display_size();
        let step = self.step;
        let mut data = empty(area(size)? * step)?;
        for y in 0..size.1 {
            for x in 0..size.0 {
                let (u, v) = t.original(x, y);
                if !(0..i64::from(self.size.0)).contains(&u)
                    || !(0..i64::from(self.size.1)).contains(&v)
                {
                    return Err(BAD);
                }
                let i = (v as usize * self.size.0 as usize + u as usize) * step;
                let j = (y * size.0 + x) as usize * step;
                data[j..j + step].copy_from_slice(&self.data[i..i + step]);
            }
        }
        Ok(Self {
            size,
            data,
            step,
            color: self.color,
        })
    }

    fn coded(
        item: &PrimaryItem<'_>,
        alpha: bool,
        parent: Option<Nclx>,
        remaining: &mut usize,
    ) -> Result<Self> {
        let size = (item.width, item.height);
        let n = area(size)?;
        *remaining = remaining.checked_sub(n).ok_or(Error::Limit)?;
        Self::render(decode(item)?, size, alpha, parent.or(item.color))
    }

    fn render(picture: Picture, size: Size, alpha: bool, container: Option<Nclx>) -> Result<Self> {
        let f = &picture.0;
        let depth = f.format.luma_depth;
        use Format::*;
        let formats = match f.format.chroma {
            Chroma::Mono => [I400, I400p10, I400p12],
            Chroma::Yuv420 => [I420, I420p10, I420p12],
            Chroma::Yuv422 => [I422, I422p10, I422p12],
            Chroma::Yuv444 => [I444, I444p10, I444p12],
        };
        let format = match depth {
            8 => formats[0],
            10 => formats[1],
            12 => formats[2],
            _ => return Err(Error::Unsupported("HEVC precision")),
        };
        if (format.plane_count() > 1 && depth != f.format.chroma_depth)
            || PlanarInfo::required_bytes(size.0, size.1, format) != Some(f.data.len())
        {
            return Err(Error::Unsupported("HEVC planar layout"));
        }
        if alpha {
            let data = f
                .plane(0)
                .ok_or(BAD)?
                .chunks_exact(format.bytes_per_sample())
                .map(|v| {
                    let code = u16::from_le_bytes([v[0], v.get(1).copied().unwrap_or(0)]);
                    (code >> (depth - 8)) as u8
                })
                .collect();
            return Ok(Self {
                size,
                data,
                step: 1,
                color: None,
            });
        }
        let signal = f.colour.map(|c| Nclx {
            primaries: c.colour_primaries.into(),
            transfer: c.transfer_characteristics.into(),
            matrix: c.matrix_coefficients.into(),
            full_range: c.full_range,
        });
        let view = PlaneView::new(
            &picture,
            size.0,
            size.1,
            signal.unwrap_or(ENCODE_COLOR),
            format,
        )
        .with_container_color(container);
        let data = view
            .to_rgba8(None, false)
            .map_err(|_| Error::Unsupported("HEVC color"))?
            .rgba;
        Ok(Self {
            size,
            data,
            step: 4,
            color: if signal.is_some()
                || container.is_some_and(|c| {
                    (c.primaries, c.transfer, c.matrix, c.full_range) != (2, 2, 2, true)
                }) {
                Some(view.source_color())
            } else {
                None
            },
        })
    }

    fn overlay(&mut self, layer: &Self, dx: i32, dy: i32) {
        let (x, y) = (i64::from(dx), i64::from(dy));
        for row in y.max(0)..(y + i64::from(layer.size.1)).min(self.size.1.into()) {
            for col in x.max(0)..(x + i64::from(layer.size.0)).min(self.size.0.into()) {
                let i = ((row - y) * i64::from(layer.size.0) + col - x) as usize * 4;
                let j = (row * i64::from(self.size.0) + col) as usize * 4;
                let alpha = u16::from(layer.data[i + 3]);
                for c in 0..3 {
                    let src = u16::from(layer.data[i + c]);
                    let dst = u16::from(self.data[j + c]);
                    self.data[j + c] = ((src * alpha + dst * (255 - alpha)) / 255) as u8;
                }
            }
        }
    }
    fn image(
        index: &ImageIndex<'_>,
        id: u32,
        alpha: bool,
        budget: &mut Budget,
        depth: u32,
    ) -> Result<Self> {
        if depth >= 16 {
            return Err(Error::Limit);
        }
        budget.calls = budget.calls.checked_sub(1).ok_or(Error::Limit)?;

        let kind = index.item(id).ok_or(BAD)?.kind;
        let transform = index.raster_transform(id)?;
        let raw = if &kind == b"iden" {
            let mut child = index
                .references()
                .filter(|e| e.from == id && &e.kind == b"dimg");
            let next = child.next().ok_or(BAD)?.to;
            if child.next().is_some() {
                return Err(BAD);
            }
            index.visit_extents(|i, _, _, _, len, _, _| {
                if i == id && len != 0 {
                    return Err(BAD);
                }
                Ok(())
            })?;
            Self::image(index, next, alpha, budget, depth + 1)?
        } else if &kind == b"iovl" && !alpha {
            let (background, layers) = index.overlay_placements(id)?;
            let size = transform.source_size();
            let n = area(size)?;
            budget.pixels = budget.pixels.checked_sub(n).ok_or(Error::Limit)?;
            let mut data = empty(n * 4)?;
            let [r, g, b, _] = background.map(|v| (v >> 8) as u8);
            for pixel in data.chunks_exact_mut(4) {
                pixel.copy_from_slice(&[r, g, b, 255]);
            }
            let mut canvas = Self {
                size,
                data,
                step: 4,
                color: None,
            };
            for layer in layers {
                let child = Self::image(index, layer.id, false, budget, depth + 1)?;
                canvas.overlay(&child, layer.x, layer.y);
            }
            canvas
        } else if &kind == b"grid" {
            let grid = index.selected_grid(id)?;
            let size = (grid.width, grid.height);
            let (tw, th) = grid.tile_dimensions()?;
            let count = u32::try_from(grid.tiles.len()).map_err(|_| Error::Limit)?;
            budget.calls = budget.calls.checked_sub(count).ok_or(Error::Limit)?;
            let step = if alpha { 1 } else { 4 };
            let mut data = empty(area(size)? * step)?;
            let mut color = None;
            for (i, tile) in grid.tiles.iter().enumerate() {
                let part = Self::coded(tile, alpha, grid.color, &mut budget.pixels)?
                    .display(index.raster_transform(tile.id)?)?;
                if i == 0 {
                    color = part.color;
                } else if part.color != color {
                    color = None;
                }
                if part.size != (tw, th) {
                    return Err(BAD);
                }
                let x = (i as u32 % grid.columns)
                    .checked_mul(tw)
                    .ok_or(Error::Limit)?;
                let y = (i as u32 / grid.columns)
                    .checked_mul(th)
                    .ok_or(Error::Limit)?;
                if x >= grid.width || y >= grid.height {
                    return Err(BAD);
                }
                let count = (grid.width - x).min(tw) as usize * step;
                for j in 0..(grid.height - y).min(th) {
                    let a = (j * tw) as usize * step;
                    let b = ((y + j) * grid.width + x) as usize * step;
                    data[b..b + count].copy_from_slice(&part.data[a..a + count]);
                }
            }
            Self {
                size,
                data,
                step,
                color,
            }
        } else {
            Self::coded(&index.resolve(id)?, alpha, None, &mut budget.pixels)?
        };
        let mut base = raw.display(transform)?;
        if let Some(a) = index.alpha_image_id(id)?.filter(|_| !alpha) {
            let mask = Self::image(index, a, true, budget, depth + 1)?;
            if base.size != mask.size {
                return Err(Error::Unsupported("alpha dimensions"));
            }
            for (p, a) in base.data.chunks_exact_mut(4).zip(mask.data) {
                p[3] = a;
            }
        }
        Ok(base)
    }

    fn primary(input: &[u8], options: Options) -> Result<Self> {
        let ty = FileType::parse(input).map_err(|_| Error::Invalid("file type"))?;
        if !std::iter::once(ty.major_brand)
            .chain(ty.compatible_brands())
            .any(|b| matches!(&b, b"heic" | b"heix" | b"mif1"))
        {
            return Err(Error::Unsupported("HEIC brand"));
        }
        let index = ImageIndex::parse(input)?;
        let mut budget = Budget {
            pixels: MAX_PIXELS * 3,
            calls: 4096,
        };
        let id = index.primary_id();
        options.check_size(index.raster_transform(id)?.display_size())?;
        if options.srgb && index.references().any(|edge| &edge.kind == b"prem") {
            return Err(Error::Unsupported("managed premultiplied HEVC"));
        }
        let mut frame = Self::image(&index, id, false, &mut budget, 0)?;
        if options.srgb {
            let props = index.associated_properties(id)?;
            let profile = color::profile(props.into_iter().map(Ok))?;
            color::convert(&mut frame.data, profile, frame.color)?;
        }
        Ok(frame)
    }
}

#[derive(Default)]
struct State {
    input: Vec<u8>,
    output: Vec<u8>,
    size: Size,
    timestamp: i64,
    duration: u64,
    movie: Option<movie::Movie>,
}
impl State {
    fn fail(&mut self, e: Error) -> u32 {
        self.movie = None;
        self.output = e.to_string().into_bytes();
        match e {
            Error::Unsupported(_) => 2,
            Error::Limit => 3,
            _ => 1,
        }
    }
    fn present(&mut self, frame: Raster) -> u32 {
        self.output = frame.data;
        self.size = frame.size;
        0
    }
}
thread_local! {static STATE:RefCell<State>=RefCell::default();}

// One new instance per input. JS never passes a pointer back to Rust.
#[unsafe(no_mangle)]
pub extern "C" fn heif_input(size: usize) -> *mut u8 {
    STATE.with_borrow_mut(|s| {
        if !(1..=256 << 20).contains(&size) || !s.input.is_empty() {
            return std::ptr::null_mut();
        }
        let Ok(data) = empty(size) else {
            return std::ptr::null_mut();
        };
        s.input = data;
        s.input.as_mut_ptr()
    })
}

/// Append a fragment before parsing. Each returned span is filled by JS
/// immediately. No pointer into the previous allocation survives a growth.
#[unsafe(no_mangle)]
pub extern "C" fn heif_append_input(size: usize) -> *mut u8 {
    STATE.with_borrow_mut(|s| {
        let start = s.input.len();
        if size == 0
            || size > plan::MAX_INPUT.saturating_sub(start)
            || !s.output.is_empty()
            || s.movie.is_some()
            || (s.input.try_reserve(size).is_err() && s.input.try_reserve_exact(size).is_err())
        {
            return std::ptr::null_mut();
        }
        s.input.resize(start + size, 0);
        s.input[start..].as_mut_ptr()
    })
}
#[unsafe(no_mangle)]
pub extern "C" fn heif_decode_still(srgb: bool, max_output: usize) -> u32 {
    STATE.with_borrow_mut(|s| {
        if !s.output.is_empty() || s.movie.is_some() {
            return 1;
        }
        match Raster::primary(&s.input, Options { srgb, max_output }) {
            Ok(r) => s.present(r),
            Err(e) => s.fail(e),
        }
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn heif_movie_tracks() -> u32 {
    STATE.with_borrow_mut(|s| {
        if !s.output.is_empty() || s.movie.is_some() {
            return 1;
        }
        match movie::tracks(&s.input) {
            Ok(data) => {
                s.output = data;
                0
            }
            Err(e) => s.fail(e),
        }
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn heif_movie_track_id() -> u32 {
    STATE.with_borrow(|s| s.movie.as_ref().map_or(0, |movie| movie.id))
}

#[unsafe(no_mangle)]
pub extern "C" fn heif_begin_movie(
    srgb: bool,
    max_output: usize,
    id: u32,
    max_frames: usize,
    max_total: u64,
) -> u32 {
    heif_begin_movie_passes(srgb, max_output, id, max_frames, max_total, 1)
}

#[unsafe(no_mangle)]
pub extern "C" fn heif_begin_movie_passes(
    srgb: bool,
    max_output: usize,
    id: u32,
    max_frames: usize,
    max_total: u64,
    max_passes: u32,
) -> u32 {
    STATE.with_borrow_mut(|s| {
        if !s.output.is_empty() || s.movie.is_some() {
            return 1;
        }
        match movie::Movie::open(
            &s.input,
            Options { srgb, max_output },
            id,
            max_frames,
            max_total,
            max_passes,
        ) {
            Ok(movie) => {
                s.movie = Some(movie);
                0
            }
            Err(e) => s.fail(e),
        }
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn heif_next_frame() -> u32 {
    STATE.with_borrow_mut(|s| {
        let Some(movie) = &mut s.movie else {
            return 1;
        };
        s.output = Vec::new();
        match movie.next(&s.input) {
            Ok(Some((frame, timestamp, duration))) => {
                s.timestamp = timestamp;
                s.duration = duration;
                s.present(frame)
            }
            Ok(None) => {
                s.movie = None;
                4
            }
            Err(e) => s.fail(e),
        }
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn heif_timestamp() -> i64 {
    STATE.with_borrow(|s| s.timestamp)
}
#[unsafe(no_mangle)]
pub extern "C" fn heif_duration() -> u64 {
    STATE.with_borrow(|s| s.duration)
}
#[unsafe(no_mangle)]
pub extern "C" fn heif_result() -> *const u8 {
    STATE.with_borrow(|s| s.output.as_ptr())
}
#[unsafe(no_mangle)]
pub extern "C" fn heif_result_size() -> usize {
    STATE.with_borrow(|s| s.output.len())
}
#[unsafe(no_mangle)]
pub extern "C" fn heif_width() -> u32 {
    STATE.with_borrow(|s| s.size.0)
}
#[unsafe(no_mangle)]
pub extern "C" fn heif_height() -> u32 {
    STATE.with_borrow(|s| s.size.1)
}
