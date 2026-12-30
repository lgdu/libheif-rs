// SPDX-License-Identifier: LGPL-3.0-or-later
//! One native context per description, stream and playback pass. The only
//! legal transition from draining is EOF. Replays start with a fresh context.
use crate::{DecodeError, DecoderBackend, DecoderInfo, Format, PlanarImage, PlaneView};
use heif_core::Nclx;
use heif_pixels::{PlanarInfo, Planes};
use std::ffi::{CStr, c_char, c_int, c_void};
use std::marker::PhantomData;
use std::ptr::{self, NonNull};

type Result<T> = std::result::Result<T, DecodeError>;

#[repr(C)]
struct Picture {
    planes: [*const u8; 3],
    stride: [c_int; 3],
    width: c_int,
    height: c_int,
    depth: c_int,
    chroma: c_int,
    primaries: c_int,
    transfer: c_int,
    matrix: c_int,
    full: c_int,
    key: c_int,
    tag: i64,
    #[cfg(heif_jpeg)]
    ink: c_int,
}

unsafe extern "C" {
    #[cfg_attr(heif_av1, link_name = "heif_rs_av1_alt_info")]
    #[cfg_attr(heif_jpeg, link_name = "heif_rs_jpeg_alt_info")]
    #[cfg_attr(not(any(heif_av1, heif_jpeg)), link_name = "heif_rs_hevc_alt_info")]
    fn info(aom: c_int, version: c_int) -> *const c_char;
    #[cfg_attr(heif_av1, link_name = "heif_rs_av1_alt_open")]
    #[cfg_attr(heif_jpeg, link_name = "heif_rs_jpeg_alt_open")]
    #[cfg_attr(not(any(heif_av1, heif_jpeg)), link_name = "heif_rs_hevc_alt_open")]
    fn open(aom: c_int, threads: c_int, limit: u32) -> *mut c_void;
    #[cfg_attr(heif_av1, link_name = "heif_rs_av1_alt_close")]
    #[cfg_attr(heif_jpeg, link_name = "heif_rs_jpeg_alt_close")]
    #[cfg_attr(not(any(heif_av1, heif_jpeg)), link_name = "heif_rs_hevc_alt_close")]
    fn close(ctx: *mut c_void);
    #[cfg_attr(heif_av1, link_name = "heif_rs_av1_alt_send")]
    #[cfg_attr(heif_jpeg, link_name = "heif_rs_jpeg_alt_send")]
    #[cfg_attr(not(any(heif_av1, heif_jpeg)), link_name = "heif_rs_hevc_alt_send")]
    fn send(ctx: *mut c_void, bytes: *const u8, len: c_int, tag: i64) -> c_int;
    #[cfg_attr(heif_av1, link_name = "heif_rs_av1_alt_receive")]
    #[cfg_attr(heif_jpeg, link_name = "heif_rs_jpeg_alt_receive")]
    #[cfg_attr(not(any(heif_av1, heif_jpeg)), link_name = "heif_rs_hevc_alt_receive")]
    fn receive(ctx: *mut c_void, out: *mut Picture) -> c_int;
    #[cfg(heif_av1)]
    fn heif_rs_av1_alt_validate(
        ctx: *mut c_void,
        data: *const u8,
        len: usize,
        profile: c_int,
        position: c_int,
    ) -> c_int;
}

pub(super) fn probe(backend: DecoderBackend) -> Option<DecoderInfo> {
    let name = |version| {
        // SAFETY: both values returned by info are static C strings or null.
        unsafe {
            let p = info(i32::from(backend == DecoderBackend::Libaom), version);
            if p.is_null() {
                None
            } else {
                CStr::from_ptr(p).to_str().ok()
            }
        }
    };
    Some(DecoderInfo {
        backend,
        implementation: name(0)?,
        version: name(1)?,
    })
}

