// SPDX-License-Identifier: LGPL-3.0-or-later
use super::*;
use crate::encoder::Descriptor;
use std::rc::Rc;
type Number = Option<unsafe extern "C" fn(Void, i32) -> Error>;
type Callback = Option<unsafe extern "C" fn()>;
#[repr(C)]
struct Table {
    version: i32,
    format: i32,
    id: *const c_char,
    priority: i32,
    lossy: i32,
    lossless: i32,
    name: Name,
    init: Hook,
    cleanup: Hook,
    new: New,
    free: Free,
    quality: Number,
    get_quality: Callback,
    set_lossless: Number,
    get_lossless: Callback,
    logging: Number,
    get_logging: Callback,
    list: Option<unsafe extern "C" fn(Void) -> *const *const c_void>,
    parameters: [Callback; 6],
    query: Callback,
    encode: Option<unsafe extern "C" fn(Void, *const Image, i32) -> Error>,
    packet: Option<unsafe extern "C" fn(Void, *mut *mut u8, *mut i32, *mut i32) -> Error>,
}
#[repr(C)]
struct V4 {
    base: Table,
    query2: Callback,
    size: Callback,
    min: u32,
}
pub(super) unsafe fn configure(r: &mut Registration, v: i32, dynamic: bool) -> Result<Hook, Error> {
    // SAFETY: version 1 is the common table prefix. min is version 4 only.
    unsafe {
        let p = r.raw;
        if dynamic && (v < 4 || (*p.cast::<V4>()).min > crate::heif_get_version_number()) {
            return Err(error(11, 2003, c"Incompatible plugin"));
        }
        let b = &*p.cast::<Table>();
        r.encoder = Some(Descriptor {
            id: text(b.id).ok_or(BAD)?.into(),
            format: b.format,
            external: Some(label(b.name)?),
            priority: b.priority,
            lossy: b.lossy != 0,
            lossless: b.lossless != 0,
        });
        r.cleanup = b.cleanup;
        Ok(b.init)
    }
}
pub(crate) fn encoders() -> Vec<Arc<Registration>> {
    snapshot()
        .into_iter()
        .filter(|r| r.encoder.is_some())
        .collect()
}
pub(crate) struct Session {
    module: Arc<Registration>,
    state: Void,
    free: unsafe extern "C" fn(Void),
}
impl Drop for Session {
    fn drop(&mut self) {
        // SAFETY: one successful plugin allocation owned by this session.
        unsafe { (self.free)(self.state) }
    }
}
impl Session {
    pub(crate) fn new(d: &Descriptor) -> Result<Rc<Self>, Error> {
        let module = encoders()
            .into_iter()
            .find(|r| r.encoder.as_ref().is_some_and(|e| ptr::eq(e, d)))
            .ok_or(LOAD)?;
        // SAFETY: module ownership pins the immutable table during allocation.
        unsafe {
            let t = &*module.raw.cast::<Table>();
            let free = t.free.ok_or(UNSUPPORTED)?;
            let mut state = ptr::null_mut();
            check(t.new.ok_or(UNSUPPORTED)?(&mut state))?;
            Ok(Rc::new(Self {
                module,
                state,
                free,
            }))
        }
    }
    fn table(&self) -> &Table {
        // SAFETY: every live session retains its module and immutable table.
        unsafe { &*self.module.raw.cast::<Table>() }
    }
    pub(crate) fn name(&self) -> *const c_char {
        string(
            self.module
                .encoder
                .as_ref()
                .and_then(|d| d.external.as_ref()),
        )
    }
    pub(crate) fn list(&self) -> *const *const c_void {
        // SAFETY: borrowed descriptors remain plugin-owned.
        self.table()
            .list
            .map_or(ptr::null(), |cb| unsafe { cb(self.state) })
    }
    pub(crate) fn set(&self, name: &str, n: i32) -> Result<(), Error> {
        let t = self.table();
        let f = match name {
            "quality" => t.quality,
            "lossless" => t.set_lossless,
            "logging" => t.logging,
            _ => None,
        };
        // SAFETY: this is the opaque state associated with the callback.
        unsafe { check(f.ok_or(UNSUPPORTED)?(self.state, n)) }
    }
    pub(crate) fn encode(&self, img: &Image) -> Result<Vec<u8>, Error> {
        let t = self.table();
        if !matches!(t.format, 1 | 4) {
            return Err(UNSUPPORTED);
        }
        let mut parts = vec![];
        let mut total = 0;
        // SAFETY: input image is lent for encode_image only. Copy each
        // temporary data buffer before asking the plugin for the next one.
        unsafe {
            check(t.encode.ok_or(UNSUPPORTED)?(self.state, img, 1))?;
            let get = t.packet.ok_or(UNSUPPORTED)?;
            loop {
                let (mut p, mut size, mut ty) = (ptr::null_mut(), 0, 0);
                check(get(self.state, &mut p, &mut size, &mut ty))?;
                if p.is_null() {
                    break;
                }
                if size <= 0 || parts.len() >= 4096 || size > (256 << 20) - total {
                    return Err(BAD);
                }
                total += size;
                parts.push(array(p, size as usize)?);
            }
        }
        if parts.is_empty() {
            return Err(BAD);
        }
        let depth = img
            .plane(0)
            .or_else(|| img.plane(10))
            .map_or(8, |v| v.2 as u8);
        let chroma = match img.chroma {
            0..=3 => img.chroma as u8,
            _ => 1,
        };
        let (w, h) = (img.width, img.height);
        let file = if t.format == 4 {
            let profile = if depth == 12 || chroma == 2 {
                2
            } else {
                u8::from(chroma == 3)
            };
            let flags = match chroma {
                0 => 28,
                1 => 12,
                2 => 8,
                _ => 0,
            } | match depth {
                10 => 64,
                12 => 96,
                _ => 0,
            };
            heif_core::SingleImage::Avif {
                config: [129, profile << 5 | 31, flags, 0],
                packet: &parts.concat(),
            }
            .mux_planar(w, h, depth, chroma)
        } else {
            let mut params = [&[][..]; 3];
            let mut nals = vec![];
            for n in &parts {
                if n.len() < 2 {
                    return Err(BAD);
                }
                match n[0] >> 1 & 63 {
                    kind @ 32..=34 => params[(kind - 32) as usize] = n.as_slice(),
                    _ => nals.push(n.as_slice()),
                }
            }
            if params.iter().any(|v| v.is_empty()) || nals.is_empty() {
                return Err(BAD);
            }
            let mut cfg = [
                1, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 120, 240, 0, 252, 252, 248, 248, 0, 0, 15, 3,
            ];
            cfg[16] |= chroma;
            cfg[17] |= depth.saturating_sub(8);
            cfg[18] = cfg[17];
            heif_core::SingleImage::Heic {
                config: cfg,
                parameters: params,
                nals: &nals,
                padded_size: (w, h),
            }
            .mux_planar(w, h, depth, chroma)
        };
        Ok(file.map_err(Failure::from)?)
    }
}

