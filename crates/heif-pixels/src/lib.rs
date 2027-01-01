// SPDX-License-Identifier: LGPL-3.0-or-later
//! Pixel operations shared by the HEIC and AVIF adapters. Codec adapters
//! keep ownership of their native picture while rows are being consumed.
use heif_core::Nclx;

mod alpha;
pub use alpha::{AlphaMode, Background, CompositeImage, CompositeMode, unpremultiply_sample};
mod color;
mod components;
mod convert;
pub use color::rgba::{AlphaPrecision, RgbaImage};
pub use color::wide::{WideFormat, WideImage};
/// Whether this build accepts strict SharpYUV downsampling requests.
pub const SHARP_YUV_AVAILABLE: bool = cfg!(heif_sharpyuv);

#[cfg(heif_sharpyuv)]
#[doc(hidden)]
pub use convert::sharp::{SharpRgb, sharp_gbr};
pub use convert::{ColorConversionError, ColorLayout, ColorState};
mod encode;
mod uncompressed;
pub use encode::{
    AlphaOptions, ENCODE_COLOR, EncodeMode, pad_luma, prepare_420, prepare_planar, rgb_to_gbr,
    rgb10_to_gbr, rgba_to_alpha, rgba_to_gbr, valid_ten, valid_twelve,
};
mod i420;
mod overlay;
pub use overlay::OverlayCanvas;
mod region;
mod sampling;
mod sequence;
pub use sequence::{
    ChromaDownsampling, ChromaUpsampling, SequenceColorOptions, SequenceContentKind, SequenceGop,
    SequenceProfile,
};
mod scale;
#[cfg(target_arch = "x86_64")]
mod stream;
pub use i420::{
    I420, i420_kernel, packed_to_i444, rgb_to_i420, rgb_to_i420_padded, rgb_to_i420_strided,
    rgba_to_i420, rgba_to_i420_padded,
};
pub use sampling::ChromaFilter;

/// Shared ceiling for a decoded picture before any container crop.
pub const MAX_PIXELS: u32 = 142_606_336;

/// Result of a per-tile decoder failure. A recoverable hole advances
/// progress just like a decoded tile. The caller owns the diagnostics.
#[doc(hidden)]
pub enum TileFailure {
    Skip,
    Abort,
    Limit,
}

/// Synchronous hooks shared by the HEIC and AVIF C adapters. A nonzero
/// worker count permits callbacks on scoped tile workers. Each grid owns
/// its own counter. A child grid can open before its parent closes.
#[doc(hidden)]
pub trait GridProgress: Sync {
    /// Zero for caller-thread callbacks, or the maximum number of workers.
    fn workers(&self) -> u32;
    fn has_progress(&self) -> bool {
        true
    }
    fn start(&self, total: usize);
    fn advance(&self, completed: usize);
    fn cancel(&self) -> bool;
    fn end(&self);
    fn skipped_cancelled_tile(&self) {}
    /// Optional packet decoder for a flat Grid. The observer owns the
    /// selected module until all jobs have returned. Placement, cropping,
    /// orientation and colour conversion stay in the shared pipeline.
    fn external_tile(
        &self,
        _slot: usize,
        _item: &heif_core::PrimaryItem<'_>,
    ) -> Option<Result<PlanarImage, TileFailure>> {
        None
    }
    /// Observe the bitstream before merging its colour with container colr.
    fn wants_signal(&self) -> bool {
        false
    }
    fn color_signal(&self, _signal: Nclx) {}
}

/// Options shared by the two still-image plane visitors.
#[derive(Clone, Copy, Default)]
pub struct ItemPlaneOptions {
    /// Suppress item apertures, rotation and mirroring on both colour and alpha.
    pub ignore_transformations: bool,
    /// Preserve full range in a coded signal if the container declares limited range.
    pub autocorrect: bool,
    /// Validate the HEVC bitstream's CICP fields before merging container properties.
    pub strict: bool,
}

impl ItemPlaneOptions {
    // libheif 1.23.7 heif_color.cc accepts these CICP values. Unknown codes
    // are tested on the bitstream before container overrides.
    pub fn valid_primaries(n: u16) -> bool {
        matches!(n, 1 | 2 | 4..=12 | 22)
    }

