// SPDX-License-Identifier: LGPL-3.0-or-later
//! Pixel operations shared by the HEIC and AVIF adapters. Codec adapters
//! keep ownership of their native picture while rows are being consumed.
use heif_core::Nclx;

mod color;
mod encode;
pub use encode::{ENCODE_COLOR, EncodeMode, pad_luma, prepare_420, prepare_planar, rgb_to_gbr};
mod i420;
pub use i420::{I420, i420_kernel, rgb_to_i420, rgb_to_i420_padded};

/// Shared ceiling for a decoded picture before any container crop.
pub const MAX_PIXELS: u32 = 142_606_336;

/// Storage of a luma plane, optionally followed by U and V planes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    /// 8-bit monochrome.
    I400,
    /// 10-bit monochrome, one 16-bit word per sample.
    I400p10,
    /// 8-bit 4:2:0.
    I420,
    /// 10-bit 4:2:0, one 16-bit word per sample.
    I420p10,
    /// 8-bit 4:2:2.
    I422,
    /// 10-bit 4:2:2, one 16-bit word per sample.
    I422p10,
    /// 8-bit 4:4:4.
    I444,
    /// 10-bit 4:4:4, one 16-bit word per sample.
    I444p10,
}

impl Format {
    /// Chroma format identifier shared by the encoders and the HEVC SPS.
    pub fn chroma_id(self) -> u8 {
        match self {
            Self::I400 | Self::I400p10 => 0,
            Self::I420 | Self::I420p10 => 1,
            Self::I422 | Self::I422p10 => 2,
            Self::I444 | Self::I444p10 => 3,
        }
    }

    pub fn bit_depth(self) -> u8 {
        match self {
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
            Self::I400 | Self::I400p10 => 1,
            _ => 3,
        }
    }

    /// Horizontal subsampling factor. Round up when computing chroma width.
    pub fn chroma_divisor(self) -> usize {
        match self {
            Self::I420 | Self::I420p10 | Self::I422 | Self::I422p10 => 2,
            _ => 1,
        }
    }

    /// Vertical subsampling factor. Round up when computing chroma height.
    pub fn chroma_divisor_y(self) -> usize {
        match self {
            Self::I420 | Self::I420p10 => 2,
            _ => 1,
        }
    }
}

// Large, newly allocated outputs usually fault once per page as the pixel
// loop advances. Linux 5.14+ can populate the same writable pages in one call.
// This advice changes neither the mapping policy nor the initialized length.
// On older kernels, unsupported mappings or errors, ordinary stores fault in
// any pages still needed. Small outputs use the ordinary path throughout.
#[cfg(all(feature = "prefault", target_os = "linux", target_arch = "x86_64"))]
fn prepare_pages(bytes: &mut [std::mem::MaybeUninit<u8>]) {
    if bytes.len() >= 1024 * 1024 {
        populate_pages(bytes);
    }
}

// Encoder staging buffers tend to be smaller, and the entire image is
// written before entering the codec. Include medium-sized buffers there.
#[cfg(all(feature = "prefault", target_os = "linux", target_arch = "x86_64"))]
fn populate_pages(bytes: &mut [std::mem::MaybeUninit<u8>]) {
    use std::ffi::{c_int, c_void};
    unsafe extern "C" {
        fn madvise(addr: *mut c_void, length: usize, advice: c_int) -> c_int;
    }
    const MADV_POPULATE_WRITE: c_int = 23;
    const PAGE: usize = 4096; // Linux x86-64 base page size
    if bytes.len() < 128 * 1024 {
        return;
    }
    let skip = bytes.as_ptr().align_offset(PAGE);
    let Some(pages) = bytes.get_mut(skip..) else {
        return;
    };
    let len = pages.len() / PAGE * PAGE;
    // SAFETY: the page-aligned span lies wholly in the exclusive allocation.
    // No allocator metadata or neighbouring objects share the advised pages.
    // We still initialize every output byte before exposing it to the caller.
    unsafe {
        madvise(pages.as_mut_ptr().cast(), len, MADV_POPULATE_WRITE);
    }
}

/// A single live YUV picture. Return only visible, initialized rows as
/// bytes. 10-bit samples occupy the low bits of native-endian u16 words.
pub trait Planes {
    fn row(&self, plane: usize, row: usize) -> &[u8];
}

