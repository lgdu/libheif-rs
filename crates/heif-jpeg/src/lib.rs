// SPDX-License-Identifier: LGPL-3.0-or-later
//! JPEG-coded HEIF images and Motion JPEG samples. Codec state and tables
//! are local to one sample. Use heif-sequence for edited, mixed-codec playback.
pub use heif_core::{DecoderBackend, DecoderInfo, JpegTrack, SequencePlays};
use heif_core::{ItemError, Nclx, PrimaryItem, SequenceConfig, SequenceWriter, SingleImage};
#[cfg(heif_alt)]
use heif_pixels::PlaneView;
use heif_pixels::{ENCODE_COLOR, MAX_PIXELS, PixelError, PlanarInfo, Planes};
pub use heif_pixels::{Format, Image, PlanarImage};
use std::ffi::{CStr, c_char, c_int, c_ulong};
mod cmyk;
#[cfg(heif_alt)]
#[path = "../../native/decoder.rs"]
mod decoder;
mod packet;
pub use cmyk::{
    CmykImage, CmykPolarity, InkBlackPoint, InkIntent, InkProfile, decode_cmyk, decode_cmyk_packet,
};
pub use packet::{ColorModel, Header, coded_size, inspect, inspect_color};

#[derive(Debug)]
pub enum Error {
    Container(ItemError),
    Pixels(PixelError),
    Unsupported(&'static str),
    Invalid(&'static str),
    Limit,
    BackendUnavailable(DecoderBackend),
    Backend(DecoderBackend),
    NoOutput,
}
pub type DecodeError = Error;
pub type EncodeError = Error;
/// Default value of the upstream JPEG plugin's quality parameter.
pub const DEFAULT_QUALITY: u8 = 50;

/// String-facing parameters of libheif's JPEG encoder.
#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub struct JpegParameters(u8);

impl Default for JpegParameters {
    fn default() -> Self {
        Self(DEFAULT_QUALITY)
    }
}

impl JpegParameters {
    pub fn get(&self, name: &str) -> std::result::Result<String, ItemError> {
        match name {
            "quality" => Ok(self.0.to_string()),
            _ => Err(ItemError::Unsupported("JPEG parameter")),
        }
    }

    pub fn set(&mut self, name: &str, value: &str) -> std::result::Result<(), ItemError> {
        if name != "quality" {
            return Err(ItemError::Unsupported("JPEG parameter"));
        }
        self.0 = heif_core::parameters::quality(value)?;
        Ok(())
    }

    pub fn quality(self) -> u8 {
        self.0
    }

    pub fn encode_planar(self, image: &PlanarImage) -> Result<Vec<u8>> {
        encode_planar(image, self.0)
    }
}

type Result<T> = std::result::Result<T, Error>;
impl From<ItemError> for Error {
    fn from(e: ItemError) -> Self {
        Self::Container(e)
    }
}
impl From<PixelError> for Error {
    fn from(e: PixelError) -> Self {
        Self::Pixels(e)
    }
}
impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Container(e) => e.fmt(f),
            Self::Pixels(e) => e.fmt(f),
            Self::Invalid(s) => write!(f, "invalid {s}"),
            Self::Unsupported(s) => write!(f, "unsupported {s}"),
            Self::Limit => f.write_str("JPEG image or input exceeds limit"),
            Self::BackendUnavailable(b) => write!(f, "{b:?} not available for JPEG"),
            Self::Backend(b) => write!(f, "{b:?} failed to process JPEG"),
            Self::NoOutput => f.write_str("JPEG sample produced no image"),
        }
    }
}
impl std::error::Error for Error {}

unsafe extern "C" {
    fn heif_rs_jpeg_version() -> *const c_char;
    fn heif_rs_jpeg_read(
        data: *const u8,
        len: c_ulong,
        w: u32,
        h: u32,
        components: c_int,
        inks: c_int,
        out: *mut u8,
    ) -> c_int;
    fn heif_rs_jpeg_write(
        data: *const u8,
        w: u32,
        h: u32,
        layout: c_int,
        q: c_int,
        len: *mut usize,
    ) -> *mut u8;
    fn heif_rs_jpeg_free(data: *mut u8);
}