    pub fn valid_transfer(n: u16) -> bool {
        matches!(n, 1 | 2 | 4..=18)
    }

    pub fn valid_matrix(n: u16) -> bool {
        matches!(n, 0..=2 | 4..=14)
    }
}

/// Storage of a luma plane, optionally followed by U and V planes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    /// 8-bit monochrome.
    I400,
    /// 10-bit monochrome, one 16-bit word per sample.
    I400p10,
    /// 12-bit monochrome, one 16-bit word per sample.
    I400p12,
    /// 8-bit 4:2:0.
    I420,
    /// 10-bit 4:2:0, one 16-bit word per sample.
    I420p10,
    /// 12-bit 4:2:0, one 16-bit word per sample.
    I420p12,
    /// 8-bit 4:2:2.
    I422,
    /// 10-bit 4:2:2, one 16-bit word per sample.
    I422p10,
    /// 12-bit 4:2:2, one 16-bit word per sample.
    I422p12,
    /// 8-bit 4:4:4.
    I444,
    /// 10-bit 4:4:4, one 16-bit word per sample.
    I444p10,
    /// 12-bit 4:4:4, one 16-bit word per sample.
    I444p12,
}

impl Format {
    fn luma_format(self) -> Self {
        match self.bit_depth() {
            8 => Self::I400,
            10 => Self::I400p10,
            _ => Self::I400p12,
        }
    }

    /// Chroma format identifier shared by the encoders and the HEVC SPS.
    pub fn chroma_id(self) -> u8 {
        match self {
            Self::I400 | Self::I400p10 | Self::I400p12 => 0,
            Self::I420 | Self::I420p10 | Self::I420p12 => 1,
            Self::I422 | Self::I422p10 | Self::I422p12 => 2,
            Self::I444 | Self::I444p10 | Self::I444p12 => 3,
        }
    }

    pub fn bit_depth(self) -> u8 {
        match self {
            Self::I400p12 | Self::I420p12 | Self::I422p12 | Self::I444p12 => 12,
            Self::I400p10 | Self::I420p10 | Self::I422p10 | Self::I444p10 => 10,
            Self::I400 | Self::I420 | Self::I422 | Self::I444 => 8,
        }
    }

    pub fn bytes_per_sample(self) -> usize {
        usize::from(self.bit_depth()).div_ceil(8)
    }

    /// Monochrome pictures contain only Y.
    pub fn plane_count(self) -> usize {
        match self {
            Self::I400 | Self::I400p10 | Self::I400p12 => 1,
            _ => 3,
        }
    }

    /// Horizontal subsampling factor. Round up when computing chroma width.
    pub fn chroma_divisor(self) -> usize {
        match self {
            Self::I420
            | Self::I420p10
            | Self::I420p12
            | Self::I422
            | Self::I422p10
            | Self::I422p12 => 2,
            _ => 1,
        }
    }

    /// Vertical subsampling factor. Round up when computing chroma height.
    pub fn chroma_divisor_y(self) -> usize {
        match self {
            Self::I420 | Self::I420p10 | Self::I420p12 => 2,
            _ => 1,
        }
    }

    fn chroma_dimensions(self, width: u32, height: u32) -> (usize, usize) {
        (
            (width as usize).div_ceil(self.chroma_divisor()),
            (height as usize).div_ceil(self.chroma_divisor_y()),
        )
    }
}

// Large, newly allocated outputs usually fault once per page as the pixel
// loop advances. Linux 5.14+ can populate the same writable pages in one call.
// This advice changes neither the mapping policy nor the initialized length.
// On older kernels, unsupported mappings or errors, ordinary stores fault in
// any pages still needed. Small outputs use the ordinary path throughout.
#[cfg(all(
    feature = "prefault",
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64")
))]
fn prepare_pages(bytes: &mut [std::mem::MaybeUninit<u8>]) {
    // On ARM this path is used by the RGB8 writer only. A pair of
    // medium-sized 4:4:4 layers otherwise faults hundreds of pages in
    // the middle of the vector loops.
    let minimum = if cfg!(target_arch = "aarch64") {
        256
    } else {
        1024
    };
    if bytes.len() >= minimum * 1024 {
        populate_writable_pages(bytes);
    }
}

