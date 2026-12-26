// SPDX-License-Identifier: LGPL-3.0-or-later
//! Opaque VVC (H.266) HEIF items and visual tracks.
//! Enable `vvdec` or `ffmpeg` for decoding and `vvenc` or `uvg266` for encoding.
//! Auto prefers VVdeC. Explicit backend selections never fall back.
pub use heif_core::{DecoderBackend, DecoderInfo, SequencePlays, VvcEntry, VvcTrack};
use heif_core::{ItemError, Nclx, PrimaryItem};
use heif_pixels::{ENCODE_COLOR, PixelError, PlanarInfo};
pub use heif_pixels::{Format, PlanarImage};
use std::ffi::{CStr, c_char, c_int, c_void};
use std::ptr::{self, NonNull};

mod sequence;
pub use sequence::{SequenceDecoder, SequenceFrame};
mod encode;
pub use encode::{
    EncoderBackend, EncoderOptions, Gop, LosslessEffect, SequenceEncoder, encode_planar,
    encode_planar_with_libheif_parameters,
};

#[derive(Debug)]
pub enum Error {
    Container(ItemError),
    Pixels(PixelError),
    Unsupported(&'static str),
    Invalid(&'static str),
    BackendUnavailable(DecoderBackend),
    Decode(DecoderBackend),
    NoOutput,
    EncoderUnavailable(EncoderBackend),
    EncoderBusy,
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
            Self::Unsupported(s) => write!(f, "unsupported VVC {s}"),
            Self::Invalid(s) => write!(f, "invalid VVC {s}"),
            Self::BackendUnavailable(b) => write!(f, "{b:?} unavailable for VVC"),
            Self::Decode(b) => write!(f, "{b:?} failed to decode VVC"),
            Self::EncoderUnavailable(b) => write!(f, "{b:?} unavailable for VVC"),
            Self::EncoderBusy => f.write_str("uvg266 supports only one encoder at a time"),
            Self::NoOutput => f.write_str("incomplete VVC output after drain"),
            Self::Encode => f.write_str("native encoder failed to encode VVC"),
        }
    }
}
impl std::error::Error for Error {}

#[repr(C)]
struct Frame {
    plane: [*const u8; 3],
    stride: [c_int; 3],
    w: c_int,
    h: c_int,
    depth: c_int,
    chroma: c_int,
    id: i64,
    primaries: c_int,
    transfer: c_int,
    matrix: c_int,
    full: c_int,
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
            // VVdeC without a VUI colour description leaves the fallback
            // unmodified. Each step starts with a fresh frame.
            primaries: ENCODE_COLOR.primaries.into(),
            transfer: ENCODE_COLOR.transfer.into(),
            matrix: ENCODE_COLOR.matrix.into(),
            full: ENCODE_COLOR.full_range.into(),
        }
    }
}
unsafe extern "C" {
    fn heif_rs_vvc_version(ff: c_int) -> *const c_char;
    fn heif_rs_vvc_decoder(ff: c_int, threads: c_int) -> *mut c_void;
    fn heif_rs_vvc_close(d: *mut c_void);
    fn heif_rs_vvc_decode(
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
        Ffmpeg => "vvc",
        Vvdec => "vvdec",
        _ => return Err(Error::BackendUnavailable(request)),
    };
    // SAFETY: probe returns either null or a permanent version string.
    let ptr = unsafe { heif_rs_vvc_version((request == Ffmpeg).into()) };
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
    [DecoderBackend::Vvdec, DecoderBackend::Ffmpeg]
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
        unsafe { heif_rs_vvc_close(self.ptr.as_ptr()) }
    }
}

impl Decoder {
    fn new(
        entry: &VvcEntry<'_>,
        size: (u32, u32),
        backend: DecoderBackend,
        threads: u32,
    ) -> Result<Self> {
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
        // SAFETY: both parameters have been validated. The returned decoder
        // has exclusive ownership of its allocations until close.
        let raw = unsafe {
            heif_rs_vvc_decoder((backend == DecoderBackend::Ffmpeg).into(), threads as c_int)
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
            unsafe { heif_rs_vvc_decode(self.ptr.as_ptr(), data, len, id, &mut self.frame) };
        if status == 0 {
            return Ok(None);
        }
        let f = &self.frame;
        if status != 1
            || self.size != (f.w as u32, f.h as u32)
            || i32::from(self.format.bit_depth()) != f.depth
            || i32::from(self.format.chroma_id()) != f.chroma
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
    fn rows(&self, mut visit: impl FnMut(&[u8]) -> Result<()>) -> Result<()> {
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
            for y in 0..rows {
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
    fn pixels(&self, color: Option<Nclx>) -> Result<PlanarImage> {
        let (width, height) = self.size;
        let format = self.format;
        let len = PlanarInfo::required_bytes(width, height, format).ok_or(ItemError::Limit)?;
        let mut bytes = heif_pixels::reserve_pixels(len)?;
        self.rows(|row| {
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
            source_color: color.unwrap_or(Nclx {
                primaries: self.frame.primaries as u16,
                transfer: self.frame.transfer as u16,
                matrix: self.frame.matrix as u16,
                full_range: self.frame.full != 0,
            }),
        })
    }
}

/// Decode one self-contained length-prefixed IRAP access unit with its vvcC record.
/// An explicit container colour profile takes precedence. Without one, use
/// the decoder's CICP values. Missing range information defaults to limited
/// for FFmpeg and full for VVdeC, matching the respective libheif plugins.
pub fn decode_packet(
    config: &[u8],
    packet: &[u8],
    size: (u32, u32),
    color: Option<Nclx>,
    backend: DecoderBackend,
) -> Result<PlanarImage> {
    let entry = VvcEntry::parse(config)?;
    if !entry.is_irap(packet)? {
        return Err(Error::Invalid("primary picture is not an IRAP"));
    }
    let mut d = Decoder::new(&entry, size, decoder_info(backend)?.backend, 1)?;
    let bytes = entry.annex_b(packet, true)?;
    let mut id = d.step(Some((&bytes, 0)))?;
    if id.is_none() {
        id = d.step(None)?;
    }
    if id != Some(0) {
        return Err(Error::NoOutput);
    }
    let image = d.pixels(color)?;
    if d.step(None)?.is_some() {
        return Err(Error::Invalid("multiple pictures"));
    }
    Ok(image)
}

/// Decode a single opaque primary item, applying its optional clean aperture.
pub fn decode_planar_with_backend(file: &[u8], backend: DecoderBackend) -> Result<PlanarImage> {
    let item = PrimaryItem::parse(file)?;
    if &item.kind != b"vvc1"
        || item.has_orientation
        || item.has_auxiliary
        || item.auxiliary_type.is_some()
    {
        return Err(Error::Unsupported("primary item or transforms"));
    }
    let config = item.vvc_config.ok_or(ItemError::Missing("vvcC"))?;
    if item.avc_config.is_some()
        || item.av1_config.is_some()
        || item.hevc_config.is_some()
        || item.jpeg_config.is_some()
    {
        return Err(Error::Invalid("primary item configuration"));
    }
    let pic = decode_packet(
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
        return Ok(pic.crop(left, item.width - left - w, top, item.height - top - h)?);
    }
    Ok(pic)
}

pub fn decode_planar(file: &[u8]) -> Result<PlanarImage> {
    decode_planar_with_backend(file, DecoderBackend::Auto)
}
