// SPDX-License-Identifier: LGPL-3.0-or-later
//! Supply the final HEVC picture storage through libde265's public allocator.
//! The decoder never owns the Vec. Only compact it after the native context
//! has been destroyed, including the worker threads and all queued pictures.
use super::{Channel, Context, Picture, Timing, de265_get_bits_per_pixel, native};
use crate::{DecodeError, Format, MAX_PIXELS, PlanarImage, PlanarInfo, prepare_coded};
use heif_core::{Nclx, PrimaryItem};
use std::{
    ffi::{c_int, c_void},
    ptr,
    sync::Mutex,
    time::Instant,
};

#[repr(C)]
struct Spec {
    format: c_int,
    width: c_int,
    height: c_int,
    alignment: c_int,
    crop_left: c_int,
    crop_right: c_int,
    crop_top: c_int,
    crop_bottom: c_int,
    visible_width: c_int,
    visible_height: c_int,
}

type Image = *mut c_void;
#[repr(C)]
#[derive(Clone, Copy)]
struct Allocator {
    get: unsafe extern "C" fn(Context, *mut Spec, Image, *mut c_void) -> c_int,
    release: unsafe extern "C" fn(Context, Image, *mut c_void),
}

unsafe extern "C" {
    fn de265_init() -> c_int;
    fn de265_free() -> c_int;
    fn de265_get_version_number() -> u32;
    fn de265_set_image_allocation_functions(ctx: Context, api: *mut Allocator, user: *mut c_void);
    fn de265_get_default_image_allocation_functions() -> *const Allocator;
    fn de265_set_image_plane(
        img: Image,
        c: c_int,
        mem: *mut c_void,
        stride: c_int,
        user: *mut c_void,
    );
    fn de265_get_image_plane_user_data(img: Picture, c: c_int) -> *mut c_void;
}

#[derive(Default)]
struct State {
    output: Vec<u8>,
    callback_ns: u64,
}

struct Slot {
    format: Format,
    visible: usize,
    default: Allocator,
    timed: bool,
    state: Mutex<State>,
}

// libde265 1.0.15 rounds each stride to 16 samples and can overread
// another 16 bytes per plane. Match its default geometry for the SAO copy.
const ALIGN: usize = 16;
#[derive(Default, Clone, Copy)]
struct Plane {
    offset: usize,
    stride: usize,
}

fn layout(spec: &Spec, format: Format) -> Option<([Plane; 3], usize)> {
    let w = usize::try_from(spec.width).ok()?;
    let h = usize::try_from(spec.height).ok()?;
    if spec.alignment != ALIGN as c_int
        || spec.format != 1 + c_int::from(format.chroma_id())
        || spec.crop_left != 0
        || spec.crop_top != 0
        || w == 0
        || h == 0
        || w % 2 != 0
        || h % 2 != 0
        || w.checked_mul(h)? > MAX_PIXELS as usize
    {
        return None;
    }
    let mut planes = [Plane::default(); 3];
    let mut total = 0usize;
    for (i, plane) in planes[..format.plane_count()].iter_mut().enumerate() {
        let width = if i == 0 {
            w
        } else {
            w / format.chroma_divisor()
        };
        let rows = if i == 0 {
            h
        } else {
            h / format.chroma_divisor_y()
        };
        let stride = width.checked_next_multiple_of(ALIGN)?.checked_mul(2)?;
        c_int::try_from(stride).ok()?;
        *plane = Plane {
            offset: total,
            stride,
        };
        total = total
            .checked_add(rows.checked_mul(stride)?)?
            .checked_add(ALIGN)?;
    }
    Some((planes, total.checked_add(ALIGN - 1)?))
}

impl Slot {
    unsafe fn supply(&self, spec: &Spec, img: Image, user: *mut c_void) -> Option<()> {
        let (planes, capacity) = layout(spec, self.format)?;
        // Skip disproportionate storage for narrow images or heavy crops.
        if capacity > self.visible.saturating_add(self.visible / 4) {
            return None;
        }
        for c in 0..self.format.plane_count() {
            // SAFETY: get_buffer runs with a live image and its SPS installed.
            let depth = unsafe { de265_get_bits_per_pixel(img, c as c_int) };
            if depth != c_int::from(self.format.bit_depth()) {
                return None;
            }
        }
        let mut state = self.state.lock().ok()?;
        if state.output.capacity() != 0 {
            return None; // A second simultaneous picture must never alias this one.
        }
        state.output = crate::rgba::zeroed_storage(capacity)?;
        // Expose only the compacted prefix once the decoder has completed.
        state.output.clear();
        let base = state.output.as_mut_ptr();
        let skip = base.align_offset(ALIGN);
        for (i, plane) in planes.iter().enumerate() {
            // SAFETY: every plane and its trailing guard lie in the reserved
            // buffer including skip (at most ALIGN-1). The C API takes bytes.
            // As in libde265's default allocator, unused mono planes are null.
            unsafe {
                let mem = if plane.stride == 0 {
                    ptr::null_mut()
                } else {
                    base.add(skip + plane.offset).cast()
                };
                de265_set_image_plane(img, i as c_int, mem, plane.stride as c_int, user);
            }
        }
        Some(())
    }