// Encoder staging buffers tend to be smaller, and the entire image is
// written before entering the codec. Include medium-sized buffers there.
#[cfg(all(feature = "prefault", target_os = "linux", target_arch = "x86_64"))]
fn populate_pages(bytes: &mut [std::mem::MaybeUninit<u8>]) {
    if bytes.len() >= 128 * 1024 {
        populate_writable_pages(bytes);
    }
}

/// Extent of complete Linux pages strictly inside a byte buffer. Used by
/// the grid adapters as well as packed RGB8. Never advise adjacent storage.
#[cfg(all(
    feature = "prefault",
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64")
))]
#[doc(hidden)]
pub fn complete_page_range(ptr: *const u8, size: usize) -> Option<std::ops::Range<usize>> {
    #[cfg(target_arch = "x86_64")]
    let page = 4096usize;
    #[cfg(target_arch = "aarch64")]
    let page = {
        use std::sync::OnceLock;
        static PAGE: OnceLock<usize> = OnceLock::new();
        *PAGE.get_or_init(|| {
            unsafe extern "C" {
                fn getpagesize() -> std::ffi::c_int;
            }
            // SAFETY: getpagesize has no arguments or preconditions.
            usize::try_from(unsafe { getpagesize() }).unwrap_or(0)
        })
    };
    if !page.is_power_of_two() {
        return None;
    }
    let start = ptr.align_offset(page);
    let length = size.checked_sub(start)? / page * page;
    (length > 0).then_some(start..start + length)
}

#[cfg(all(
    feature = "prefault",
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64")
))]
fn populate_writable_pages(bytes: &mut [std::mem::MaybeUninit<u8>]) {
    use std::ffi::{c_int, c_void};
    unsafe extern "C" {
        fn madvise(addr: *mut c_void, length: usize, advice: c_int) -> c_int;
    }
    const MADV_POPULATE_WRITE: c_int = 23;
    let Some(range) = complete_page_range(bytes.as_ptr().cast(), bytes.len()) else {
        return;
    };
    let pages = &mut bytes[range];
    // SAFETY: the page-aligned span lies wholly in the exclusive allocation.
    // No allocator metadata or neighbouring objects share the advised pages.
    // We still initialize every output byte before exposing it to the caller.
    unsafe {
        madvise(pages.as_mut_ptr().cast(), pages.len(), MADV_POPULATE_WRITE);
    }
}

/// A single live YUV picture. Return only visible, initialized rows as
/// bytes. 10- and 12-bit samples occupy the low bits of native-endian u16 words.
pub trait Planes {
    fn row(&self, plane: usize, row: usize) -> &[u8];
}

/// Layout of a visible picture written into a caller-provided buffer.
///
/// The first `byte_len` bytes use the same layout as [`PlanarImage`]. Rows
/// are tightly packed, with Y first, then U and V for color pictures.
/// 10- and 12-bit samples occupy the low bits of little-endian `u16` words.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PlanarInfo {
    pub width: u32,
    pub height: u32,
    pub source_color: Nclx,
    pub format: Format,
    /// Number of bytes written, excluding unused output capacity.
    pub byte_len: usize,
}

impl PlanarInfo {
    /// Buffer size for known visible dimensions and sampling. Subsampled
    /// chroma dimensions round up. Returns `None` for empty pictures or
    /// dimensions exceeding [`MAX_PIXELS`].
    pub fn required_bytes(width: u32, height: u32, format: Format) -> Option<usize> {
        let pixels = width.checked_mul(height)?;
        if pixels == 0 || pixels > MAX_PIXELS {
            return None;
        }
        // At most six bytes per pixel, within usize even on 32-bit targets.
        let mut samples = pixels as usize;
        if format.plane_count() > 1 {
            let (cw, ch) = format.chroma_dimensions(width, height);
            samples += 2 * cw * ch;
        }
        Some(samples * format.bytes_per_sample())
    }
}