pub fn decoder_info(request: DecoderBackend) -> Result<DecoderInfo> {
    use DecoderBackend::*;
    match request {
        Auto | LibjpegTurbo => {
            // SAFETY: returns a static, nul-terminated version literal.
            let version = unsafe { CStr::from_ptr(heif_rs_jpeg_version()) }
                .to_str()
                .map_err(|_| Error::Invalid("JPEG library version"))?;
            Ok(DecoderInfo {
                backend: LibjpegTurbo,
                implementation: "libjpeg-turbo",
                version,
            })
        }
        Ffmpeg => {
            #[cfg(heif_alt)]
            if let Some(info) = decoder::probe(request) {
                return Ok(info);
            }
            Err(Error::BackendUnavailable(request))
        }
        _ => Err(Error::Unsupported("decoder for a different codec")),
    }
}
pub fn available_decoders() -> impl Iterator<Item = DecoderInfo> {
    [DecoderBackend::LibjpegTurbo, DecoderBackend::Ffmpeg]
        .into_iter()
        .filter_map(|b| decoder_info(b).ok())
}

/// Decode one complete sample, combining it only with its own jpgC.
/// libjpeg follows libheif's 4:2:0 scanline conversion. FFmpeg preserves
/// the coded subsampling. Both paths check each SOF before allocation.
pub fn decode_packet(
    prefix: &[u8],
    bytes: &[u8],
    size: (u32, u32),
    color: Option<Nclx>,
    backend: DecoderBackend,
) -> Result<PlanarImage> {
    decode_checked(prefix, bytes, size, color, backend, None)
}

fn decode_checked(
    prefix: &[u8],
    bytes: &[u8],
    size: (u32, u32),
    color: Option<Nclx>,
    backend: DecoderBackend,
    pixel_depths: Option<&[u8]>,
) -> Result<PlanarImage> {
    let data = packet::join(prefix, bytes)?;
    let (h, model) = packet::inspect_picture(&data, size)?;
    if pixel_depths.is_some_and(|bits| {
        (bits.len() != h.format.plane_count() && !(model.four() && bits.len() == 4))
            || bits.iter().any(|&n| n != 8)
    }) {
        return Err(Error::Invalid("JPEG pixel information"));
    }
    if (h.width, h.height) != size {
        return Err(Error::Invalid("JPEG coded size mismatch"));
    }
    let backend = decoder_info(backend)?.backend;
    let (w, height) = size;
    let mut color = heif_pixels::source_color(
        color,
        Nclx {
            primaries: 6,
            transfer: 6,
            matrix: 6,
            full_range: true,
        },
    );
    if model.four() {
        // K is black ink. Only FFmpeg's converted YCCK arrives as full-range
        // YCbCr. Its other ink output and libjpeg's are full-range G/B/R.
        color.matrix = if backend == DecoderBackend::Ffmpeg && model == ColorModel::Ycck {
            6
        } else {
            0
        };
        color.full_range = true;
    }
    #[cfg(heif_alt)]
    if backend == DecoderBackend::Ffmpeg {
        let mut d = decoder::Decoder::new(backend, 1, MAX_PIXELS)?;
        d.packet(&data, 0)?;
        return d.single(size, Some(color), h.format, model);
    }
    let (components, format) = match model {
        ColorModel::Grayscale => (1, Format::I400),
        ColorModel::YCbCr => (3, Format::I420),
        ColorModel::Cmyk { .. } | ColorModel::Ycck => (4, Format::I444),
    };
    let n = PlanarInfo::required_bytes(w, height, format).ok_or(Error::Limit)?;
    let mut pixels = Vec::new();
    pixels.try_reserve_exact(n).map_err(|_| Error::Limit)?;
    pixels.resize(n, 0);
    // SAFETY: inspect and libjpeg independently check the coded dimensions.
    // The component count selects the same dense layout in the C adapter:
    // Y, YUV420 or three full-size GBR planes. Neither slice escapes.
    if unsafe {
        heif_rs_jpeg_read(
            data.as_ptr(),
            data.len() as c_ulong,
            w,
            height,
            components,
            0,
            pixels.as_mut_ptr(),
        )
    } != 0
    {
        return Err(Error::Backend(backend));
    }
    Ok(PlanarImage {
        width: w,
        height,
        format,
        source_color: color,
        bytes: pixels,
    })
}

