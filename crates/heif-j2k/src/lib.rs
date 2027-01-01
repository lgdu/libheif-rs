// SPDX-License-Identifier: LGPL-3.0-or-later
//! Unsigned monochrome and YCbCr JPEG 2000 / HTJ2K images and tracks.
//! Indexed RGB and RGBA stills use one index plane and an explicit full-range identity tag.
//! The container, marker checks and encoder policies are in Rust.
//! Native codecs only see a single, bounded codestream or planar buffer.
mod grid;
pub use grid::{GridComponents, decode_resolution, decode_resolution_layers};
mod layers;
pub use heif_core::jpeg2000::{ComponentRect, ReferenceGrid};
mod native;
mod parameters;
pub use native::{
    DecodeLimits, IndexPolicy, IndexedImage, decode_indexed_with_backend,
    decode_indexed_with_policy, decode_native_with_backend, decode_planar_with_limits,
    encode_native,
};
pub use parameters::J2kParameters;

pub use heif_core::{
    DecoderBackend, DecoderInfo, Jpeg2000Track, SequencePlays, jpeg2000::Codestream,
};
use heif_core::{
    ItemError, Nclx, PrimaryItem, SequenceConfig, SequenceWriter, SingleImage, jpeg2000,
};
use heif_pixels::{ENCODE_COLOR, PlanarInfo};
pub use heif_pixels::{EncodeMode, Format, PlanarImage};
use std::ffi::{CStr, CString, c_char, c_int};

#[derive(Debug)]
pub enum Error {
    Container(ItemError),
    Pixels(heif_pixels::PixelError),
    BackendUnavailable(DecoderBackend),
    Decode(DecoderBackend),
    /// The independent OpenJPEG check could not confirm the FFmpeg reconstruction.
    UnverifiedReconstruction,
    Encode,
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Container(e) => e.fmt(f),
            Self::Pixels(e) => e.fmt(f),
            Self::BackendUnavailable(b) => write!(f, "{b:?} unavailable for JPEG 2000"),
            Self::Decode(b) => write!(f, "{b:?} failed to decode JPEG 2000"),
            Self::UnverifiedReconstruction => f.write_str("unverified FFmpeg HTJ2K reconstruction"),
            Self::Encode => f.write_str("JPEG 2000 encoding failed"),
        }
    }
}
impl std::error::Error for Error {}
impl From<ItemError> for Error {
    fn from(e: ItemError) -> Self {
        Self::Container(e)
    }
}
type Result<T> = std::result::Result<T, Error>;

#[repr(C)]
struct Layout {
    w: u32,
    h: u32,
    depth: u32,
    planes: u32,
    dx: u32,
    dy: u32,
    signed_index: u32,
    ox: u32,
    oy: u32,
    tx: u32,
    ty: u32,
    discard: u32,
    layers: u32,
}
impl Layout {
    fn new(w: u32, h: u32, format: Format) -> Result<Self> {
        if w == 0 || h == 0 || w.max(h) > 1 << 20 || u64::from(w) * u64::from(h) > 64 << 20 {
            return Err(ItemError::Limit.into());
        }
        Ok(Self {
            w,
            h,
            depth: format.bit_depth().into(),
            signed_index: 0,
            ox: 0,
            oy: 0,
            tx: 0,
            ty: 0,
            discard: 0,
            layers: 0,
            planes: format.plane_count() as u32,
            dx: format.chroma_divisor() as u32,
            dy: format.chroma_divisor_y() as u32,
        })
    }
}
#[repr(C)]
struct Options {
    ht: u32,
    lossless: u32,
    quality: u32,
    levels: u32,
    progression: u32,
    tw: u32,
    th: u32,
    bw: u32,
    bh: u32,
    tlm: u32,
    parts: u32,
    comment: *const c_char,
}
unsafe extern "C" {
    fn heif_rs_j2k_version(ff: c_int) -> *const c_char;
    fn heif_rs_j2k_encode(
        layout: &Layout,
        options: &Options,
        src: *const u8,
        len: usize,
        dst: *mut u8,
        capacity: usize,
    ) -> usize;
    fn heif_rs_j2k_decode(
        layout: &Layout,
        src: *const u8,
        len: usize,
        dst: *mut u8,
        size: usize,
        ff: c_int,
        ht: c_int,
        reversible: c_int,
    ) -> c_int;
}