/// Read-only native samples, valid only inside the decoder callback.
///
/// Rows omit stride padding. A 10- or 12-bit sample occupies the low bits of
/// a **native-endian** word. Read it with `u16::from_ne_bytes`. For owned,
/// little-endian storage use `decode_planar` or `decode_planar_into`.
pub struct PlaneView<'a> {
    planes: &'a dyn Planes,
    info: PlanarInfo,
}

impl<'a> PlaneView<'a> {
    /// For codec adapters, after validating all plane extents.
    #[doc(hidden)]
    #[inline]
    pub fn new(
        planes: &'a dyn Planes,
        width: u32,
        height: u32,
        color: Nclx,
        format: Format,
    ) -> Self {
        let byte_len = PlanarInfo::required_bytes(width, height, format)
            .expect("codec adapters validate picture dimensions before borrowing");
        Self {
            planes,
            info: PlanarInfo {
                width,
                height,
                source_color: color,
                format,
                byte_len,
            },
        }
    }

    pub fn width(&self) -> u32 {
        self.info.width
    }

    pub fn height(&self) -> u32 {
        self.info.height
    }

    pub fn source_color(&self) -> Nclx {
        self.info.source_color
    }

    pub fn format(&self) -> Format {
        self.info.format
    }

    /// Reattach item colour metadata after observing the bitstream signal.
    #[doc(hidden)]
    pub fn with_container_color(mut self, color: Option<Nclx>) -> Self {
        self.info.source_color = source_color(color, self.info.source_color);
        self
    }

    /// Borrow plane zero alone, preserving the native codes and range.
    /// No RGB conversion or range expansion is performed.
    pub fn luma(&self) -> Self {
        Self::new(
            self.planes,
            self.width(),
            self.height(),
            self.source_color(),
            self.format().luma_format(),
        )
    }

    /// The width and height of the requested plane, in samples.
    pub fn dimensions(&self, plane: usize) -> Option<(usize, usize)> {
        let (w, h) = (self.width(), self.height());
        match plane {
            0 => Some((w as usize, h as usize)),
            i if i < self.format().plane_count() => Some(self.format().chroma_dimensions(w, h)),
            _ => None,
        }
    }

    /// Number of visible bytes across all planes, excluding padding.
    pub fn byte_len(&self) -> usize {
        self.info.byte_len
    }

