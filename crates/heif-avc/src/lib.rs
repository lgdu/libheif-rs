// SPDX-License-Identifier: LGPL-3.0-or-later
//! Opaque AVC (H.264) HEIF primary items and visual tracks.
//! With FFmpeg, woven samples retain their original lines. Complementary
//! fields in distinct timed samples yield one half-height raster per sample.
//! No synthetic interpolation or deinterlacing is applied.
//! The `openh264` feature supports 8-bit grey and 4:2:0. When `ffmpeg` is enabled
//! it takes priority for Auto and supports more depths and subsampling.
//! Explicit requests are never silently replaced. `x264` enables encoding.
pub use heif_core::avc::Field;
pub use heif_core::{AvcEntry, AvcTrack, DecoderBackend, DecoderInfo, SequencePlays};
use heif_core::{ItemError, Nclx, PrimaryItem};
use heif_pixels::{ENCODE_COLOR, PixelError, PlanarInfo};
pub use heif_pixels::{Format, PlanarImage};
use std::ffi::{CStr, c_char, c_int, c_void};
use std::ptr::{self, NonNull};

mod sequence;
pub use sequence::{SequenceDecoder, SequenceFrame};
#[cfg(feature = "x264")]
mod encode;
#[cfg(feature = "x264")]
pub use encode::{EncoderOptions, SequenceEncoder, X264Parameters, encode_planar};

#[derive(Debug)]
pub enum Error {
    Container(ItemError),
    Pixels(PixelError),
    Unsupported(&'static str),
    Invalid(&'static str),
    BackendUnavailable(DecoderBackend),
    Decode(DecoderBackend),
    NoOutput,
    /// FFmpeg could not independently verify OpenH264's reordered output.
    UnverifiedReconstruction,
    Encode,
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
            Self::Unsupported(s) => write!(f, "unsupported AVC {s}"),
            Self::Invalid(s) => write!(f, "invalid AVC {s}"),
            Self::BackendUnavailable(b) => write!(f, "{b:?} unavailable for AVC"),
            Self::Decode(b) => write!(f, "{b:?} failed to decode AVC"),
            Self::UnverifiedReconstruction => f.write_str("unverified OpenH264 reconstruction"),
            Self::NoOutput => f.write_str("incomplete AVC output after drain"),
            Self::Encode => f.write_str("x264 failed to encode AVC"),
        }
    }
}
impl std::error::Error for Error {}

/// Temporal order of the fields in the returned raster. Lines remain woven.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum FieldOrder {
    Progressive,
    TopFirst,
    BottomFirst,
}

impl FieldOrder {
    fn cropped(self, top: u32) -> Self {
        match (self, top % 2) {
            (Self::TopFirst, 1) => Self::BottomFirst,
            (Self::BottomFirst, 1) => Self::TopFirst,
            _ => self,
        }
    }
}

#[repr(C)]
struct Frame {
    plane: [*const u8; 3],
    stride: [c_int; 3],
    w: c_int,
    h: c_int,
    depth: c_int,
    chroma: c_int,
    id: i64,
    field_order: c_int,
}
impl Default for Frame {
    fn default() -> Self {
        Self {
            plane: [ptr::null(); 3],
            stride: [0; 3],
            w: 0,
            h: 0,
            depth: 0,
            chroma: 0,
            id: 0,
            field_order: 0,
        }
    }
}
unsafe extern "C" {
    fn heif_rs_avc_version(ff: c_int) -> *const c_char;
    fn heif_rs_avc_decoder(ff: c_int, threads: c_int, delay: c_int) -> *mut c_void;
    fn heif_rs_avc_close(d: *mut c_void);
    fn heif_rs_avc_decode(
        d: *mut c_void,
        data: *const u8,
        len: c_int,
        id: i64,
        out: &mut Frame,
    ) -> c_int;
}

/// Resolve a decoder independently of the stream. An explicit choice
/// remains in force on every seek and sample description change.
pub fn decoder_info(request: DecoderBackend) -> Result<DecoderInfo> {
    use DecoderBackend::*;
    let implementation = match request {
        Auto => {
            return available_decoders()
                .next()
                .ok_or(Error::BackendUnavailable(Auto));
        }
        Ffmpeg => "h264",
        OpenH264 => "openh264",
        _ => return Err(Error::BackendUnavailable(request)),
    };
    // SAFETY: probe returns either null or a permanent version string.
    let ptr = unsafe { heif_rs_avc_version((request == Ffmpeg).into()) };
    if ptr.is_null() {
        return Err(Error::BackendUnavailable(request));
    }
    // SAFETY: the bridge returns a NUL-terminated string with static lifetime.
    let version = unsafe { CStr::from_ptr(ptr) }
        .to_str()
        .map_err(|_| Error::Invalid("backend version"))?;
    Ok(DecoderInfo {
        implementation,
        backend: request,
        version,
    })
}