pub(crate) struct Decoder {
    backend: DecoderBackend,
    ctx: NonNull<c_void>,
    draining: bool,
}
impl Drop for Decoder {
    fn drop(&mut self) {
        // SAFETY: exactly one owner. No Frame can outlive its decoder.
        unsafe { close(self.ctx.as_ptr()) }
    }
}

impl Decoder {
    pub(crate) fn new(backend: DecoderBackend, threads: u32, limit: u32) -> Result<Self> {
        if !(1..=64).contains(&threads) || !(1..=crate::MAX_PIXELS).contains(&limit) {
            return Err(DecodeError::Limit);
        }
        // SAFETY: only bounded scalar values cross the boundary. A non-null
        // return transfers sole ownership of the allocated context.
        let ctx = NonNull::new(unsafe {
            open(
                i32::from(backend == DecoderBackend::Libaom),
                threads as i32,
                limit,
            )
        })
        .ok_or(DecodeError::Backend(backend))?;
        Ok(Self {
            backend,
            ctx,
            draining: false,
        })
    }

    #[cfg(heif_av1)]
    pub(crate) fn send_av1(
        &mut self,
        data: &[u8],
        index: usize,
        expected: crate::Av1Config,
    ) -> Result<()> {
        // SAFETY: the header parser reads this complete temporal unit synchronously.
        match unsafe {
            heif_rs_av1_alt_validate(
                self.ctx.as_ptr(),
                data.as_ptr(),
                data.len(),
                expected.profile.into(),
                expected.chroma_position.into(),
            )
        } {
            0 => self.packet(data, index),
            -2 => Err(DecodeError::Limit),
            -3 => Err(DecodeError::Unsupported("alternative decoder AV1 layers")),
            _ => Err(DecodeError::Invalid("AV1 sequence header")),
        }
    }

    pub(crate) fn packet(&mut self, data: &[u8], index: usize) -> Result<()> {
        if data.is_empty() || data.len() > 256 << 20 || index >= 1_000_000 || self.draining {
            return Err(DecodeError::Invalid("decoder packet"));
        }
        // SAFETY: data is live during this call. libaom consumes it synchronously
        // and libavcodec receives a padded packet copy. Tag zero is reserved.
        let ret = unsafe {
            send(
                self.ctx.as_ptr(),
                data.as_ptr(),
                data.len() as i32,
                index as i64 + 1,
            )
        };
        if ret != 0 {
            return Err(DecodeError::Backend(self.backend));
        }
        Ok(())
    }

    pub(crate) fn drain(&mut self) -> Result<()> {
        if self.draining {
            return Err(DecodeError::Invalid("decoder drained twice"));
        }
        self.draining = true;
        // SAFETY: a null pointer with length zero is the native EOF signal.
        if unsafe { send(self.ctx.as_ptr(), ptr::null(), 0, 0) } != 0 {
            return Err(DecodeError::Backend(self.backend));
        }
        Ok(())
    }

    /// A missing frame means need-input before drain, or a verified EOF after it.
    pub(crate) fn receive(&mut self) -> Result<Option<Frame<'_>>> {
        // SAFETY: Picture consists exclusively of raw pointers and integers.
        let mut pic: Picture = unsafe { std::mem::zeroed() };
        // SAFETY: live, exclusively owned context, writable C-compatible
        // output. Returned planes borrow the decoder until the next operation.
        match unsafe { receive(self.ctx.as_ptr(), &mut pic) } {
            0 => Ok(Some(Frame {
                pic,
                _owner: PhantomData,
            })),
            1 if !self.draining => Ok(None),
            2 if self.draining => Ok(None),
            _ => Err(DecodeError::Backend(self.backend)),
        }
    }

    pub(crate) fn is_draining(&self) -> bool {
        self.draining
    }

    /// Finish even when an immediate image was delivered before the drain.
    pub(super) fn single(
        mut self,
        size: (u32, u32),
        color: Option<Nclx>,
        format: Format,
        #[cfg(heif_jpeg)] model: crate::ColorModel,
    ) -> Result<PlanarImage> {
        let mut image = None;
        loop {
            if let Some(frame) = self.receive()? {
                if image.is_some() || frame.index()? != 0 || frame.pic.key == 0 {
                    return Err(DecodeError::Invalid("expected one key picture"));
                }
                #[cfg(heif_jpeg)]
                if frame.pic.ink
                    != match model {
                        crate::ColorModel::Cmyk { .. } => 1,
                        crate::ColorModel::Ycck => 2,
                        _ => 0,
                    }
                {
                    return Err(DecodeError::Invalid("JPEG output color model"));
                }
                image = Some(frame.view(size, format, color)?.to_planar()?);
            } else if self.is_draining() {
                #[cfg(heif_jpeg)]
                return image.ok_or(DecodeError::NoOutput);
                #[cfg(not(heif_jpeg))]
                return image.ok_or(DecodeError::Invalid("missing picture"));
            } else {
                self.drain()?
            }
        }
    }
}