    /// Visible row of plane 0 (Y), 1 (U), or 2 (V). Invalid indices return
    /// `None` without accessing the backend. Monochrome has only plane 0.
    pub fn row(&self, plane: usize, row: usize) -> Option<&'a [u8]> {
        let (width, height) = self.dimensions(plane)?;
        if row >= height {
            return None;
        }
        let bytes = self.planes.row(plane, row);
        (bytes.len() == width * self.format().bytes_per_sample()).then_some(bytes)
    }

    /// Copy the visible rows directly into a caller's packed buffer. Check
    /// the complete extent before requesting a single row from the codec.
    #[doc(hidden)]
    #[inline]
    pub fn copy_into(&self, output: &mut [u8]) -> Result<PlanarInfo, PixelError> {
        let required = self.byte_len();
        let dst = output
            .get_mut(..required)
            .ok_or(PixelError::OutputTooSmall { required })?;
        #[cfg(target_arch = "x86_64")]
        if required >= 16 << 20 && self.width() >= 2048 && is_x86_feature_detected!("avx2") {
            // SAFETY: AVX2 was detected and dst covers the complete picture.
            unsafe { stream::copy(self, dst)? };
            return Ok(self.info);
        }
        let mut offset = 0;
        self.packed_chunks(|bytes| {
            let end = offset + bytes.len();
            dst[offset..end].copy_from_slice(bytes);
            offset = end;
        })?;
        debug_assert_eq!(offset, required);
        Ok(self.info)
    }

    /// Copy all visible planes, retaining native depth and sampling.
    pub fn to_planar(&self) -> Result<PlanarImage, PixelError> {
        Ok(PlanarImage {
            width: self.width(),
            height: self.height(),
            source_color: self.source_color(),
            format: self.format(),
            bytes: self.packed_bytes()?,
        })
    }

    fn packed_bytes(&self) -> Result<Vec<u8>, PixelError> {
        let mut pixels = Vec::new();
        let len = self.byte_len();
        pixels
            .try_reserve_exact(len)
            .map_err(|_| PixelError::Limit)?;
        #[cfg(all(feature = "prefault", target_os = "linux", target_arch = "x86_64"))]
        {
            // High-depth color and alpha use separate allocations. Even
            // medium planes benefit from batching the first writable faults.
            let threshold = if self.format().bytes_per_sample() == 2 {
                64 << 10
            } else {
                1 << 20
            };
            if len >= threshold {
                populate_writable_pages(&mut pixels.spare_capacity_mut()[..len]);
            }
        }
        self.packed_chunks(|row| {
            pixels.extend_from_slice(row);
        })?;
        Ok(pixels)
    }

    // Share row validation and byte order between owned and reused output.
    // On little-endian targets each chunk is one whole visible row.
    #[inline]
    fn packed_chunks(&self, mut append: impl FnMut(&[u8])) -> Result<(), PixelError> {
        let bytes = self.format().bytes_per_sample();
        for i in 0..self.format().plane_count() {
            let (width, height) = self.dimensions(i).ok_or(PixelError::Layout)?;
            for y in 0..height {
                let row = self.planes.row(i, y);
                if row.len() != bytes * width {
                    return Err(PixelError::Layout);
                }
                if cfg!(target_endian = "big") && bytes == 2 {
                    for word in row.chunks_exact(2) {
                        append(&[word[1], word[0]]);
                    }
                } else {
                    append(row);
                }
            }
        }
        Ok(())
    }
}

#[derive(Debug)]
pub enum PixelError {
    Limit,
    UnsupportedMatrix,
    Layout,
    OutputTooSmall { required: usize },
}

impl std::fmt::Display for PixelError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Limit => f.write_str("pixel buffer exceeds the supported limits"),
            Self::UnsupportedMatrix => f.write_str("unsupported color matrix"),
            Self::Layout => f.write_str("invalid pixel layout"),
            Self::OutputTooSmall { required } => {
                write!(f, "output buffer needs at least {required} bytes")
            }
        }
    }
}

impl std::error::Error for PixelError {}

/// Tightly packed, top-down RGB8. The color description identifies the
/// source YCbCr signal. No display-profile transform is applied.
#[derive(Debug)]
pub struct Image {
    pub width: u32,
    pub height: u32,
    pub source_color: Nclx,
    pub rgb: Vec<u8>,
}

/// Native color plus a tightly packed alpha plane of the same dimensions.
/// Coverage uses the full sample range, independent of the color profile.
/// 10- and 12-bit samples are little-endian words just like the color planes.
#[derive(Debug)]
pub struct AlphaImage {
    pub color: PlanarImage,
    pub alpha: Vec<u8>,
    /// Native bit depth of the alpha auxiliary (8, 10 or 12). It may
    /// differ from `color.format.bit_depth()`.
    pub alpha_bit_depth: u8,
    pub premultiplied: bool,
}

/// Visible Y, then U and V if present, tightly packed in top-down rows.
/// 4:2:2 halves chroma width and 4:2:0 halves both dimensions, rounding up.
/// 10- and 12-bit samples occupy the low bits of little-endian u16 words.
#[derive(Debug)]
pub struct PlanarImage {
    pub width: u32,
    pub height: u32,
    pub source_color: Nclx,
    pub format: Format,
    pub bytes: Vec<u8>,
}

impl PlanarImage {
    /// Retain only plane zero, preserving the native codes and range.
    /// Validates the entire layout before discarding the chroma planes.
    pub fn into_luma(mut self) -> Result<Self, PixelError> {
        self.validate()?;
        self.format = self.format.luma_format();
        self.bytes.truncate(
            PlanarInfo::required_bytes(self.width, self.height, self.format)
                .ok_or(PixelError::Limit)?,
        );
        Ok(self)
    }