pub fn decoder_info(request: DecoderBackend) -> Result<DecoderInfo> {
    use DecoderBackend::*;
    let (backend, implementation) = match request {
        Auto | OpenJpeg => (OpenJpeg, "openjpeg"),
        Ffmpeg => (Ffmpeg, "jpeg2000"),
        _ => return Err(Error::BackendUnavailable(request)),
    };
    // SAFETY: the adapter returns a static version string or null.
    let ptr = unsafe { heif_rs_j2k_version((backend == Ffmpeg).into()) };
    if ptr.is_null() {
        return Err(Error::BackendUnavailable(request));
    }
    // SAFETY: the non-null version above is permanently NUL-terminated.
    let version = unsafe { CStr::from_ptr(ptr) }
        .to_str()
        .map_err(|_| ItemError::Invalid("codec version"))?;
    Ok(DecoderInfo {
        backend,
        implementation,
        version,
    })
}

pub fn available_decoders() -> impl Iterator<Item = DecoderInfo> {
    [DecoderBackend::OpenJpeg, DecoderBackend::Ffmpeg]
        .into_iter()
        .filter_map(|d| decoder_info(d).ok())
}

/// Read a single Part 1 or HT packet without a JP2 file wrapper.
/// Explicit FFmpeg on reversible HT also checks the pixels with OpenJPEG.
/// A disagreement returns an error. Auto decodes once with OpenJPEG.
/// Planar buffers imply a zero local chroma phase. Use [decode_resolution]
/// for HEIF items with components that start between sampling boundaries.
pub fn decode_packet(
    header: &[u8],
    packet: &[u8],
    size: (u32, u32),
    color: Option<Nclx>,
    backend: DecoderBackend,
) -> Result<PlanarImage> {
    let (info, palette) = checked_packet(
        header,
        packet,
        size,
        color,
        backend,
        DecodeLimits::default(),
    )?;
    planar(info, packet, color, palette.as_ref(), backend)
}

fn checked_packet(
    header: &[u8],
    packet: &[u8],
    size: (u32, u32),
    color: Option<Nclx>,
    backend: DecoderBackend,
    limits: DecodeLimits,
) -> Result<(Codestream, Option<jpeg2000::RgbPalette>)> {
    limits.check(packet, backend)?;
    let (info, palette) = Codestream::parse_still(packet, header, color)?;
    if size != (info.width, info.height) {
        return Err(ItemError::Invalid("JPEG 2000 dimensions").into());
    }
    if info.chroma != 0 && color.is_some_and(|c| c.matrix == 0) {
        return Err(ItemError::Unsupported("JPEG 2000 RGB").into());
    }
    Ok((info, palette))
}

fn planar(
    info: Codestream,
    packet: &[u8],
    color: Option<Nclx>,
    palette: Option<&jpeg2000::RgbPalette>,
    backend: DecoderBackend,
) -> Result<PlanarImage> {
    if palette.is_some_and(|p| {
        p.rgb_columns()
            .iter()
            .any(|c| c.signed || c.depth != p.depth())
    }) {
        return Err(ItemError::Unsupported("use native planes for mixed or signed palette").into());
    }
    if palette.is_some_and(|p| p.alpha_depth().is_some()) {
        return Err(
            ItemError::Unsupported("use decode_indexed_with_backend for palette opacity").into(),
        );
    }
    let format = grid::planar_format(
        if palette.is_some() { 3 } else { info.chroma },
        palette.map_or(info.depth, |p| p.depth()),
    )?;
    let layout = Layout::new(info.width, info.height, format)?;
    let len =
        PlanarInfo::required_bytes(info.width, info.height, format).ok_or(ItemError::Limit)?;
    let bytes = if let Some(palette) = palette {
        // Identity matrix means the planar API stores G, B, R in order.
        let mut bytes = heif_pixels::reserve_pixels(len).map_err(Error::Pixels)?;
        bytes.resize(len, 0);
        let (g, br) = bytes.split_at_mut(len / 3);
        let (b, r) = br.split_at_mut(len / 3);
        native::expand_palette(
            info,
            packet,
            palette,
            backend,
            [r, g, b],
            None,
            IndexPolicy::Strict,
        )?;
        bytes
    } else {
        decode_bytes(info, packet, layout, len, backend)?
    };
    Ok(PlanarImage {
        width: info.width,
        height: info.height,
        format,
        source_color: color.unwrap_or(ENCODE_COLOR),
        bytes,
    })
}