/// Read-only native samples, valid only inside the decoder callback.
///
/// Rows omit stride padding. A 10-bit sample occupies the low ten bits of
/// a **native-endian** word. Read it with `u16::from_ne_bytes`. For owned,
/// little-endian storage use the decoder's `decode_planar` instead.
pub struct PlaneView<'a> {
    planes: &'a dyn Planes,
    width: u32,
    height: u32,
    color: Nclx,
    format: Format,
}

impl<'a> PlaneView<'a> {
    /// For codec adapters, after validating all plane extents.
    #[doc(hidden)]
    pub fn new(
        planes: &'a dyn Planes,
        width: u32,
        height: u32,
        color: Nclx,
        format: Format,
    ) -> Self {
        assert!(width > 0 && height > 0 && width <= MAX_PIXELS / height);
        Self {
            planes,
            width,
            height,
            color,
            format,
        }
    }

    pub fn width(&self) -> u32 {
        self.width
    }

    pub fn height(&self) -> u32 {
        self.height
    }

    pub fn source_color(&self) -> Nclx {
        self.color
    }

    pub fn format(&self) -> Format {
        self.format
    }

    /// The width and height of the requested plane, in samples.
    pub fn dimensions(&self, plane: usize) -> Option<(usize, usize)> {
        let (w, h) = (self.width as usize, self.height as usize);
        match plane {
            0 => Some((w, h)),
            i if i < self.format.plane_count() => Some((
                w.div_ceil(self.format.chroma_divisor()),
                h.div_ceil(self.format.chroma_divisor_y()),
            )),
            _ => None,
        }
    }

    /// Number of visible bytes across all planes, excluding padding.
    pub fn byte_len(&self) -> usize {
        let mut pixels = self.width as usize * self.height as usize;
        if let Some((cw, ch)) = self.dimensions(1) {
            pixels += 2 * cw * ch;
        }
        pixels * self.format.bytes_per_sample()
    }

    /// Visible row of plane 0 (Y), 1 (U), or 2 (V). Invalid indices return
    /// `None` without accessing the backend. Monochrome has only plane 0.
    pub fn row(&self, plane: usize, row: usize) -> Option<&'a [u8]> {
        let (width, height) = self.dimensions(plane)?;
        if row >= height {
            return None;
        }
        let bytes = self.planes.row(plane, row);
        (bytes.len() == width * self.format.bytes_per_sample()).then_some(bytes)
    }
}

#[derive(Debug)]
pub enum PixelError {
    Limit,
    UnsupportedMatrix,
    Layout,
}

/// Tightly packed, top-down RGB8. The color description identifies the
/// source YCbCr signal. No display-profile transform is applied.
#[derive(Debug)]
pub struct Image {
    pub width: u32,
    pub height: u32,
    pub source_color: Nclx,
    pub rgb: Vec<u8>,
}

/// Visible Y, then U and V if present, tightly packed in top-down rows.
/// 4:2:2 halves chroma width and 4:2:0 halves both dimensions, rounding up.
/// 10-bit samples occupy the low bits of little-endian u16 words.
#[derive(Debug)]
pub struct PlanarImage {
    pub width: u32,
    pub height: u32,
    pub source_color: Nclx,
    pub format: Format,
    pub bytes: Vec<u8>,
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
/// The packed planar representation uses little-endian words for 10 bits.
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
        let mut pixels = Vec::new();
        let view = PlaneView::new(planes, width, height, color, format);
        let bytes = format.bytes_per_sample();
        let len = view.byte_len();
        pixels
            .try_reserve_exact(len)
            .map_err(|_| PixelError::Limit)?;
        for i in 0..format.plane_count() {
            let (width, height) = view.dimensions(i).ok_or(PixelError::Layout)?;
            for y in 0..height {
                let row = planes.row(i, y);
                if row.len() != bytes * width {
                    return Err(PixelError::Layout);
                }
                #[cfg(all(feature = "prefault", target_os = "linux", target_arch = "x86_64"))]
                if i == 0 && y == 0 {
                    prepare_pages(&mut pixels.spare_capacity_mut()[..len]);
                }
                if cfg!(target_endian = "big") && bytes == 2 {
                    for word in row.chunks_exact(2) {
                        pixels.extend_from_slice(&[word[1], word[0]]);
                    }
                } else {
                    pixels.extend_from_slice(row);
                }
            }
        }
        pixels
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
    if color::vectorized() {
        "avx2"
    } else {
        "scalar"
    }
}