pub fn available_decoders() -> impl Iterator<Item = DecoderInfo> {
    [DecoderBackend::Ffmpeg, DecoderBackend::OpenH264]
        .into_iter()
        .filter_map(|b| decoder_info(b).ok())
}

struct Decoder {
    ptr: NonNull<c_void>,
    backend: DecoderBackend,
    size: (u32, u32),
    format: Format,
    frame: Frame,
}
impl Drop for Decoder {
    fn drop(&mut self) {
        // SAFETY: this handle owns the sole live native decoder.
        unsafe { heif_rs_avc_close(self.ptr.as_ptr()) }
    }
}

impl Decoder {
    fn new(
        entry: &AvcEntry<'_>,
        size: (u32, u32),
        backend: DecoderBackend,
        threads: u32,
        delay: u8,
    ) -> Result<Self> {
        // FFmpeg supplies the complete woven picture for both field layouts.
        if entry.interlaced() && backend != DecoderBackend::Ffmpeg {
            return Err(Error::Unsupported("interlaced stream"));
        }
        if entry.dimensions() != size {
            return Err(Error::Invalid("SPS dimensions"));
        }
        use Format::*;
        let format = match (entry.chroma(), entry.bit_depth()) {
            (0, 8) => I400,
            (0, 10) => I400p10,
            (1, 8) => I420,
            (1, 10) => I420p10,
            (2, 8) => I422,
            (2, 10) => I422p10,
            (3, 8) => I444,
            (3, 10) => I444p10,
            _ => return Err(Error::Unsupported("sample format")),
        };
        if backend == DecoderBackend::OpenH264 && !matches!(format, I400 | I420) {
            return Err(Error::Unsupported("OpenH264 requires 8-bit grey or 4:2:0"));
        }
        // SAFETY: both parameters have been validated. The returned decoder
        // has exclusive ownership of its allocations until close.
        let raw = unsafe {
            heif_rs_avc_decoder(
                (backend == DecoderBackend::Ffmpeg).into(),
                threads as c_int,
                delay.into(),
            )
        };
        Ok(Self {
            ptr: NonNull::new(raw).ok_or(Error::Decode(backend))?,
            backend,
            size,
            format,
            frame: Frame::default(),
        })
    }

    // A nonzero timestamp tags each packet with its physical sample index.
    // Use the returned tag rather than the submission order, including on drain.
    fn step(&mut self, packet: Option<(&[u8], usize)>) -> Result<Option<usize>> {
        let (data, len, id) = match packet {
            Some((bytes, i)) => (bytes.as_ptr(), bytes.len() as c_int, (i + 1) as i64),
            None => (ptr::null(), 0, 0),
        };
        self.frame = Frame::default();
        // SAFETY: packet is a checked Annex B unit <= 256 MiB or a null
        // drain marker. The decoder borrows it only for this call.
        let status =
            unsafe { heif_rs_avc_decode(self.ptr.as_ptr(), data, len, id, &mut self.frame) };
        if status == 0 {
            return Ok(None);
        }
        let f = &self.frame;
        // Both decoders may expose synthetic chroma planes for a monochrome SPS.
        if status != 1
            || self.size != (f.w as u32, f.h as u32)
            || i32::from(self.format.bit_depth()) != f.depth
            || (i32::from(self.format.chroma_id()) != f.chroma
                && !(self.format.plane_count() == 1 && f.chroma == 1))
        {
            return Err(Error::Decode(self.backend));
        }
        Ok(Some(
            usize::try_from(f.id)
                .ok()
                .and_then(|i| i.checked_sub(1))
                .ok_or(Error::Invalid("decoder tag"))?,
        ))
    }

    // Only called after a successful step and before the next native call.
    fn rows(&self, field: Option<Field>, mut visit: impl FnMut(&[u8]) -> Result<()>) -> Result<()> {
        let (width, height) = self.size;
        let format = self.format;
        for i in 0..format.plane_count() {
            let row_bytes =
                (width as usize).div_ceil(if i == 0 { 1 } else { format.chroma_divisor() })
                    * format.bytes_per_sample();
            let rows =
                (height as usize).div_ceil(if i == 0 { 1 } else { format.chroma_divisor_y() });
            let stride = self.frame.stride[i];
            let p = self.frame.plane[i];
            if p.is_null()
                || stride < row_bytes as i32
                || rows > isize::MAX as usize / stride as usize
            {
                return Err(Error::Invalid("decoder plane"));
            }
            if field.is_some() && rows % 2 != 0 {
                return Err(Error::Unsupported("odd component height in AVC field pair"));
            }
            let start = field.map_or(0, Field::parity);
            let step = if field.is_some() { 2 } else { 1 };
            for y in (start..rows).step_by(step) {
                // SAFETY: the decoder provides a visible row per checked plane.
                // f.width/height, format and stride were checked above. No
                // borrow of the codec's storage escapes this copy.
                let row =
                    unsafe { std::slice::from_raw_parts(p.add(y * stride as usize), row_bytes) };
                visit(row)?;
            }
        }
        Ok(())
    }
    fn field_order(&self) -> Result<FieldOrder> {
        match self.frame.field_order {
            0 => Ok(FieldOrder::Progressive),
            1 => Ok(FieldOrder::TopFirst),
            2 => Ok(FieldOrder::BottomFirst),
            _ => Err(Error::Invalid("AVC field order")),
        }
    }