/// Read a single opaque jpeg item. Standalone JFIF files use decode_packet.
pub fn decode_planar_with_backend(file: &[u8], backend: DecoderBackend) -> Result<PlanarImage> {
    let item = PrimaryItem::parse(file)?;
    if &item.kind != b"jpeg"
        || item.has_transform
        || item.has_auxiliary
        || item.auxiliary_type.is_some()
    {
        return Err(Error::Unsupported("JPEG primary item or transforms"));
    }
    if item.av1_config.is_some() || item.hevc_config.is_some() {
        return Err(Error::Invalid("JPEG item configuration"));
    }
    decode_checked(
        item.jpeg_config.unwrap_or_default(),
        &item.data,
        (item.width, item.height),
        item.color,
        backend,
        item.pixel_depths,
    )
}
pub fn decode_planar(file: &[u8]) -> Result<PlanarImage> {
    decode_planar_with_backend(file, DecoderBackend::Auto)
}

struct Packed(PlanarImage);
impl Planes for Packed {
    fn row(&self, p: usize, y: usize) -> &[u8] {
        let pic = &self.0;
        let (w, h) = (pic.width as usize, pic.height as usize);
        let (base, stride) = if p == 0 {
            (0, w)
        } else {
            let cw = w.div_ceil(pic.format.chroma_divisor());
            let ch = h.div_ceil(pic.format.chroma_divisor_y());
            (w * h + (p - 1) * cw * ch, cw)
        };
        let offset = base + y * stride;
        &pic.bytes[offset..offset + stride]
    }
}
pub fn decode_with_backend(file: &[u8], backend: DecoderBackend) -> Result<Image> {
    let p = Packed(decode_planar_with_backend(file, backend)?);
    Ok(heif_pixels::render_format(
        &p,
        p.0.width,
        p.0.height,
        p.0.source_color,
        false,
        p.0.format,
    )?
    .into_rgb())
}
pub fn decode(file: &[u8]) -> Result<Image> {
    decode_with_backend(file, DecoderBackend::Auto)
}

/// Encode a standalone JPEG packet suitable for a jpeg item or mjpg sample.
/// Quality ranges from 0 to 100. JPEG remains lossy at 100.
pub fn encode_packet(image: &PlanarImage, quality: u8) -> Result<Vec<u8>> {
    let (w, h, format) = (image.width, image.height, image.format);
    if quality > 100 {
        return Err(Error::Invalid("JPEG quality"));
    }
    if w == 0 || h == 0 || w > 65500 || h > 65500 || w.checked_mul(h).is_none_or(|n| n > MAX_PIXELS)
    {
        return Err(Error::Limit);
    }
    if format.bit_depth() != 8
        || !image.source_color.full_range
        || (format != Format::I400 && image.source_color.matrix != 6)
    {
        return Err(Error::Unsupported("JPEG input depth, matrix or range"));
    }
    if PlanarInfo::required_bytes(w, h, format) != Some(image.bytes.len()) {
        return Err(Error::Invalid("JPEG planes"));
    }
    let mut len = 0;
    // SAFETY: validated tight 8-bit input and dimensions, live length output.
    // On success C transfers one owned allocation and its initialized length.
    let ptr = unsafe {
        heif_rs_jpeg_write(
            image.bytes.as_ptr(),
            w,
            h,
            format.chroma_id().into(),
            quality.into(),
            &mut len,
        )
    };
    if ptr.is_null() {
        return Err(Error::Backend(DecoderBackend::LibjpegTurbo));
    }
    let mut bytes = Vec::new();
    let reserve = bytes.try_reserve_exact(len);
    // SAFETY: the C destination is bounded to 256 MiB. Copy initialized bytes
    // and release through the same allocator even if the Rust reserve failed.
    unsafe {
        if reserve.is_ok() {
            bytes.extend_from_slice(std::slice::from_raw_parts(ptr, len));
        }
        heif_rs_jpeg_free(ptr);
    }
    reserve.map_err(|_| Error::Limit)?;
    Ok(bytes)
}