    /// Read one depth code from the first plane at visible coordinates and
    /// convert it to axial Z, without allocating a floating-point image.
    /// This uses full-range depth codes, not a video luma range conversion.
    /// Pass the depth item's or depth track's own calibration.
    pub fn depth_distance_at(
        &self,
        x: u32,
        y: u32,
        rep: &heif_core::DepthRepresentation,
        stereo: Option<heif_core::StereoCalibration>,
    ) -> Result<f64, heif_core::ItemError> {
        if x >= self.width
            || y >= self.height
            || PlanarInfo::required_bytes(self.width, self.height, self.format)
                != Some(self.bytes.len())
        {
            return Err(heif_core::ItemError::Invalid("depth plane or coordinates"));
        }
        let pos = y as usize * self.width as usize + x as usize;
        let code = if self.format.bytes_per_sample() == 1 {
            u16::from(self.bytes[pos])
        } else {
            u16::from_le_bytes([self.bytes[2 * pos], self.bytes[2 * pos + 1]])
        };
        rep.distance(code, self.format.bit_depth(), stereo)
    }

    /// Check the packed layout and the range of every high-bit-depth sample
    /// before passing a manually constructed image to a native encoder.
    pub fn validate(&self) -> Result<(), PixelError> {
        let len = PlanarInfo::required_bytes(self.width, self.height, self.format)
            .ok_or(PixelError::Limit)?;
        if self.bytes.len() != len
            || (self.format.bit_depth() == 10 && !valid_ten(&self.bytes))
            || (self.format.bit_depth() == 12 && !valid_twelve(&self.bytes))
        {
            return Err(PixelError::Layout);
        }
        Ok(())
    }
}

/// Reserve a fallible output buffer for a codec adapter, using the same
/// optional page preparation as the ordinary packed pixel paths.
#[doc(hidden)]
pub fn reserve_pixels(size: usize) -> Result<Vec<u8>, PixelError> {
    let mut bytes = Vec::new();
    bytes
        .try_reserve_exact(size)
        .map_err(|_| PixelError::Limit)?;
    #[cfg(all(feature = "prefault", target_os = "linux", target_arch = "x86_64"))]
    prepare_pages(&mut bytes.spare_capacity_mut()[..size]);
    Ok(bytes)
}

/// Decoded bytes, either packed RGB8 or visible Y, U, V rows.
/// In both cases format describes the original decoder frame.
pub struct Output {
    pub width: u32,
    pub height: u32,
    pub bytes: Vec<u8>,
    pub color: Nclx,
    pub format: Format,
}

impl Output {
    /// Call for planar output only.
    pub fn into_planar(self) -> PlanarImage {
        PlanarImage {
            width: self.width,
            height: self.height,
            source_color: self.color,
            format: self.format,
            bytes: self.bytes,
        }
    }

    /// Call for RGB8 output only.
    pub fn into_rgb(self) -> Image {
        Image {
            width: self.width,
            height: self.height,
            source_color: self.color,
            rgb: self.bytes,
        }
    }
}

/// The all-unspecified full-range tuple is libheif's undefined sentinel.
pub fn source_color(container: Option<Nclx>, bitstream: Nclx) -> Nclx {
    container
        .filter(|p| (p.primaries, p.transfer, p.matrix, p.full_range) != (2, 2, 2, true))
        .unwrap_or(bitstream)
}

pub fn render(
    planes: &impl Planes,
    width: u32,
    height: u32,
    color: Nclx,
    planar: bool,
) -> Result<Output, PixelError> {
    render_format(planes, width, height, color, planar, Format::I420)
}

/// Convert a live frame or copy its visible planes in Y, U, V order.
/// The packed planar representation uses little-endian words for 10 or 12 bits.
pub fn render_format(
    planes: &impl Planes,
    width: u32,
    height: u32,
    color: Nclx,
    planar: bool,
    format: Format,
) -> Result<Output, PixelError> {
    if width == 0 || height == 0 || width.checked_mul(height).ok_or(PixelError::Limit)? > MAX_PIXELS
    {
        return Err(PixelError::Limit);
    }
    let (w, h) = (width as usize, height as usize);
    let bytes = if planar {
        PlaneView::new(planes, width, height, color, format).packed_bytes()?
    } else {
        color::rgb(planes, w, h, color, format)?
    };
    Ok(Output {
        width,
        height,
        bytes,
        color,
        format,
    })
}