    fn finish_callback(&self, start: Option<Instant>) {
        if let Some(start) = start {
            if let Ok(mut state) = self.state.lock() {
                state.callback_ns = state
                    .callback_ns
                    .saturating_add(start.elapsed().as_nanos() as u64);
            }
        }
    }
}

unsafe extern "C" fn get(ctx: Context, spec: *mut Spec, img: Image, user: *mut c_void) -> c_int {
    // SAFETY: decode keeps the cookie alive until after de265_free_decoder.
    let slot = unsafe { &*user.cast::<Slot>() };
    let start = slot.timed.then(Instant::now);
    // SAFETY: libde265 supplies the image and allocation spec for this call.
    let ours = unsafe { slot.supply(&*spec, img, user) }.is_some();
    slot.finish_callback(start);
    if ours {
        1
    } else {
        // SAFETY: no planes were installed on failure. Default allocations
        // carry null plane user data, so release can distinguish them.
        unsafe { (slot.default.get)(ctx, spec, img, ptr::null_mut()) }
    }
}

unsafe extern "C" fn release(ctx: Context, img: Image, user: *mut c_void) {
    // SAFETY: cookie and image remain live during release. SAO swaps the
    // per-plane cookie and allocation functions along with the pixel data.
    let slot = unsafe { &*user.cast::<Slot>() };
    let start = slot.timed.then(Instant::now);
    // SAFETY: every image has a luma plane.
    let ours = unsafe { de265_get_image_plane_user_data(img, 0) == user };
    slot.finish_callback(start);
    if !ours {
        // SAFETY: only images delegated to the default allocator reach here.
        unsafe { (slot.default.release)(ctx, img, ptr::null_mut()) };
    }
}

#[derive(Clone, Copy, Default)]
struct Rows {
    offset: usize,
    stride: usize,
    visible: usize,
    count: usize,
}

// Capture only offsets while the queued picture is still valid. The codec
// may have returned an ordinary native picture even with our hooks installed.
fn regions(channels: &[Channel], bytes: &Vec<u8>) -> Option<[Rows; 3]> {
    let mut rows = [Rows::default(); 3];
    let mut end = 0;
    for (slot, ch) in rows.iter_mut().zip(channels) {
        let offset = ch.start.addr().checked_sub(bytes.as_ptr().addr())?;
        if offset < end || ch.row_bytes > ch.stride {
            return None;
        }
        end = offset
            .checked_add(ch.stride.checked_mul(ch.rows.checked_sub(1)?)?)?
            .checked_add(ch.row_bytes)?;
        if end > bytes.capacity() {
            return None;
        }
        *slot = Rows {
            offset,
            stride: ch.stride,
            visible: ch.row_bytes,
            count: ch.rows,
        };
    }
    Some(rows)
}

enum ResultFrame {
    Owned([Rows; 3], Nclx),
    Copied(PlanarImage),
}

// SAFETY: planes must describe initialized samples validated by regions
// against this allocation. The decoder must no longer access the storage.
unsafe fn compact(mut bytes: Vec<u8>, planes: [Rows; 3]) -> Vec<u8> {
    let base = bytes.as_mut_ptr();
    let mut dst = 0;
    for p in planes {
        // SAFETY: regions checked the complete source extents in order,
        // with stride >= visible. The destination never advances past the
        // next unread row. copy handles overlap, including small padding.
        unsafe {
            if p.stride == p.visible {
                let len = p.visible * p.count;
                if dst != p.offset && len != 0 {
                    ptr::copy(base.add(p.offset), base.add(dst), len);
                }
                dst += len;
            } else {
                for row in 0..p.count {
                    ptr::copy(
                        base.add(p.offset + row * p.stride),
                        base.add(dst),
                        p.visible,
                    );
                    dst += p.visible;
                }
            }
        }
    }
    // SAFETY: only initialized visible bytes are now in the packed prefix.
    unsafe { bytes.set_len(dst) };
    bytes
}

// Each decoder takes its own reference to libde265's global lookup tables.
// Keep one extra reference across the gap between the two decoder lifetimes,
// avoiding a second initialization without keeping either decoder alive.
struct Library<'a>(Option<&'a mut Timing>);

impl Drop for Library<'_> {
    fn drop(&mut self) {
        // SAFETY: constructed only after a successful explicit de265_init.
        // Both decoder contexts are dropped before releasing this reference.
        native(&mut self.0, || unsafe { de265_free() });
    }
}

pub(crate) fn decode_pair(
    color: PrimaryItem<'_>,
    alpha: PrimaryItem<'_>,
    threads: u32,
    mut timing: Option<&mut Timing>,
) -> Result<(PlanarImage, PlanarImage), DecodeError> {
    // SAFETY: libde265 permits nested initialization and pairs each
    // successful call with one free, including on early return or panic.
    super::check(native(&mut timing, || unsafe { de265_init() }))?;
    let mut library = Library(timing);
    let color = decode(color, threads, library.0.as_deref_mut())?;
    let alpha = decode(alpha, threads, library.0.as_deref_mut())?;
    Ok((color, alpha))
}