#[cfg(all(
    test,
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64")
))]
#[test]
fn c_layout() {
    // The still-image adapter consumes the prefix through minimum_required_libheif_version.
    #[repr(C)]
    struct Complete {
        prefix: V4,
        start: Callback,
        frame: Callback,
        end: Callback,
        packet2: Callback,
        keys: i32,
    }
    crate::layout::fields!("heif_encoder_plugin",Complete,
        plugin_api_version=>prefix.base.version,compression_format=>prefix.base.format,id_name=>prefix.base.id,
        priority=>prefix.base.priority,supports_lossy_compression=>prefix.base.lossy,supports_lossless_compression=>prefix.base.lossless,
        get_plugin_name=>prefix.base.name,init_plugin=>prefix.base.init,cleanup_plugin=>prefix.base.cleanup,
        new_encoder=>prefix.base.new,free_encoder=>prefix.base.free,set_parameter_quality=>prefix.base.quality,
        get_parameter_quality=>prefix.base.get_quality,set_parameter_lossless=>prefix.base.set_lossless,
        get_parameter_lossless=>prefix.base.get_lossless,set_parameter_logging_level=>prefix.base.logging,
        get_parameter_logging_level=>prefix.base.get_logging,list_parameters=>prefix.base.list,
        query_input_colorspace=>prefix.base.query,encode_image=>prefix.base.encode,get_compressed_data=>prefix.base.packet,
        query_input_colorspace2=>prefix.query2,query_encoded_size=>prefix.size,minimum_required_libheif_version=>prefix.min,
        start_sequence_encoding=>start,encode_sequence_frame=>frame,end_sequence_encoding=>end,
        get_compressed_data2=>packet2,does_indicate_keyframes=>keys);
    for (i, field) in [
        "set_parameter_integer",
        "get_parameter_integer",
        "set_parameter_boolean",
        "get_parameter_boolean",
        "set_parameter_string",
        "get_parameter_string",
    ]
    .into_iter()
    .enumerate()
    {
        crate::layout::member(
            &format!("heif_encoder_plugin.{field}"),
            std::mem::offset_of!(Complete, prefix.base.parameters)
                + i * std::mem::size_of::<Callback>(),
            |v: &Table| &v.parameters[0],
        );
    }
}