pub fn color_kernel() -> &'static str {
    #[cfg(all(target_arch = "aarch64", target_endian = "little"))]
    if std::arch::is_aarch64_feature_detected!("neon") {
        return "neon";
    }
    if color::vectorized() {
        "avx2"
    } else {
        "scalar"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[cfg(all(
        feature = "prefault",
        target_os = "linux",
        any(target_arch = "x86_64", target_arch = "aarch64")
    ))]
    fn page_advice_excludes_partial_pages() {
        let data = vec![0u8; 512 * 1024];
        let ptr = data.as_ptr();
        let page = crate::complete_page_range(ptr, data.len()).unwrap();
        let aligned = ptr.wrapping_add(page.start);
        let len = (1usize..=16)
            .map(|bits| 1 << bits)
            .find(|&n| crate::complete_page_range(aligned, n).is_some())
            .unwrap();
        assert!(crate::complete_page_range(aligned, len - 1).is_none());
        assert_eq!(crate::complete_page_range(aligned, len), Some(0..len));
        let start = aligned.wrapping_add(1);
        assert!(crate::complete_page_range(start, 2 * len - 2).is_none());
        assert_eq!(
            crate::complete_page_range(start, 3 * len - 2),
            Some(len - 1..2 * len - 1)
        );
    }

    #[test]
    fn packed_lengths_use_visible_dimensions_and_round_chroma_up() {
        for (format, len) in [
            (Format::I400, 15),
            (Format::I400p10, 30),
            (Format::I400p12, 30),
            (Format::I420, 27),
            (Format::I420p10, 54),
            (Format::I420p12, 54),
            (Format::I422, 33),
            (Format::I422p10, 66),
            (Format::I422p12, 66),
            (Format::I444, 45),
            (Format::I444p10, 90),
            (Format::I444p12, 90),
        ] {
            assert_eq!(PlanarInfo::required_bytes(5, 3, format), Some(len));
            assert_eq!(
                PlanarInfo::required_bytes(1, 1, format),
                Some(format.bytes_per_sample() * format.plane_count())
            );
        }
        for (w, h) in [(0, 1), (1, 0), (MAX_PIXELS + 1, 1), (u32::MAX, 2)] {
            assert_eq!(PlanarInfo::required_bytes(w, h, Format::I400), None);
        }
        assert_eq!(
            PlanarInfo::required_bytes(1, MAX_PIXELS, Format::I444p10),
            Some(MAX_PIXELS as usize * 6)
        );
    }

    #[test]
    fn short_output_is_rejected_before_reading_any_row() {
        struct Unreadable;
        impl Planes for Unreadable {
            fn row(&self, _: usize, _: usize) -> &[u8] {
                panic!("output must be checked before copying")
            }
        }
        let view = PlaneView::new(&Unreadable, 5, 3, ENCODE_COLOR, Format::I422p10);
        let mut buf = [42; 65];
        assert!(matches!(
            view.copy_into(&mut buf),
            Err(PixelError::OutputTooSmall { required: 66 })
        ));
        assert_eq!(buf, [42; 65]);
    }

    #[test]
    fn malformed_rows_fail_in_both_packed_paths() {
        struct ShortRow;
        impl Planes for ShortRow {
            fn row(&self, _: usize, _: usize) -> &[u8] {
                &[0]
            }
        }
        let view = PlaneView::new(&ShortRow, 1, 1, ENCODE_COLOR, Format::I400p10);
        assert!(matches!(
            view.copy_into(&mut [0; 2]),
            Err(PixelError::Layout)
        ));
        assert!(matches!(
            render_format(&ShortRow, 1, 1, ENCODE_COLOR, true, Format::I400p10),
            Err(PixelError::Layout)
        ));
    }
}