fn decode(
    item: PrimaryItem<'_>,
    threads: u32,
    mut timing: Option<&mut Timing>,
) -> Result<PlanarImage, DecodeError> {
    let timed = timing.is_some();
    let (mut decoder, area, format) = prepare_coded(&item, threads, timing.as_deref_mut())?;
    // SAFETY: the version and static default allocator are process-wide.
    let default = native(&mut decoder.timer, || unsafe {
        if cfg!(target_endian = "big")
            || format.bit_depth() == 8
            || de265_get_version_number() < 0x01001500
        {
            None
        } else {
            de265_get_default_image_allocation_functions()
                .as_ref()
                .copied()
        }
    });
    let Some(default) = default else {
        return Ok(decoder.finish(&item, area, format, |pic| pic.view().to_planar())??);
    };
    let slot = Slot {
        format,
        visible: PlanarInfo::required_bytes(area.width, area.height, format)
            .ok_or(DecodeError::Limit)?,
        default,
        timed,
        state: Mutex::new(State::default()),
    };
    let mut api = Allocator { get, release };
    // Keep decoder destruction before the cookie even if unwinding.
    let mut decoder = decoder;
    let cookie = ptr::from_ref(&slot).cast_mut().cast();
    // SAFETY: libde265 copies the functions. slot is stationary until
    // finish consumes and drops decoder, including any remaining pictures.
    native(&mut decoder.timer, || unsafe {
        de265_set_image_allocation_functions(decoder.ctx.as_ptr(), &mut api, cookie);
    });
    let frame = decoder.finish(&item, area, format, |pic| {
        let state = slot.state.lock().map_err(|_| DecodeError::Codec)?;
        let channels = &pic.channels[..pic.format.plane_count()];
        match regions(channels, &state.output) {
            Some(rows) => Ok(ResultFrame::Owned(rows, pic.color)),
            None => pic
                .view()
                .to_planar()
                .map(ResultFrame::Copied)
                .map_err(DecodeError::from),
        }
    })??;
    let state = slot.state.into_inner().map_err(|_| DecodeError::Codec)?;
    if let Some(timer) = timing {
        // The callback executes inside de265_decode or de265_free_decoder.
        // Restore allocator and setup work to the measured Rust interval.
        timer.ns = timer
            .ns
            .checked_sub(state.callback_ns)
            .ok_or(DecodeError::Codec)?;
    }
    match frame {
        ResultFrame::Copied(image) => Ok(image),
        ResultFrame::Owned(rows, source_color) => Ok(PlanarImage {
            width: area.width,
            height: area.height,
            source_color,
            format,
            // SAFETY: the rows belong to this slot, which retains its
            // original allocation. finish already freed the decoder.
            bytes: unsafe { compact(state.output, rows) },
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn aligned_strides_guards_and_mono_planes() {
        let mut spec = Spec {
            format: 2,
            width: 640,
            height: 360,
            alignment: 16,
            crop_left: 0,
            crop_top: 0,
            crop_right: 0,
            crop_bottom: 0,
            visible_width: 640,
            visible_height: 360,
        };
        let (planes, capacity) = layout(&spec, Format::I420p10).unwrap();
        assert_eq!(planes.map(|p| p.stride), [1280, 640, 640]);
        assert_eq!(planes.map(|p| p.offset), [0, 460816, 576032]);
        assert_eq!(capacity, 691200 + 3 * ALIGN + ALIGN - 1);
        assert!(layout(&spec, Format::I400p12).is_none());
        spec.format = 1;
        spec.width = 328;
        let (planes, capacity) = layout(&spec, Format::I400p12).unwrap();
        assert_eq!(planes.map(|p| p.stride), [672, 0, 0]);
        assert_eq!(capacity, 672 * 360 + ALIGN + ALIGN - 1);
        spec.crop_left = 1;
        assert!(layout(&spec, Format::I400p12).is_none());
        spec.crop_left = 0;
        spec.alignment = 32;
        assert!(layout(&spec, Format::I400p12).is_none());
    }

    #[test]
    fn compact_overlapping_rows_preserves_allocation_and_excludes_padding() {
        let bytes: Vec<u8> = (0..64).collect();
        let base = bytes.as_ptr();
        let channel = |offset, stride| Channel {
            start: base.wrapping_add(offset),
            stride,
            row_bytes: 6,
            rows: 2,
        };
        let y = channel(2, 8);
        let u = channel(20, 6);
        let v = channel(38, 8);
        assert!(regions(&[y, y], &bytes).is_none());
        assert!(regions(&[channel(0, 5)], &bytes).is_none());
        assert!(regions(&[channel(bytes.capacity() - 12, 8)], &bytes).is_none());
        let rows = regions(&[y, u, v], &bytes).unwrap();
        // SAFETY: regions validated the three initialized spans of bytes.
        let result = unsafe { compact(bytes, rows) };
        assert_eq!(base, result.as_ptr());
        let expected: Vec<u8> = [2..8, 10..16, 20..32, 38..44, 46..52]
            .into_iter()
            .flatten()
            .collect();
        assert_eq!(result, expected);
    }
}