fn decode_bytes(
    info: Codestream,
    packet: &[u8],
    layout: Layout,
    len: usize,
    backend: DecoderBackend,
) -> Result<Vec<u8>> {
    // A dense image has no way to signal a phase. Even dimensions can
    // produce the expected byte count while chroma sample zero actually
    // belongs to the second luma column or row.
    let layout = layout.with_grid(ReferenceGrid::parse(packet)?);
    if layout.planes > 1 && (layout.ox % layout.dx != 0 || layout.oy % layout.dy != 0) {
        return Err(ItemError::Unsupported("use decode_resolution for phased chroma").into());
    }
    decode_grid_bytes(info, packet, layout, len, backend)
}

fn decode_grid_bytes(
    info: Codestream,
    packet: &[u8],
    layout: Layout,
    len: usize,
    backend: DecoderBackend,
) -> Result<Vec<u8>> {
    if layout.byte_len()? != len {
        return Err(ItemError::Unsupported("use decode_resolution for phased chroma").into());
    }
    let backend = decoder_info(backend)?.backend;
    if layout.signed_index != 0 && backend != DecoderBackend::OpenJpeg {
        return Err(ItemError::Unsupported("signed palette indices require OpenJPEG").into());
    }
    let mut bytes = heif_pixels::reserve_pixels(len).map_err(Error::Pixels)?;
    // SAFETY: packet and layout remain live. The adapter checks the decoded
    // plane geometry against layout and writes exactly len bytes on success.
    let status = unsafe {
        heif_rs_j2k_decode(
            &layout,
            packet.as_ptr(),
            packet.len(),
            bytes.as_mut_ptr(),
            len,
            (backend == DecoderBackend::Ffmpeg).into(),
            info.high_throughput.into(),
            info.reversible.into(),
        )
    };
    match status {
        1 => {
            // SAFETY: successful decode initialized all visible rows.
            unsafe { bytes.set_len(len) };
            Ok(bytes)
        }
        -2 => Err(Error::UnverifiedReconstruction),
        -1 => Err(ItemError::Unsupported("HTJ2K requires FFmpeg 7 or newer").into()),
        _ => Err(Error::Decode(backend)),
    }
}

/// Decode dense planes. Use [decode_resolution] with discard zero when
/// a nonzero chroma phase must be represented, including even-sized items.
pub fn decode_planar_with_backend(file: &[u8], backend: DecoderBackend) -> Result<PlanarImage> {
    decode_planar_with_limits(file, backend, DecodeLimits::default())
}

fn primary(
    file: &[u8],
    backend: DecoderBackend,
    limits: DecodeLimits,
) -> Result<(PrimaryItem<'_>, Codestream, Option<jpeg2000::RgbPalette>)> {
    let item = PrimaryItem::parse(file)?;
    if &item.kind != b"j2k1"
        || item.has_transform
        || item.has_auxiliary
        || item.auxiliary_type.is_some()
    {
        return Err(ItemError::Unsupported("JPEG 2000 primary item or transforms").into());
    }
    if item.av1_config.is_some() || item.hevc_config.is_some() {
        return Err(ItemError::Invalid("JPEG 2000 configuration").into());
    }
    let header = item.jpeg_config.ok_or(ItemError::Missing("j2kH"))?;
    let (info, palette) = checked_packet(
        header,
        &item.data,
        (item.width, item.height),
        item.color,
        backend,
        limits,
    )?;
    if let Some(depths) = item.pixel_depths {
        let matches = if let Some(p) = &palette {
            depths.iter().copied().eq(p
                .rgb_columns()
                .map(|c| c.depth)
                .into_iter()
                .chain(p.alpha_depth()))
        } else {
            depths.len() == (if info.chroma == 0 { 1 } else { 3 })
                && depths.iter().all(|&d| d == info.depth)
        };
        if !matches {
            return Err(ItemError::Invalid("JPEG 2000 pixel information").into());
        }
    }
    Ok((item, info, palette))
}
pub fn decode_planar(file: &[u8]) -> Result<PlanarImage> {
    decode_planar_with_backend(file, DecoderBackend::Auto)
}