    fn pixels(&self, color: Option<Nclx>, field: Option<Field>) -> Result<PlanarImage> {
        let (width, mut height) = self.size;
        if field.is_some() {
            height /= 2;
        }
        let format = self.format;
        let len = PlanarInfo::required_bytes(width, height, format).ok_or(ItemError::Limit)?;
        let mut bytes = heif_pixels::reserve_pixels(len)?;
        self.rows(field, |row| {
            bytes.extend_from_slice(row);
            Ok(())
        })?;
        if cfg!(target_endian = "big") && format.bytes_per_sample() == 2 {
            for p in bytes.chunks_exact_mut(2) {
                p.swap(0, 1);
            }
        }
        Ok(PlanarImage {
            width,
            height,
            format,
            bytes,
            source_color: color.unwrap_or(ENCODE_COLOR),
        })
    }
}

/// Decode one self-contained length-prefixed IDR access unit with its avcC record.
pub fn decode_packet(
    config: &[u8],
    packet: &[u8],
    size: (u32, u32),
    color: Option<Nclx>,
    backend: DecoderBackend,
) -> Result<PlanarImage> {
    decode_packet_with_field_order(config, packet, size, color, backend).map(|(image, _)| image)
}

/// Like [decode_packet], preserving the picture's temporal field order.
pub fn decode_packet_with_field_order(
    config: &[u8],
    packet: &[u8],
    size: (u32, u32),
    color: Option<Nclx>,
    backend: DecoderBackend,
) -> Result<(PlanarImage, FieldOrder)> {
    let (entry, idr) = AvcEntry::parse_picture(config, packet, size)?;
    if !idr {
        return Err(Error::Invalid("primary picture is not an IDR"));
    }
    let mut d = Decoder::new(&entry, size, decoder_info(backend)?.backend, 1, 0)?;
    let bytes = entry.annex_b(packet, true)?;
    let mut id = d.step(Some((&bytes, 0)))?;
    if id.is_none() {
        id = d.step(None)?;
    }
    if id != Some(0) {
        return Err(Error::NoOutput);
    }
    let image = d.pixels(color, None)?;
    let order = d.field_order()?;
    if d.step(None)?.is_some() {
        return Err(Error::Invalid("multiple pictures"));
    }
    Ok((image, order))
}

pub fn decode_planar_with_backend(file: &[u8], backend: DecoderBackend) -> Result<PlanarImage> {
    decode_with_field_order(file, backend).map(|(image, _)| image)
}

/// Read the actual decoded field order. Removing an odd number of rows
/// from the top swaps which field contains the first remaining line.
pub fn decode_with_field_order(
    file: &[u8],
    backend: DecoderBackend,
) -> Result<(PlanarImage, FieldOrder)> {
    let item = PrimaryItem::parse(file)?;
    if &item.kind != b"avc1"
        || item.has_orientation
        || item.has_auxiliary
        || item.auxiliary_type.is_some()
    {
        return Err(Error::Unsupported("primary item or transforms"));
    }
    let config = item.avc_config.ok_or(ItemError::Missing("avcC"))?;
    if item.av1_config.is_some() || item.hevc_config.is_some() || item.jpeg_config.is_some() {
        return Err(Error::Invalid("primary item configuration"));
    }
    let (pic, order) = decode_packet_with_field_order(
        config,
        &item.data,
        (item.width, item.height),
        item.color,
        backend,
    )?;
    if item.pixel_depths.is_some_and(|bits| {
        bits.len() != pic.format.plane_count() || bits.iter().any(|&b| b != pic.format.bit_depth())
    }) {
        return Err(Error::Invalid("pixel information"));
    }
    if let Some(clap) = item.clean_aperture {
        let (left, top, w, h) = heif_core::grid_crop(item.width, item.height, clap)?;
        return Ok((
            pic.crop(left, item.width - left - w, top, item.height - top - h)?,
            order.cropped(top),
        ));
    }
    Ok((pic, order))
}

pub fn decode_planar(file: &[u8]) -> Result<PlanarImage> {
    decode_planar_with_backend(file, DecoderBackend::Auto)
}
