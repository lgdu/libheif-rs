// SPDX-License-Identifier: LGPL-3.0-or-later
use super::*;
use crate::limits::Limits;
use heif_core::{HevcEntry, ImageIndex};
use std::sync::LazyLock;
mod grid;
pub(crate) use grid::GridDecoder;
pub(crate) mod packet;
pub(crate) mod stream;
#[repr(C)]
struct V1 {
    version: i32,
    name: Name,
    init: Hook,
    deinit: Hook,
    supports: Option<unsafe extern "C" fn(i32) -> i32>,
    new: New,
    free: Free,
    push: Option<unsafe extern "C" fn(Void, *const u8, usize) -> Error>,
    decode: Option<unsafe extern "C" fn(Void, *mut *mut Image) -> Error>,
}
#[repr(C)]
struct V2 {
    base: V1,
    strict: Option<unsafe extern "C" fn(Void, i32)>,
}
#[repr(C)]
struct V3 {
    base: V2,
    id: *const c_char,
}
#[repr(C)]
struct V4 {
    base: V3,
    next: Option<unsafe extern "C" fn(Void, *mut *mut Image, *const Limits) -> Error>,
}
#[repr(C)]
struct V5 {
    base: V4,
    min: u32,
    supports: Option<unsafe extern "C" fn(*const i32) -> i32>,
    new: Option<unsafe extern "C" fn(*mut Void, *const Config) -> Error>,
    push: Option<unsafe extern "C" fn(Void, *const u8, usize, usize) -> Error>,
    flush: Option<unsafe extern "C" fn(Void) -> Error>,
    next: Option<unsafe extern "C" fn(Void, *mut *mut Image, *mut usize, *const Limits) -> Error>,
}
#[repr(C)]
struct Config {
    format: i32,
    strict: i32,
    threads: i32,
    limits: *const Limits,
}
pub(super) struct Descriptor {
    name: CString,
    id: Option<CString>,
    scores: Vec<(i32, i32)>,
}
static BUILTIN: LazyLock<Vec<Descriptor>> = LazyLock::new(|| {
    // libheif uses the libde265 runtime version and the dav1d header
    // version. Keep descriptor strings alive until process exit.
    let hevc = heif_heic::decoder_info(heif_heic::DecoderBackend::Libde265)
        .ok()
        .map(|info| format!("libde265 HEVC decoder, version {}", info.version))
        .filter(|name| name.len() < 80)
        .unwrap_or_else(|| "libde265 HEVC decoder".to_owned());
    [
        (1, c"libde265", hevc),
        (
            4,
            c"dav1d",
            format!("dav1d v{}", heif_avif::dav1d_api_version()),
        ),
        (8, c"uncompressed", "builtin".to_owned()),
    ]
    .into_iter()
    .filter(|(f, _, _)| crate::builtin_decoder(*f))
    .map(|(f, id, name)| Descriptor {
        name: CString::new(name).expect("names from C strings and literals"),
        id: Some(id.into()),
        scores: vec![(f, 100)],
    })
    .collect()
});
impl Descriptor {
    fn priority(&self, f: i32) -> i32 {
        self.scores
            .iter()
            .filter_map(|&(k, p)| (k == f || f == 0).then_some(p))
            .max()
            .unwrap_or_default()
    }
}
pub(super) unsafe fn configure(r: &mut Registration, v: i32, dynamic: bool) -> Result<Hook, Error> {
    // SAFETY: the table is immutable and only version-specific prefixes are accessed.
    unsafe {
        let p = r.raw;
        let b = &*p.cast::<V1>();
        if dynamic && (v < 5 || (*p.cast::<V5>()).min > crate::heif_get_version_number()) {
            return Err(error(11, 2003, c"Incompatible plugin"));
        }
        let id = if v >= 3 {
            text((*p.cast::<V3>()).id)
        } else {
            None
        };
        let name = label(b.name)?;
        let mut scores = Vec::new();
        for f in 1..=10 {
            let s = if v >= 5 {
                (*p.cast::<V5>()).supports
            } else {
                None
            }
            .map_or_else(|| b.supports.map_or(0, |cb| cb(f)), |cb| cb(&f));
            if s > 0 {
                scores.push((f, s))
            }
        }
        r.decoder = Some(Descriptor { name, id, scores });
        r.cleanup = b.deinit;
        Ok(b.init)
    }
}
pub(crate) fn available(f: i32) -> bool {
    f != 0
        && snapshot()
            .iter()
            .any(|p| p.decoder.as_ref().is_some_and(|d| d.priority(f) > 0))
}
get!(
    heif_decoder_descriptor_get_id_name,
    Descriptor,
    *const c_char,
    ptr::null(),
    |d| string(d.id.as_ref())
);
get!(
    heif_decoder_descriptor_get_name,
    Descriptor,
    *const c_char,
    ptr::null(),
    |d| d.name.as_ptr()
);
#[unsafe(no_mangle)]
unsafe extern "C" fn heif_get_decoder_descriptors(
    f: i32,
    out: *mut *const Descriptor,
    cap: i32,
) -> i32 {
    let regs = snapshot();
    let mut found: Vec<_> = BUILTIN
        .iter()
        .chain(regs.iter().filter_map(|p| p.decoder.as_ref()))
        .filter(|d| d.priority(f) > 0)
        .collect();
    if cfg!(feature = "bundled-plugins") {
        // Registration order puts the integrated adapter first. It handles
        // the entire image graph, while the module only decodes one packet.
        let mut seen = std::collections::HashSet::new();
        found.retain(|d| d.id.as_ref().is_none_or(|id| seen.insert(id)));
    }
    found.sort_by_key(|d| std::cmp::Reverse(d.priority(f)));
    let pointers: Vec<_> = found.into_iter().map(ptr::from_ref).collect();
    // SAFETY: caller grants cap slots. Descriptors stay valid until deinit or unload.
    unsafe { list(out, cap.max(0) as usize, &pointers) as i32 }
}
#[derive(Clone)]
pub(crate) struct Selected {
    module: Arc<Registration>,
    format: i32,
}
pub(crate) unsafe fn select(h: &Handle, options: *const Options) -> Option<Selected> {
    if !(h.info.coded || h.info.plugin_grid) || h.info.unci || h.info.mask {
        return None;
    }
    let format = h
        .info
        .plugin_format()
        .unwrap_or(if h.info.decoder() == "dav1d" { 4 } else { 1 });
    // SAFETY: options are null or valid through their declared version.
    unsafe { select_for(format, options, h.info.plugin_format().is_none()) }
}