/// Physical sample index, independent of presentation edits.
pub fn decode_sample(
    track: &Jpeg2000Track<'_>,
    index: usize,
    backend: DecoderBackend,
) -> Result<PlanarImage> {
    let sample = track
        .samples()
        .get(index)
        .ok_or(ItemError::Invalid("JPEG 2000 sample index"))?;
    let entry = track
        .sample_entry(index)
        .ok_or(ItemError::Invalid("JPEG 2000 description"))?;
    let size = track
        .sample_dimensions(index)
        .ok_or(ItemError::Invalid("JPEG 2000 dimensions"))?;
    decode_packet(
        entry.header,
        sample.bytes,
        size,
        track.sample_color(index),
        backend,
    )
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
pub enum Progression {
    Lrcp,
    Rlcp,
    Rpcl,
    Pcrl,
    Cprl,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
pub enum TileParts {
    None,
    Resolution,
    Component,
    Both,
}

/// OpenJPH settings. Lossy mode uses the native default quantizer, matching
/// the upstream plugin. It has no quality-to-quantizer mapping.
#[derive(Clone, Copy, Debug)]
pub struct HtOptions<'a> {
    pub lossless: bool,
    /// OpenJPH 0.21.2 does not preserve samples at level zero. For
    /// reversible encoding, use at least one decomposition.
    pub decompositions: u8,
    pub progression: Progression,
    pub tile: Option<(u32, u32)>,
    pub block: (u16, u16),
    pub tlm: bool,
    pub tile_parts: TileParts,
    pub comment: Option<&'a str>,
}
impl Default for HtOptions<'_> {
    fn default() -> Self {
        Self {
            lossless: false,
            decompositions: 5,
            progression: Progression::Rpcl,
            tile: None,
            block: (64, 64),
            tlm: false,
            tile_parts: TileParts::None,
            comment: None,
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub enum Encoder<'a> {
    OpenJpeg(EncodeMode),
    OpenJph(HtOptions<'a>),
}
impl Default for Encoder<'_> {
    fn default() -> Self {
        Self::OpenJpeg(EncodeMode::Lossless)
    }
}

impl Encoder<'_> {
    fn options(self, l: &Layout) -> Result<(Options, Option<CString>)> {
        let mut opt = Options {
            ht: 0,
            lossless: 0,
            quality: 0,
            levels: l.w.min(l.h).ilog2().min(5),
            progression: 0,
            tw: l.w,
            th: l.h,
            bw: 64,
            bh: 64,
            tlm: 0,
            parts: 0,
            comment: std::ptr::null(),
        };
        let mut text = None;
        match self {
            Self::OpenJpeg(EncodeMode::Lossless) => opt.lossless = 1,
            Self::OpenJpeg(EncodeMode::Lossy(q)) if q <= 100 => opt.quality = q.into(),
            Self::OpenJpeg(_) => return Err(ItemError::Invalid("JPEG 2000 quality").into()),
            Self::OpenJph(o) => {
                if !cfg!(feature = "openjph") {
                    return Err(ItemError::Unsupported("enable openjph for HTJ2K encoding").into());
                }
                if o.lossless && o.decompositions == 0 {
                    return Err(ItemError::Unsupported("zero-level reversible HTJ2K").into());
                }
                opt.ht = 1;
                opt.lossless = o.lossless.into();
                opt.levels = o.decompositions.into();
                opt.progression = o.progression as u32;
                let grid = l.grid();
                (opt.tw, opt.th) = o.tile.unwrap_or((
                    l.w.checked_add(l.ox.saturating_sub(l.tx))
                        .ok_or(ItemError::Limit)?,
                    l.h.checked_add(l.oy.saturating_sub(l.ty))
                        .ok_or(ItemError::Limit)?,
                ));
                (opt.bw, opt.bh) = (o.block.0.into(), o.block.1.into());
                opt.tlm = o.tlm.into();
                opt.parts = o.tile_parts as u32;
                if !parameters::valid_block(opt.bw, opt.bh)
                    || opt.tw.min(opt.th) == 0
                    || opt.tw.max(opt.th) > 1 << 20
                    || opt.levels > 32
                {
                    return Err(ItemError::Invalid("HTJ2K tile, block or decomposition").into());
                }
                if grid.tiles((l.w, l.h), (opt.tw, opt.th))? > 4096
                    || u64::from(l.w + l.ox) * u64::from(l.h + l.oy) > 64 << 20
                {
                    return Err(ItemError::Limit.into());
                }
                if let Some(comment) = o.comment {
                    if comment.len() > 65531 {
                        return Err(ItemError::Limit.into());
                    }
                    text = Some(
                        CString::new(comment).map_err(|_| ItemError::Invalid("HTJ2K comment"))?,
                    );
                }
            }
        }
        Ok((opt, text))
    }
}

pub fn encode_packet(image: &PlanarImage, encoder: Encoder<'_>) -> Result<Vec<u8>> {
    let l = Layout::new(image.width, image.height, image.format)?;
    image.validate().map_err(Error::Pixels)?;
    if l.planes == 3 && image.source_color.matrix == 0 {
        return Err(ItemError::Unsupported("JPEG 2000 RGB").into());
    }
    encode_bytes(&image.bytes, l, image.format.chroma_id(), encoder)
}

fn encode_bytes(bytes: &[u8], l: Layout, chroma: u8, encoder: Encoder<'_>) -> Result<Vec<u8>> {
    let (mut options, text) = encoder.options(&l)?;
    if let Some(text) = &text {
        options.comment = text.as_ptr();
    }
    let capacity = (bytes.len() * 2 + (1 << 20)).min(256 << 20);
    let mut packet = heif_pixels::reserve_pixels(capacity).map_err(Error::Pixels)?;
    // SAFETY: source has an exact checked layout, options and optional CString
    // are live for this call. The output callback enforces capacity.
    let len = unsafe {
        heif_rs_j2k_encode(
            &l,
            &options,
            bytes.as_ptr(),
            bytes.len(),
            packet.as_mut_ptr(),
            capacity,
        )
    };
    if len == 0 || len > capacity {
        return Err(Error::Encode);
    }
    // SAFETY: both encoders initialize the entire reported prefix.
    unsafe { packet.set_len(len) };
    let s = Codestream::parse(&packet)?;
    if ReferenceGrid::parse(&packet)? != l.grid() {
        return Err(Error::Encode);
    }
    if (
        s.width,
        s.height,
        s.depth,
        s.chroma,
        s.high_throughput,
        s.reversible,
    ) != (
        l.w,
        l.h,
        l.depth as u8,
        chroma,
        options.ht != 0,
        options.lossless != 0,
    ) {
        return Err(Error::Encode);
    }
    Ok(packet)
}

pub fn encode_planar(image: &PlanarImage, encoder: Encoder<'_>) -> Result<Vec<u8>> {
    let packet = encode_packet(image, encoder)?;
    let header = jpeg2000::header(image.format.plane_count() == 1);
    Ok(SingleImage::Jpeg2000 {
        header: &header,
        packet: &packet,
    }
    .mux_jpeg2000(image.source_color)?)
}

/// Independent sync samples with a single j2ki description. For multiple
/// descriptions, use `SequenceWriter` and `encode_packet` directly.
pub struct SequenceEncoder<'a> {
    writer: SequenceWriter,
    size: (u16, u16),
    color: Nclx,
    encoder: Encoder<'a>,
    mono: Option<bool>,
}
impl<'a> SequenceEncoder<'a> {
    pub fn new(
        width: u16,
        height: u16,
        scale: u32,
        plays: SequencePlays,
        color: Nclx,
        encoder: Encoder<'a>,
    ) -> Result<Self> {
        Ok(Self {
            writer: SequenceWriter::new(width, height, scale, plays, color)?,
            size: (width, height),
            color,
            encoder,
            mono: None,
        })
    }
    pub fn push_frame(&mut self, image: &PlanarImage, duration: u32) -> Result<()> {
        let mono = image.format.plane_count() == 1;
        if (image.width, image.height) != (self.size.0.into(), self.size.1.into())
            || image.source_color != self.color
            || duration == 0
            || self.mono.is_some_and(|m| m != mono)
        {
            return Err(ItemError::Invalid("JPEG 2000 frame layout or duration").into());
        }
        let packet = encode_packet(image, self.encoder)?;
        self.writer.push_sample(&packet, duration, true)?;
        self.mono = Some(mono);
        Ok(())
    }
    pub fn finish(self) -> Result<Vec<u8>> {
        let header = jpeg2000::header(self.mono.ok_or(ItemError::Missing("JPEG 2000 sample"))?);
        Ok(self
            .writer
            .finish(SequenceConfig::Jpeg2000(&header), None)?)
    }
}