pub fn encode_planar(image: &PlanarImage, quality: u8) -> Result<Vec<u8>> {
    let packet = encode_packet(image, quality)?;
    Ok(SingleImage::Jpeg {
        prefix: &[],
        packet: &packet,
    }
    .mux_jpeg(
        image.width,
        image.height,
        image.format == Format::I400,
        image.source_color,
    )?)
}

/// Encode packed RGB8 to a full-range 4:2:0 JPEG HEIF image.
pub fn encode(rgb: &[u8], width: u32, height: u32, quality: u8) -> Result<Vec<u8>> {
    let mut bytes = heif_pixels::rgb_to_i420(rgb, width, height)?.into_bytes();
    let (w, h) = (width as usize, height as usize);
    let stride = w.next_multiple_of(2);
    if stride != w || h % 2 != 0 {
        for y in 0..h {
            bytes.copy_within(y * stride..y * stride + w, y * w);
        }
        let start = stride * h.next_multiple_of(2);
        let len = bytes.len() - start;
        bytes.copy_within(start.., w * h);
        bytes.truncate(w * h + len);
    }
    encode_planar(
        &PlanarImage {
            width,
            height,
            bytes,
            source_color: ENCODE_COLOR,
            format: Format::I420,
        },
        quality,
    )
}

/// Random access by physical sample index. No inherited tables or
/// frame references even when samples have the same description.
pub fn decode_sample(
    track: &JpegTrack<'_>,
    index: usize,
    backend: DecoderBackend,
) -> Result<PlanarImage> {
    let item = track
        .samples()
        .get(index)
        .ok_or(Error::Invalid("JPEG sample index"))?;
    let prefix = track
        .sample_entry(index)
        .ok_or(Error::Invalid("JPEG sample entry"))?
        .jpeg_config;
    let size = track
        .sample_dimensions(index)
        .ok_or(Error::Invalid("JPEG dimensions"))?;
    decode_packet(prefix, item.bytes, size, track.sample_color(index), backend)
}

/// Intra-only Motion JPEG encoder. All samples are independent sync points.
/// Use SequenceWriter directly for multiple descriptions and codec changes.
pub struct SequenceEncoder {
    writer: SequenceWriter,
    size: (u16, u16),
    color: Nclx,
    quality: u8,
}
impl SequenceEncoder {
    pub fn new(
        width: u16,
        height: u16,
        scale: u32,
        plays: SequencePlays,
        color: Nclx,
        quality: u8,
    ) -> Result<Self> {
        if quality > 100 {
            return Err(Error::Invalid("JPEG quality"));
        }
        let writer = SequenceWriter::new(width, height, scale, plays, color)?;
        Ok(Self {
            writer,
            size: (width, height),
            color,
            quality,
        })
    }
    pub fn push_frame(&mut self, image: &PlanarImage, duration: u32) -> Result<()> {
        if (image.width, image.height) != (self.size.0.into(), self.size.1.into())
            || image.source_color != self.color
            || duration == 0
        {
            return Err(Error::Invalid("JPEG frame dimensions, color or duration"));
        }
        let bytes = encode_packet(image, self.quality)?;
        Ok(self.writer.push_sample(&bytes, duration, true)?)
    }
    pub fn finish(self) -> Result<Vec<u8>> {
        Ok(self.writer.finish(SequenceConfig::Jpeg(&[]), None)?)
    }
}