pub(crate) unsafe fn select_format(format: i32, options: *const Options) -> Option<Selected> {
    // SAFETY: options are null or valid through their declared version.
    unsafe { select_for(format, options, true) }
}

unsafe fn select_for(format: i32, options: *const Options, builtin: bool) -> Option<Selected> {
    let builtin = builtin && crate::builtin_decoder(format);
    let regs = snapshot();
    if regs.is_empty() {
        return None;
    }
    // SAFETY: version 4 introduced decoder_id. Copy it before any callback.
    let requested = unsafe {
        if !options.is_null() && (*options).version >= 4 {
            text((*options).decoder_id)
        } else {
            None
        }
    };
    let module = regs
        .into_iter()
        .filter_map(|m| {
            let d = m.decoder.as_ref()?;
            let score = d.priority(format);
            if cfg!(feature = "bundled-plugins")
                && d.id.as_ref().is_some_and(|id| {
                    BUILTIN
                        .iter()
                        .any(|b| b.priority(format) > 0 && b.id.as_ref() == Some(id))
                })
            {
                // Same ID as the integrated codec. Keep selection consistent
                // with enumeration for alpha, crops, rotations and layers.
                return None;
            }
            if score <= 0
                || requested
                    .as_ref()
                    .map_or(builtin && score <= 100, |id| Some(id) != d.id.as_ref())
            {
                return None;
            }
            Some((score, m))
        })
        // On a tie, follow the same first descriptor that enumeration
        // exposes. Iterator::max_by_key would pick the last registration.
        .min_by_key(|v| std::cmp::Reverse(v.0))?
        .1;
    Some(Selected { module, format })
}
struct State(Void, unsafe extern "C" fn(Void));
impl Drop for State {
    fn drop(&mut self) {
        // SAFETY: a successful plugin allocation is paired with its destructor.
        unsafe { (self.1)(self.0) }
    }
}
impl Selected {
    pub(crate) fn decode(
        &self,
        h: &Handle,
        data: &[u8],
        o: &crate::options::Settings,
        space: i32,
        chroma: i32,
    ) -> Result<Image, Error> {
        let index = crate::decode::parse_index(data)?;
        let result = self.decode_one(h, o, &index)?;
        let mask = if h.info.alpha {
            let id = index
                .alpha_image_id(h.info.id)
                .map_err(Failure::from)?
                .ok_or(BAD)?;
            let child = h.related(id)?;
            if child.info.decoder() != h.info.decoder() || !child.info.coded || child.info.alpha {
                return Err(UNSUPPORTED);
            }
            child.limits().check_area(&child.info)?;
            let mask = self.decode_one(&child, o, &index)?;
            // An independently transformed alpha item may have a different
            // display size. Match the built-in decoders' nearest-neighbour
            // coverage mapping after validating each coded size separately.
            Some(mask.scale_mask(result.width, result.height, h.limits())?)
        } else {
            None
        };
        render_frame(
            result,
            mask,
            h.info.profile,
            h.info.premultiplied,
            o,
            (space, chroma),
        )
    }
    // Each auxiliary item has its own elementary stream. Never share decoder
    // state or flush output between the colour and alpha packets.
    fn decode_one(
        &self,
        h: &Handle,
        o: &crate::options::Settings,
        index: &ImageIndex<'_>,
    ) -> Result<Image, Error> {
        let item = index.resolve(h.info.id).map_err(Failure::from)?;
        let budget = h.limits();
        let mut result = self.packet(&item, o, budget, |message| h.string(message.to_bytes()))?;
        if o.ignore_transformations || !item.has_transform {
            return Ok(result);
        }
        let (rows, fmt) = borrow_rows(&result, false)?;
        let signal = result.profiles.nclx.unwrap_or(heif_pixels::ENCODE_COLOR);
        let view = heif_pixels::PlaneView::new(&rows, item.width, item.height, signal, fmt);
        let bytes =
            heif_pixels::PlanarInfo::required_bytes(item.width, item.height, fmt).ok_or(BAD)?;
        let _source = budget.retain(bytes)?;
        let plane = view.to_planar().map_err(Failure::from)?;
        let warnings = std::mem::take(&mut result.warnings);
        drop(result);
        let display =
            heif_heic::transform_plugin_plane(plane, index, &item).map_err(Failure::from)?;
        if (display.width, display.height) != (h.info.width, h.info.height) {
            return Err(Failure::Invalid.into());
        }
        // Keep samples and depth intact until color and coverage are
        // combined. The final renderer alone handles output conversion.
        let native = crate::decode::output::Native::new(display);
        // SAFETY: a null pointer requests default settings.
        let mut raw = unsafe { crate::options::Settings::read(ptr::null(), "", false, false)? };
        raw.passthrough = true;
        let hold =
            crate::decode::output::reserve_external(&native.view(), None, 99, 99, &raw, budget)?;
        let frame = crate::decode::output::render(native.view(), None, false, 99, 99, &raw, false)?;
        let mut image = Image::new(frame)?;
        image._reservation = Some(hold);
        image.warnings = warnings;
        Ok(image)
    }

