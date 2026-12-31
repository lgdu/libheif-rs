// SPDX-License-Identifier: LGPL-3.0-or-later
use super::*;
use crate::decode::output::{Native, render};
use crate::encoder::Descriptor;
use heif_pixels::PlanarImage;
pub(crate) mod sequence;
type Number = Option<unsafe extern "C" fn(Void, i32) -> Error>;
type Get = Option<unsafe extern "C" fn(Void, *mut i32) -> Error>;
type Callback = Option<unsafe extern "C" fn()>;
type SetNumber = Option<unsafe extern "C" fn(Void, *const c_char, i32) -> Error>;
type GetNumber = Option<unsafe extern "C" fn(Void, *const c_char, *mut i32) -> Error>;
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
    get_quality: Get,
    set_lossless: Number,
    get_lossless: Get,
    logging: Number,
    get_logging: Get,
    list: Option<unsafe extern "C" fn(Void) -> *const *const c_void>,
    set_integer: SetNumber,
    get_integer: GetNumber,
    set_boolean: SetNumber,
    get_boolean: GetNumber,
    set_string: Option<unsafe extern "C" fn(Void, *const c_char, *const c_char) -> Error>,
    get_string: Option<unsafe extern "C" fn(Void, *const c_char, *mut c_char, i32) -> Error>,
    query: Option<unsafe extern "C" fn(*mut i32, *mut i32)>,
    encode: Option<unsafe extern "C" fn(Void, *const Image, i32) -> Error>,
    packet: Option<unsafe extern "C" fn(Void, *mut *mut u8, *mut i32, *mut i32) -> Error>,
}
#[repr(C)]
struct V2 {
    base: Table,
    query2: Option<unsafe extern "C" fn(Void, *mut i32, *mut i32)>,
}
#[repr(C)]
struct V4 {
    v2: V2,
    size: Callback,
    min: u32,
}
#[repr(C)]
struct Complete {
    prefix: V4,
    start: Option<
        unsafe extern "C" fn(
            Void,
            *const Image,
            i32,
            u32,
            u32,
            *const crate::sequence::SequenceOptions,
        ) -> Error,
    >,
    frame: Option<unsafe extern "C" fn(Void, *const Image, usize) -> Error>,
    end: Option<unsafe extern "C" fn(Void) -> Error>,
    packet2: Option<
        unsafe extern "C" fn(Void, *mut *mut u8, *mut i32, *mut usize, *mut i32, *mut i32) -> Error,
    >,
    keys: i32,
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
struct Instance {
    data: Void,
}
// SAFETY: the C plugin context can move between calls. Like the C track API,
// this wrapper serializes access and never shares mutable state with another
// callback. The owning registration keeps the module loaded through free().
unsafe impl Send for Instance {}
pub(crate) struct Session {
    module: Arc<Registration>,
    state: Mutex<Instance>,
    active: std::sync::atomic::AtomicBool,
    free: unsafe extern "C" fn(Void),
}
impl Drop for Session {
    fn drop(&mut self) {
        // SAFETY: one successful plugin allocation owned by this session.
        unsafe { (self.free)(self.state.get_mut().unwrap_or_else(|p| p.into_inner()).data) }
    }
}
impl Session {
    fn state(&self) -> Result<MutexGuard<'_, Instance>, Error> {
        self.state
            .try_lock()
            .map_err(|_| error(5, 0, c"Encoder is busy"))
    }
    pub(crate) fn new(d: &Descriptor, modules: &[Arc<Registration>]) -> Result<Arc<Self>, Error> {
        let module = modules
            .iter()
            .find(|r| r.encoder.as_ref().is_some_and(|e| ptr::eq(e, d)))
            .ok_or(LOAD)?;
        Self::allocate(module.clone())
    }
    fn allocate(module: Arc<Registration>) -> Result<Arc<Self>, Error> {
        // SAFETY: module ownership pins the immutable table during allocation.
        unsafe {
            let t = &*module.raw.cast::<Table>();
            let free = t.free.ok_or(UNSUPPORTED)?;
            let mut state = ptr::null_mut();
            check(t.new.ok_or(UNSUPPORTED)?(&mut state))?;
            Ok(Arc::new(Self {
                module,
                active: Default::default(),
                state: Mutex::new(Instance { data: state }),
                free,
            }))
        }
    }
    // A v4 alpha stream needs its own encoder state, including lookahead.
    // Use the pinned module even if the caller has unregistered the plugin.
    fn auxiliary(&self) -> Result<Arc<Self>, Error> {
        use crate::encoder::parameters::{BOOLEAN, INTEGER, Parameter, STRING};
        let aux = Self::allocate(self.module.clone())?;
        {
            let src = self.state()?;
            let dst = aux.state()?;
            let t = self.table();
            // SAFETY: both instances belong to the same module. Parameter
            // descriptors and names are borrowed from its null-terminated list.
            unsafe {
                for (get, set) in [
                    (t.get_quality, t.quality),
                    (t.get_lossless, t.set_lossless),
                    (t.get_logging, t.logging),
                ]
                .into_iter()
                .filter_map(|(get, set)| get.zip(set))
                {
                    // x265 reports an initial logging level of -1 but only
                    // accepts 0..=4. Keep an already matching default intact.
                    let (mut v, mut current) = (0, 0);
                    if get(src.data, &mut v).code == 0
                        && (get(dst.data, &mut current).code != 0 || current != v)
                    {
                        check(set(dst.data, v))?;
                    }
                }
                let mut list = t.list.map_or(ptr::null(), |cb| cb(src.data));
                while !list.is_null() && !(*list).is_null() {
                    let param = &*(*list).cast::<Parameter>();
                    let name = param.name;
                    if name.is_null() {
                        return Err(BAD);
                    }
                    match param.kind {
                        INTEGER | BOOLEAN => {
                            let pair = if param.kind == INTEGER {
                                (t.get_integer, t.set_integer)
                            } else {
                                (t.get_boolean, t.set_boolean)
                            };
                            if let (Some(get), Some(set)) = pair {
                                let mut v = 0;
                                if get(src.data, name, &mut v).code == 0 {
                                    check(set(dst.data, name, v))?;
                                }
                            }
                        }
                        STRING => {
                            if let (Some(get), Some(set)) = (t.get_string, t.set_string) {
                                let mut v = [0; 256];
                                if get(src.data, name, v.as_mut_ptr(), v.len() as i32).code == 0 {
                                    v[255] = 0;
                                    check(set(dst.data, name, v.as_ptr()))?;
                                }
                            }
                        }
                        _ => {}
                    }
                    list = list.add(1);
                }
            }
        }
        if aux.query(2, 0)? != (2, 0) {
            return Err(Failure::Conversion.into());
        }
        Ok(aux)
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
        let Ok(state) = self.state() else {
            return ptr::null();
        };
        // SAFETY: borrowed descriptors remain plugin-owned.
        self.table()
            .list
            .map_or(ptr::null(), |cb| unsafe { cb(state.data) })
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
        unsafe { check(f.ok_or(UNSUPPORTED)?(self.state()?.data, n)) }
    }
    pub(crate) fn set_number(&self, name: &str, value: i32, boolean: bool) -> Result<(), Error> {
        let t = self.table();
        let cb = if boolean {
            t.set_boolean
        } else {
            t.set_integer
        };
        let name = CString::new(name).map_err(|_| BAD)?;
        // SAFETY: the session pins both callback and state. The plugin borrows the name.
        unsafe {
            check(cb.ok_or(UNSUPPORTED)?(
                self.state()?.data,
                name.as_ptr(),
                value,
            ))
        }
    }
    pub(crate) fn get_number(&self, name: &str, boolean: bool) -> Result<i32, Error> {
        let t = self.table();
        let cb = if boolean {
            t.get_boolean
        } else {
            t.get_integer
        };
        let name = CString::new(name).map_err(|_| BAD)?;
        let mut value = 0;
        // SAFETY: the session pins callback and state. The value slot is writable.
        unsafe {
            check(cb.ok_or(UNSUPPORTED)?(
                self.state()?.data,
                name.as_ptr(),
                &mut value,
            ))?;
        }
        Ok(value)
    }
    pub(crate) fn set_string(&self, name: &str, value: &str) -> Result<(), Error> {
        let name = CString::new(name).map_err(|_| BAD)?;
        let value = CString::new(value).map_err(|_| BAD)?;
        // SAFETY: the session pins callback and state. Both C strings live through this call.
        unsafe {
            check(self.table().set_string.ok_or(UNSUPPORTED)?(
                self.state()?.data,
                name.as_ptr(),
                value.as_ptr(),
            ))
        }
    }
    pub(crate) unsafe fn get_string(
        &self,
        name: &str,
        out: *mut c_char,
        size: i32,
    ) -> Result<(), Error> {
        if size <= 0 || out.is_null() {
            return Err(BAD);
        }
        let name = CString::new(name).map_err(|_| BAD)?;
        // SAFETY: the caller guarantees size writable bytes. The session pins the plugin.
        unsafe {
            check(self.table().get_string.ok_or(UNSUPPORTED)?(
                self.state()?.data,
                name.as_ptr(),
                out,
                size,
            ))
        }
    }
    // v2 negotiates against this particular encoder's current parameters.
    // Do not read fields beyond the v1 prefix for statically registered v1 plugins.
    fn query(&self, mut space: i32, mut chroma: i32) -> Result<(i32, i32), Error> {
        let t = self.table();
        // SAFETY: the pinned immutable table contains the declared prefix.
        unsafe {
            if t.version >= 2 {
                let cb = (*self.module.raw.cast::<V2>()).query2.ok_or(UNSUPPORTED)?;
                cb(self.state()?.data, &mut space, &mut chroma)
            } else {
                t.query.ok_or(UNSUPPORTED)?(&mut space, &mut chroma)
            }
        }
        Ok((space, chroma))
    }
    pub(crate) fn input_chroma(&self, source: &Image) -> Result<&'static str, Error> {
        match self.query(source.colorspace, source.chroma)? {
            (2, 0) if source.chroma == 0 => Ok("420"), // prepare keeps monochrome planes intact
            (0, 1) if source.chroma != 0 => Ok("420"),
            (0, 2) if source.chroma != 0 => Ok("422"),
            (0, 3) if source.chroma != 0 => Ok("444"),
            _ => Err(Failure::Conversion.into()),
        }
    }
    pub(crate) fn encode(
        &self,
        plane: PlanarImage,
        alpha: bool,
        source: &Image,
        explicit_profile: bool,
    ) -> Result<Vec<u8>, Error> {
        if alpha && self.query(2, 0)? != (2, 0) {
            return Err(Failure::Conversion.into());
        }
        let img = Self::prepare_image(plane, alpha, source, explicit_profile)?;
        self.encode_packet(&img, if alpha { 2 } else { 1 })
    }
    pub(crate) fn prepare_image(
        plane: PlanarImage,
        alpha: bool,
        source: &Image,
        explicit_profile: bool,
    ) -> Result<Image, Error> {
        let native = Native::new(plane);
        // Use the same endian handling and plane geometry as decoded C images.
        // SAFETY: null options select defaults and borrow no user pointers.
        let mut opts = unsafe { crate::options::Settings::read(ptr::null(), "", false, false)? };
        opts.passthrough = true;
        let mut out = render(native.view(), None, false, 99, 99, &opts, false)?;
        if alpha
            || (!explicit_profile
                && source.profiles.nclx.is_none()
                && (source.colorspace, source.chroma) == (out.colorspace, out.chroma))
        {
            out.nclx = None;
        }
        let mut img = Image::new(out)?;
        if !alpha {
            img.profiles.display = source.profiles.display;
            img.premultiplied = source.premultiplied;
        }
        img.extra.duration = source.extra.duration;
        Ok(img)
    }
    pub(crate) fn encode_avc(&self, image: &Image, save_profile: bool) -> Result<Vec<u8>, Error> {
        let depth = image.plane(0).ok_or(BAD)?.2;
        if self.table().format != 2
            || self.query(image.colorspace, image.chroma)? != (image.colorspace, image.chroma)
            || !matches!(depth, 8 | 10)
        {
            return Err(Failure::Conversion.into());
        }
        let parts = self.encode_parts(image, 1)?;
        let (mut sps, mut pps) = (None, None);
        let mut picture = Vec::new();
        for unit in &parts {
            // x264 supplies one bare NAL per callback. avc1 parameter
            // sets belong only in avcC. Preserve picture-local SEI order.
            let slot = match unit.first().ok_or(BAD)? & 31 {
                7 => &mut sps,
                8 => &mut pps,
                _ => {
                    picture.push(unit.as_slice());
                    continue;
                }
            };
            if slot
                .replace(unit.as_slice())
                .is_some_and(|old| old != unit.as_slice())
            {
                return Err(BAD);
            }
        }
        let config = heif_core::avc::configuration(sps.ok_or(BAD)?, pps.ok_or(BAD)?, 4)
            .map_err(Failure::from)?;
        let packet = heif_core::avc::pack(&picture, 4).map_err(Failure::from)?;
        let entry = heif_core::AvcEntry::parse(&config).map_err(Failure::from)?;
        if i32::from(entry.chroma()) != image.chroma || i32::from(entry.bit_depth()) != depth {
            return Err(BAD);
        }
        // The writer checks the IDR, SPS dimensions and aperture bounds.
        heif_core::SingleImage::Avc {
            config: &config,
            packet: &packet,
        }
        .mux_avc_with_profile(
            image.width,
            image.height,
            image.profiles.nclx.filter(|_| save_profile),
        )
        .map_err(|e| Failure::from(e).into())
    }

    fn codestream(&self, image: &Image) -> Result<Vec<u8>, Error> {
        let mut parts = self.encode_parts(image, 1)?;
        if parts.len() == 1 {
            parts.pop().ok_or(BAD)
        } else {
            Ok(parts.concat())
        }
    }

    pub(crate) fn encode_jpeg(&self, image: &Image, save_profile: bool) -> Result<Vec<u8>, Error> {
        if self.table().format != 3
            || self.query(image.colorspace, image.chroma)? != (image.colorspace, image.chroma)
            || !matches!(image.chroma, 0 | 1)
            || image.plane(0).ok_or(BAD)?.2 != 8
        {
            return Err(Failure::Conversion.into());
        }
        let packet = self.codestream(image)?;
        super::decoder::packet::check_jpeg_still(
            &packet,
            (image.width, image.height),
            image.chroma,
        )?;
        heif_core::SingleImage::Jpeg {
            prefix: &[],
            packet: &packet,
        }
        .mux_jpeg_with_profile(
            image.width,
            image.height,
            image.chroma == 0,
            image.profiles.nclx.filter(|_| save_profile),
        )
        .map_err(|e| Failure::from(e).into())
    }

    pub(crate) fn encode_vvc(&self, image: &Image, save_profile: bool) -> Result<Vec<u8>, Error> {
        if self.table().format != 5
            || self.query(image.colorspace, image.chroma)? != (image.colorspace, image.chroma)
            || !matches!(image.plane(0).ok_or(BAD)?.2, 8 | 10 | 12)
        {
            return Err(Failure::Conversion.into());
        }
        let parts = self.encode_parts(image, 1)?;
        let mut config = Vec::new();
        let mut picture = Vec::new();
        for unit in &parts {
            // VVC stores the type in the high five bits of byte 1. OPI,
            // DCI, VPS, SPS and PPS go into vvcC. Keep picture-local APS
            // and SEI in decoding order alongside the slices.
            if matches!(unit.get(1).ok_or(BAD)? >> 3, 12..=16) {
                config.push(unit.as_slice());
            } else {
                picture.push(unit.as_slice());
            }
        }
        let config = heif_core::vvc::configuration(&config, 4).map_err(Failure::from)?;
        let packet = heif_core::vvc::pack(&picture, 4).map_err(Failure::from)?;
        let entry = heif_core::VvcEntry::parse(&config).map_err(Failure::from)?;
        if i32::from(entry.chroma()) != image.chroma {
            return Err(Failure::Conversion.into());
        }
        heif_core::SingleImage::Vvc {
            config: &config,
            packet: &packet,
        }
        .mux_vvc_with_profile(
            image.width,
            image.height,
            image.profiles.nclx.filter(|_| save_profile),
        )
        .map_err(|e| Failure::from(e).into())
    }

    pub(crate) fn encode_jpeg2000(
        &self,
        image: &Image,
        save_profile: bool,
    ) -> Result<Vec<u8>, Error> {
        let format = self.table().format;
        if !matches!(format, 7 | 10)
            || self.query(image.colorspace, image.chroma)? != (image.colorspace, image.chroma)
        {
            return Err(Failure::Conversion.into());
        }
        let depth = image.plane(0).ok_or(BAD)?.2;
        if depth == 16 {
            image.check_native16()?;
        }
        // JPEG 2000 and HTJ2K share a j2k1 item. Verify the plugin's
        // actual SIZ, COD and CAP rather than trusting its descriptor.
        let packet = self.codestream(image)?;
        let stream = heif_core::jpeg2000::Codestream::parse(&packet).map_err(Failure::from)?;
        if (stream.width, stream.height) != (image.width, image.height)
            || i32::from(stream.depth) != depth
            || i32::from(stream.chroma) != image.chroma
            || stream.high_throughput != (format == 10)
        {
            return Err(BAD);
        }
        Ok(heif_core::SingleImage::Jpeg2000 {
            header: &heif_core::jpeg2000::header(image.chroma == 0),
            packet: &packet,
        }
        .mux_jpeg2000_with_profile(image.profiles.nclx.filter(|_| save_profile))
        .map_err(Failure::from)?)
    }

    fn encode_parts(&self, img: &Image, class: i32) -> Result<Vec<Vec<u8>>, Error> {
        let t = self.table();
        let state = self.state()?;
        if self.active.load(std::sync::atomic::Ordering::Acquire) {
            return Err(BAD);
        }
        let mut parts = vec![];
        let mut total = 0;
        // SAFETY: input image is lent for encode_image only. Copy each
        // temporary data buffer before asking the plugin for the next one.
        unsafe {
            check(t.encode.ok_or(UNSUPPORTED)?(state.data, img, class))?;
            let get = t.packet.ok_or(UNSUPPORTED)?;
            loop {
                let (mut p, mut size, mut ty) = (ptr::null_mut(), 0, 0);
                check(get(state.data, &mut p, &mut size, &mut ty))?;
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
        Ok(parts)
    }

    fn encode_packet(&self, img: &Image, class: i32) -> Result<Vec<u8>, Error> {
        let t = self.table();
        if !matches!(t.format, 1 | 4) {
            return Err(UNSUPPORTED);
        }
        let parts = self.encode_parts(img, class)?;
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
    target_pointer_width = "64",
    any(target_arch = "x86_64", target_arch = "aarch64")
))]
#[test]
fn c_layout() {
    crate::layout::fields!("heif_encoder_plugin",Complete,
        plugin_api_version=>prefix.v2.base.version,compression_format=>prefix.v2.base.format,id_name=>prefix.v2.base.id,
        priority=>prefix.v2.base.priority,supports_lossy_compression=>prefix.v2.base.lossy,supports_lossless_compression=>prefix.v2.base.lossless,
        get_plugin_name=>prefix.v2.base.name,init_plugin=>prefix.v2.base.init,cleanup_plugin=>prefix.v2.base.cleanup,
        new_encoder=>prefix.v2.base.new,free_encoder=>prefix.v2.base.free,set_parameter_quality=>prefix.v2.base.quality,
        get_parameter_quality=>prefix.v2.base.get_quality,set_parameter_lossless=>prefix.v2.base.set_lossless,
        get_parameter_lossless=>prefix.v2.base.get_lossless,set_parameter_logging_level=>prefix.v2.base.logging,
        get_parameter_logging_level=>prefix.v2.base.get_logging,list_parameters=>prefix.v2.base.list,
        set_parameter_integer=>prefix.v2.base.set_integer,get_parameter_integer=>prefix.v2.base.get_integer,
        set_parameter_boolean=>prefix.v2.base.set_boolean,get_parameter_boolean=>prefix.v2.base.get_boolean,
        set_parameter_string=>prefix.v2.base.set_string,get_parameter_string=>prefix.v2.base.get_string,
        query_input_colorspace=>prefix.v2.base.query,encode_image=>prefix.v2.base.encode,get_compressed_data=>prefix.v2.base.packet,
        query_input_colorspace2=>prefix.v2.query2,query_encoded_size=>prefix.size,minimum_required_libheif_version=>prefix.min,
        start_sequence_encoding=>start,encode_sequence_frame=>frame,end_sequence_encoding=>end,
        get_compressed_data2=>packet2,does_indicate_keyframes=>keys);
}
