// SPDX-License-Identifier: LGPL-3.0-or-later
use crate::{DecodeError, MAX_PIXELS, color};
use heif_core::{Nclx, PrimaryItem};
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

pub struct Output {
    pub width: u32,
    pub height: u32,
    pub bytes: Vec<u8>,
    pub color: Nclx,
}

struct Request {
    width: u32,
    height: u32,
    color: Option<Nclx>,
    planar: bool,
    result: Result<Output, DecodeError>,
}

pub fn decode(
    packet: &[u8],
    item: &PrimaryItem<'_>,
    threads: u32,
    planar: bool,
    timing: Option<&mut Timing>,
) -> Result<Output, DecodeError> {
    let mut state = Request {
        width: item.width,
        height: item.height,
        color: item.color,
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
pub(crate) struct Planes<'a>(&'a Frame);

impl Planes<'_> {
    pub fn row(&self, plane: usize, row: usize) -> &[u8] {
        let chroma = usize::from(plane != 0);
        let width = (self.0.width as usize + chroma) >> chroma;
        let height = (self.0.height as usize + chroma) >> chroma;
        assert!(row < height);
        let ptr = self.0.planes[plane];
        let offset = row * self.0.stride[chroma] as usize;
        // SAFETY: dav1d guarantees a live 8-bit I420 image, and convert
        // checked the strides, pointer presence and extent arithmetic.
        unsafe { std::slice::from_raw_parts(ptr.add(offset), width) }
    }
}

fn convert(f: &Frame, req: &Request) -> Result<Output, DecodeError> {
    if f.width <= 0 || f.height <= 0 || f.width as u32 != req.width || f.height as u32 != req.height
    {
        return Err(DecodeError::Invalid("coded dimensions"));
    }
    let (w, h) = (req.width as usize, req.height as usize);
    if f.planes.iter().any(|p| p.is_null())
        || f.stride[0] < w as isize
        || f.stride[1] < w.div_ceil(2) as isize
        || f.stride.iter().any(|s| s.checked_mul(h as isize).is_none())
    {
        return Err(DecodeError::Invalid("plane layout"));
    }
    // The all-unspecified, full-range tuple is libheif's undefined
    // sentinel. In that case keep the sequence header's description.
    let color = req
        .color
        .filter(|p| (p.primaries, p.transfer, p.matrix, p.full_range) != (2, 2, 2, true))
        .unwrap_or(Nclx {
            primaries: f.primaries as u16,
            transfer: f.transfer as u16,
            matrix: f.matrix as u16,
            full_range: f.full_range != 0,
        });
    let planes = Planes(f);
    let mut bytes = Vec::new();
    if req.planar {
        bytes
            .try_reserve_exact(w * h + 2 * w.div_ceil(2) * h.div_ceil(2))
            .map_err(|_| DecodeError::Limit)?;
        for i in 0..3 {
            let rows = if i == 0 { h } else { h.div_ceil(2) };
            for y in 0..rows {
                bytes.extend_from_slice(planes.row(i, y));
            }
        }
    } else {
        bytes = color::rgb(&planes, w, h, color)?;
    }
    Ok(Output {
        width: req.width,
        height: req.height,
        bytes,
        color,
    })
}