    fn packet(
        &self,
        item: &heif_core::PrimaryItem<'_>,
        o: &crate::options::Settings,
        budget: &Arc<crate::limits::Budget>,
        save: impl Fn(&CStr) -> *const c_char,
    ) -> Result<Image, Error> {
        let mut limits = budget.snapshot();
        limits.parent = budget.as_limits();
        let packet = if matches!(self.format, 2 | 3 | 5 | 7) {
            packet::still_packet(item, &limits)?
        } else if self.format == 1 {
            let cfg = HevcEntry::parse(item.hevc_config.ok_or(BAD)?).map_err(Failure::from)?;
            frame_packet(
                cfg.config_nals(),
                &[],
                &item.data,
                cfg.nal_length_size,
                &limits,
            )?
        } else {
            let prefix = item.av1_config.and_then(|v| v.get(4..)).unwrap_or_default();
            frame_packet(&[], prefix, &item.data, 4, &limits)?
        };
        let cfg = Config {
            format: self.format,
            strict: o.strict.into(),
            threads: o.codec_threads,
            limits: &limits,
        };
        let mut state = ptr::null_mut();
        let mut img = ptr::null_mut();
        // SAFETY: the selected module pins all callbacks and the version gates
        // each extension. Packet, options and limits outlive the decoder.
        unsafe {
            // AOM and other plugins may store their last diagnostic in the
            // decoder state. Intern it while that state is still alive so
            // freeing the decoder never invalidates a returned heif_error.
            let check = |mut status: Error| {
                if status.code != 0 {
                    let fallback = c"Decoder plugin error".as_ptr();
                    status.message = if status.message.is_null() {
                        fallback
                    } else {
                        // The callback returns a terminated message valid
                        // through the next plugin call.
                        let saved = save(CStr::from_ptr(status.message));
                        if saved.is_null() { fallback } else { saved }
                    };
                }
                super::check(status)
            };
            let p = self.module.raw;
            let v = &*p.cast::<V1>();
            // A null v1 factory marks an enumerable dummy plugin, even when
            // new_decoder2 is present (libheif 1.23.7, codecs/decoder.cc).
            let legacy = v.new.ok_or(error(
                11,
                6003,
                c"Cannot decode with a dummy decoder plugin.",
            ))?;
            let free = v.free.ok_or(UNSUPPORTED)?;
            let ext = (v.version >= 5).then(|| &*p.cast::<V5>());
            let configured = ext.and_then(|e| e.new);
            if let Some(create) = configured {
                check(create(&mut state, &cfg))?
            } else {
                check(legacy(&mut state))?
            }
            let _owner = State(state, free);
            // new_decoder2 receives strictness in its configuration. Calling
            // the obsolete setter again can reset a freshly created session.
            if configured.is_none() && v.version >= 2 {
                if let Some(strict) = (*p.cast::<V2>()).strict {
                    strict(state, cfg.strict)
                }
            }
            if let Some(push) = ext.and_then(|e| e.push) {
                check(push(state, packet.as_ptr(), packet.len(), 0))?
            } else {
                check(v.push.ok_or(UNSUPPORTED)?(
                    state,
                    packet.as_ptr(),
                    packet.len(),
                ))?
            }
            if let Some(flush) = ext.and_then(|e| e.flush) {
                check(flush(state))?
            }
            // Decoder::decode_single_frame (libheif 1.23.7) drains at most
            // 50 times. dav1d can return success without a picture first.
            for _ in 0..50 {
                if let Some(next) = ext.and_then(|e| e.next) {
                    let mut user = 0;
                    check(next(state, &mut img, &mut user, &limits))?
                } else if v.version >= 4 && (*p.cast::<V4>()).next.is_some() {
                    check((*p.cast::<V4>()).next.ok_or(BAD)?(state, &mut img, &limits))?
                } else {
                    check(v.decode.ok_or(UNSUPPORTED)?(state, &mut img))?
                }
                if !img.is_null() {
                    break;
                }
            }
            if img.is_null() {
                return Err(error(7, 0, c"Decoder returned no picture"));
            }
            let mut result = *Box::from_raw(img);
            // A codec sees only the elementary stream. Check the raw
            // dimensions before applying any container-level transforms.
            if (result.width, result.height) != (item.width, item.height) {
                return Err(Failure::Invalid.into());
            }
            // v6 allocations already belong to this account. Older plugins
            // first become visible here, before decoding a second item.
            result.retain_frame(budget)?;
            Ok(result)
        }
    }
}

