// SPDX-License-Identifier: LGPL-3.0-or-later
use crate::{Av1Config, DecodeError, MAX_PIXELS};
use heif_core::{Nclx, PrimaryItem};
use heif_pixels::Format;
use std::ffi::{c_int, c_void};

#[repr(C)]
#[derive(Default)]
pub struct Timing {
    pub ns: u64,
    pub calls: u64,
}

#[repr(C)]
struct Frame {
    planes: [*const u8; 3],
    stride: [isize; 2],
    width: c_int,
    height: c_int,
    depth: c_int,
    is_444: c_int,
    chroma_position: c_int,
    primaries: c_int,
    transfer: c_int,
    matrix: c_int,
    full_range: c_int,
}

unsafe extern "C" {
    fn heif_rs_frame(
        bytes: *const u8,
        size: usize,
        threads: c_int,
        limit: u32,
        visit: unsafe extern "C" fn(*mut c_void, *const Frame),
        state: *mut c_void,
        timing: *mut Timing,
    ) -> c_int;
    #[cfg(feature = "bench")]
    fn dav1d_version() -> *const std::ffi::c_char;
}

#[cfg(feature = "bench")]
pub fn version() -> &'static str {
    // SAFETY: dav1d returns a process-lifetime, NUL-terminated version string.
    unsafe { std::ffi::CStr::from_ptr(dav1d_version()) }
        .to_str()
        .unwrap_or("unknown")
}

pub use heif_pixels::Output;

struct Request {
    width: u32,
    height: u32,
    color: Option<Nclx>,
    expected: Av1Config,
    planar: bool,
    result: Result<Output, DecodeError>,
}

pub(super) fn decode(
    packet: &[u8],
    item: &PrimaryItem<'_>,
    expected: Av1Config,
    threads: u32,
    planar: bool,
    timing: Option<&mut Timing>,
) -> Result<Output, DecodeError> {
    let mut state = Request {
        width: item.width,
        height: item.height,
        color: item.color,
        expected,
        planar,
        result: Err(DecodeError::Codec),
    };
    let meter = timing.map_or(std::ptr::null_mut(), std::ptr::from_mut);
    // SAFETY: the packet, state and optional timing object are live until
    // heif_rs_frame returns. It calls visit synchronously on this thread
    // and closes dav1d (including all worker threads) before returning.
    let status = unsafe {
        heif_rs_frame(
            packet.as_ptr(),
            packet.len(),
            threads as c_int,
            MAX_PIXELS,
            visit,
            std::ptr::from_mut(&mut state).cast(),
            meter,
        )
    };
    if status > 0 {
        return Err(DecodeError::Unsupported("AV1 picture layout"));
    }
    if status < 0 {
        return Err(DecodeError::Codec);
    }
    state.result
}

unsafe extern "C" fn visit(state: *mut c_void, frame: *const Frame) {
    // SAFETY: this is the one synchronous callback from heif_rs_frame.
    // The picture remains referenced throughout conversion. Only owned
    // output and plain metadata can escape through Request.
    let (req, f) = unsafe { (&mut *state.cast::<Request>(), &*frame) };
    req.result = convert(f, req);
}

// Only constructed for validated pictures in the callback. Rows exclude
// padding, which may be uninitialized. Lifetimes never extend past the visit.
struct Planes<'a> {
    frame: &'a Frame,
    row_bytes: [usize; 2],
    rows: [usize; 2],
}

impl heif_pixels::Planes for Planes<'_> {
    fn row(&self, plane: usize, row: usize) -> &[u8] {
        let chroma = usize::from(plane != 0);
        assert!(row < self.rows[chroma]);
        let ptr = self.frame.planes[plane];
        let offset = row * self.frame.stride[chroma] as usize;
        // SAFETY: dav1d owns this live picture through the callback. convert
        // checked the actual layout, pointers, byte strides and extent arithmetic.
        // 10-bit samples are native-endian words with the low 10 bits in use.
        unsafe { std::slice::from_raw_parts(ptr.add(offset), self.row_bytes[chroma]) }
    }
}

fn convert(f: &Frame, req: &Request) -> Result<Output, DecodeError> {
    if f.width <= 0 || f.height <= 0 || f.width as u32 != req.width || f.height as u32 != req.height
    {
        return Err(DecodeError::Invalid("coded dimensions"));
    }
    let format = match (f.depth, f.is_444) {
        (8, 0) => Format::I420,
        (10, 0) => Format::I420p10,
        (8, 1) => Format::I444,
        (10, 1) => Format::I444p10,
        _ => return Err(DecodeError::Unsupported("AV1 picture layout")),
    };
    // AV1 only signals chroma_sample_position for subsampled 4:2:0.
    if format != req.expected.format
        || (f.is_444 == 0 && f.chroma_position != i32::from(req.expected.chroma_position))
    {
        return Err(DecodeError::Invalid("av1C and coded format"));
    }
    let (w, h) = (req.width as usize, req.height as usize);
    let bytes = format.bytes_per_sample();
    let scale = format.chroma_divisor();
    let row_bytes = [w * bytes, w.div_ceil(scale) * bytes];
    let rows = [h, h.div_ceil(scale)];
    if f.planes.iter().any(|p| p.is_null())
        || (0..2).any(|i| {
            f.stride[i] < row_bytes[i] as isize
                || f.stride[i] % bytes as isize != 0
                || f.stride[i].checked_mul(rows[i] as isize).is_none()
        })
    {
        return Err(DecodeError::Invalid("plane layout"));
    }
    let color = heif_pixels::source_color(
        req.color,
        Nclx {
            primaries: f.primaries as u16,
            transfer: f.transfer as u16,
            matrix: f.matrix as u16,
            full_range: f.full_range != 0,
        },
    );
    let planes = Planes {
        frame: f,
        row_bytes,
        rows,
    };
    heif_pixels::render_format(&planes, req.width, req.height, color, req.planar, format).map_err(
        |e| match e {
            heif_pixels::PixelError::Limit => DecodeError::Limit,
            heif_pixels::PixelError::UnsupportedMatrix => DecodeError::Unsupported("color matrix"),
            heif_pixels::PixelError::Layout => DecodeError::Invalid("plane layout"),
        },
    )
}