pub(crate) struct Frame<'a> {
    pic: Picture,
    _owner: PhantomData<&'a mut Decoder>,
}
impl Frame<'_> {
    pub(crate) fn index(&self) -> Result<usize> {
        usize::try_from(self.pic.tag)
            .ok()
            .and_then(|t| t.checked_sub(1))
            .ok_or(DecodeError::Invalid("decoder sample tag"))
    }
    #[cfg(heif_av1)]
    pub(crate) fn key(&self) -> bool {
        self.pic.key != 0
    }

    pub(crate) fn view(
        &self,
        (w, h): (u32, u32),
        format: Format,
        color: Option<Nclx>,
    ) -> Result<PlaneView<'_>> {
        let f = &self.pic;
        if f.width <= 0
            || f.height <= 0
            || (f.width as u32, f.height as u32) != (w, h)
            || f.chroma != i32::from(format.chroma_id())
            || f.depth != i32::from(format.bit_depth())
        {
            return Err(DecodeError::Invalid("decoded picture layout"));
        }
        PlanarInfo::required_bytes(w, h, format).ok_or(DecodeError::Limit)?;
        for i in 0..format.plane_count() {
            let (len, rows) = self.geometry(i);
            if f.planes[i].is_null()
                || f.stride[i] < len as i32
                || (f.stride[i] as isize).checked_mul(rows as isize).is_none()
            {
                return Err(DecodeError::Invalid("decoder stride"));
            }
        }
        let signal = Nclx {
            primaries: f.primaries as u16,
            transfer: f.transfer as u16,
            matrix: f.matrix as u16,
            full_range: f.full != 0,
        };
        Ok(PlaneView::new(
            self,
            w,
            h,
            heif_pixels::source_color(color, signal),
            format,
        ))
    }
    fn geometry(&self, i: usize) -> (usize, usize) {
        let dx = if i > 0 && matches!(self.pic.chroma, 1 | 2) {
            2
        } else {
            1
        };
        let dy = if i > 0 && self.pic.chroma == 1 { 2 } else { 1 };
        (
            (self.pic.width as usize).div_ceil(dx) * if self.pic.depth > 8 { 2 } else { 1 },
            (self.pic.height as usize).div_ceil(dy),
        )
    }
}
impl Planes for Frame<'_> {
    fn row(&self, i: usize, y: usize) -> &[u8] {
        let (len, rows) = self.geometry(i);
        assert!(i < 3 && (i == 0 || self.pic.chroma != 0) && y < rows);
        assert!(
            !self.pic.planes[i].is_null()
                && self.pic.stride[i] > 0
                && self.pic.stride[i] as usize >= len
        );
        assert!(
            (self.pic.stride[i] as isize)
                .checked_mul(rows as isize)
                .is_some()
        );
        // SAFETY: the native decoder provides positive dimensions and planes
        // matching the indicated chroma and sample size. We checked strides and
        // non-null planes. Its borrow prevents decoder mutation and release.
        unsafe {
            std::slice::from_raw_parts(self.pic.planes[i].add(y * self.pic.stride[i] as usize), len)
        }
    }
}