/// Borrow only the visible part of each plugin-owned plane. A plugin may
/// supply padded rows, so a packed slice or a shared chroma stride is invalid.
struct Rows<'a>([(&'a [u8], usize, usize); 3]);

impl heif_pixels::Planes for Rows<'_> {
    fn row(&self, plane: usize, row: usize) -> &[u8] {
        let (data, stride, bytes) = self.0[plane];
        &data[row * stride..][..bytes]
    }
}

fn borrow_rows(img: &Image, mask: bool) -> Result<(Rows<'_>, heif_pixels::Format), Error> {
    use crate::decode::output;
    if !matches!((img.colorspace, img.chroma), (0, 1..=3) | (2, 0)) {
        return Err(UNSUPPORTED);
    }
    let chroma = if mask { 0 } else { img.chroma };
    let depth = img.plane(0).ok_or(BAD)?.2;
    let fmt = output::format(chroma, u8::try_from(depth).map_err(|_| BAD)?)?;
    heif_pixels::PlanarInfo::required_bytes(img.width, img.height, fmt).ok_or(BAD)?;
    let mut rows = Rows([(&[], 0, 0); 3]);
    let n = if chroma == 0 { 1 } else { 3 };
    for (i, slot) in rows.0.iter_mut().enumerate().take(n) {
        let (bytes, stride, bits, w, h) = img.plane(i as i32).ok_or(BAD)?;
        let (dx, dy) = if i == 0 {
            (1, 1)
        } else {
            (fmt.chroma_divisor(), fmt.chroma_divisor_y())
        };
        if bits != depth
            || w != img.width.div_ceil(dx as u32)
            || h != img.height.div_ceil(dy as u32)
        {
            return Err(BAD);
        }
        let visible = (w as usize)
            .checked_mul(fmt.bytes_per_sample())
            .ok_or(BAD)?;
        if stride < visible
            || stride
                .checked_mul(h as usize - 1)
                .and_then(|k| k.checked_add(visible))
                .is_none_or(|end| end > bytes.len())
        {
            return Err(BAD);
        }
        *slot = (bytes, stride, visible);
    }
    Ok((rows, fmt))
}
pub(crate) fn render_frame(
    mut img: Image,
    mut mask: Option<Image>,
    profile: Option<heif_core::Nclx>,
    prem: bool,
    options: &crate::options::Settings,
    (space, chroma): (i32, i32),
) -> Result<Image, Error> {
    use crate::{decode::output, image::background};
    // Each lane has already accounted for its native image at handoff.
    let budget = options.budget.as_ref().ok_or(BAD)?;
    let color = profile
        .or(img.profiles.nclx)
        .unwrap_or(heif_pixels::ENCODE_COLOR);
    if !options.convert_hdr_to_8bit
        && options.profile.is_none()
        // Unchanged YUV layout may still require a conversion to the
        // default output profile, e.g. a JPEG item tagged BT.601.
        && (img.colorspace != 0 || options.passthrough || color == heif_pixels::ENCODE_COLOR)
        && [99, img.colorspace].contains(&space)
        && [99, img.chroma].contains(&chroma)
    {
        // A matching request can bypass the renderer, but malformed
        // planes must not become valid just because no conversion ran.
        if matches!(img.colorspace, 0 | 2) {
            if img.plane(0).is_some_and(|p| p.2 == 16) {
                img.check_native16()?;
            } else {
                borrow_rows(&img, false)?;
            }
        }
        let Some(coverage) = &mut mask else {
            return Ok(img);
        };
        if options.background.is_none() && matches!(img.colorspace, 0 | 2) {
            borrow_rows(coverage, true)?;
            if img.take_coverage(coverage, budget)? {
                img.premultiplied = prem;
                img.profiles.nclx = Some(color);
                return Ok(img);
            }
        }
    }
    let (rows, fmt) = borrow_rows(&img, false)?;
    let alpha = mask.as_ref().map(|m| borrow_rows(m, true)).transpose()?;
    let mask = alpha.as_ref().map(|(rows, fmt)| {
        heif_pixels::PlaneView::new(rows, img.width, img.height, heif_pixels::ENCODE_COLOR, *fmt)
    });
    let view = heif_pixels::PlaneView::new(&rows, img.width, img.height, color, fmt);
    let bg = background::requested(options, space, chroma)?;
    let hold = output::reserve_external(
        &view,
        mask.as_ref().filter(|_| bg.is_none()),
        space,
        chroma,
        options,
        budget,
    )?;
    let out = if let Some(bg) = bg {
        background::render(view, mask, prem, chroma, bg, options)?
    } else {
        output::render(view, mask, prem, space, chroma, options, false)?
    };
    let mut image = Image::new(out)?;
    image.warnings = img.warnings;
    image._reservation = Some(hold);
    Ok(image)
}

#[cfg(all(
    test,
    target_pointer_width = "64",
    any(target_arch = "x86_64", target_arch = "aarch64")
))]
#[test]
fn c_layout() {
    crate::layout::fields!("heif_decoder_plugin_options",Config, format=>format, strict_decoding=>strict, num_threads=>threads, limits=>limits);
    crate::layout::fields!("heif_decoder_plugin",V5,
        plugin_api_version=>base.base.base.base.version, get_plugin_name=>base.base.base.base.name,
        init_plugin=>base.base.base.base.init, deinit_plugin=>base.base.base.base.deinit,
        does_support_format=>base.base.base.base.supports, new_decoder=>base.base.base.base.new,
        free_decoder=>base.base.base.base.free, push_data=>base.base.base.base.push, decode_image=>base.base.base.base.decode,
        set_strict_decoding=>base.base.base.strict, id_name=>base.base.id, decode_next_image=>base.next,
        minimum_required_libheif_version=>min, does_support_format2=>supports, new_decoder2=>new,
        push_data2=>push, flush_data=>flush, decode_next_image2=>next);
}
