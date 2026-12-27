// SPDX-License-Identifier: LGPL-3.0-or-later
//! Native codec plugins. Registry locks never span a plugin callback. Active
//! sessions own a reference to the module, including after explicit unload.
use crate::{
    Error, Failure, NULL, UNSUPPORTED,
    context::{Context, Handle},
    error,
    ffi::*,
    guarded,
    image::Image,
    options::Options,
};
use std::{
    ffi::{CStr, CString, c_char, c_void},
    ptr,
    sync::{Arc, Mutex, MutexGuard},
};
mod decoder;
mod lifecycle;
pub(crate) use lifecycle::{deinitialize, ensure_initialized, initialize};
mod encoder;
pub(crate) use decoder::packet::{frame_packet, jpeg_area, jpeg_format};
pub(crate) use decoder::stream::Stream;
pub(crate) use decoder::{Selected, available, render_frame, select, select_format};
pub(crate) use encoder::{Session, encoders, sequence::Encoding};
type Void = *mut c_void;
type Hook = Option<unsafe extern "C" fn()>;
type Name = Option<unsafe extern "C" fn() -> *const c_char>;
type New = Option<unsafe extern "C" fn(*mut Void) -> Error>;
type Free = Option<unsafe extern "C" fn(Void)>;
const VERSION: Error = error(5, 2003, c"Unsupported plugin version");
const LOAD: Error = error(11, 6000, c"Cannot load plugin");
fn check(e: Error) -> Result<(), Error> {
    if e.code == 0 { Ok(()) } else { Err(e) }
}
#[repr(C)]
struct PluginInfo {
    version: i32,
    kind: i32,
    plugin: *const c_void,
    internal: Void,
}
#[cfg(unix)]
#[cfg_attr(not(target_vendor = "apple"), link(name = "dl"))]
unsafe extern "C" {
    fn dlopen(name: *const c_char, flags: i32) -> Void;
    fn dlsym(lib: Void, symbol: *const c_char) -> Void;
    fn dlclose(lib: Void) -> i32;
}
#[cfg(windows)]
#[link(name = "kernel32")]
unsafe extern "system" {
    fn LoadLibraryExW(file: *const u16, reserved: Void, flags: u32) -> Void;
    fn FreeLibrary(handle: Void) -> i32;
    fn GetProcAddress(handle: Void, name: *const c_char) -> Void;
}
struct Module(Void);
impl Drop for Module {
    fn drop(&mut self) {
        // SAFETY: only a successful dlopen constructs this owner.
        unsafe {
            #[cfg(unix)]
            dlclose(self.0);
            #[cfg(windows)]
            FreeLibrary(self.0);
        }
    }
}
pub(crate) struct Registration {
    info: *const PluginInfo,
    raw: *const c_void,
    pub(crate) encoder: Option<crate::encoder::Descriptor>,
    decoder: Option<decoder::Descriptor>,
    cleanup: Hook,
    _module: Option<Module>,
}
// SAFETY: the plugin API requires static, immutable callback tables. The
// registration pins the module, mutable codec state lives in private sessions.
unsafe impl Send for Registration {}
// SAFETY: plugin metadata queries are shared; mutations use the registry mutex.
unsafe impl Sync for Registration {}
impl Drop for Registration {
    fn drop(&mut self) {
        if let Some(f) = self.cleanup {
            // SAFETY: this is the last user, with module still loaded.
            unsafe { f() }
        }
    }
}
struct Entry {
    reg: Arc<Registration>,
    count: usize,
}
static PLUGINS: Mutex<Vec<Entry>> = Mutex::new(Vec::new());
fn registry() -> MutexGuard<'static, Vec<Entry>> {
    PLUGINS.lock().unwrap_or_else(|e| e.into_inner())
}
fn snapshot() -> Vec<Arc<Registration>> {
    ensure_initialized();
    registry().iter().map(|e| e.reg.clone()).collect()
}
fn clear() {
    let old = std::mem::take(&mut *registry());
    drop(old)
}
unsafe fn label(cb: Name) -> Result<CString, Error> {
    // SAFETY: callback returns a plugin-owned terminated name.
    unsafe { text(cb.ok_or(BAD)?()) }.ok_or(BAD)
}
unsafe fn register(
    kind: i32,
    p: *const c_void,
    info: *const PluginInfo,
    module: Option<Module>,
) -> Result<(), Error> {
    if p.is_null() {
        return Err(NULL);
    }
    if let Some(existing) = registry()
        .iter_mut()
        .find(|e| e.reg.raw == p && e.reg.info == info)
    {
        if module.is_some() {
            existing.count += 1
        }
        return Ok(());
    }
    // SAFETY: every supported table starts with an integer version.
    let v = unsafe { *p.cast::<i32>() };
    let mut r = Registration {
        raw: p,
        info,
        encoder: None,
        decoder: None,
        cleanup: None,
        _module: module,
    };
    let dynamic = !info.is_null();
    let init = match kind {
        0 if (1..=4).contains(&v) => {
            // SAFETY: read only fields defined by the supplied plugin version.
            unsafe { encoder::configure(&mut r, v, dynamic)? }
        }
        1 if (1..=6).contains(&v) => {
            // SAFETY: as above, for the decoder ABI.
            unsafe { decoder::configure(&mut r, v, dynamic)? }
        }
        _ => return Err(VERSION),
    };
    if let Some(f) = init {
        // SAFETY: the module is pinned and the version checked.
        unsafe { f() }
    }
    registry().push(Entry {
        reg: Arc::new(r),
        count: 1,
    });
    Ok(())
}
macro_rules! registration {
    ($name:ident,$kind:expr) => {
        #[unsafe(no_mangle)]
        unsafe extern "C" fn $name(p: *const c_void) -> Error {
            // SAFETY: statically registered tables remain live through deinit.
            guarded(|| unsafe { register($kind, p, ptr::null(), None) })
        }
    };
}
registration!(heif_register_decoder_plugin, 1);
registration!(heif_register_encoder_plugin, 0);
#[unsafe(no_mangle)]
unsafe extern "C" fn heif_register_decoder(_c: *mut Context, p: *const c_void) -> Error {
    // SAFETY: the legacy entry point has the same table contract.
    unsafe { heif_register_decoder_plugin(p) }
}
fn load(path: &CStr) -> Result<*const PluginInfo, Error> {
    // SAFETY: trusted native plugin path. RTLD_NOW resolves all
    // functions before registration. The owned module pins plugin_info.
    unsafe {
        #[cfg(unix)]
        let handle = dlopen(path.as_ptr(), 2);
        #[cfg(windows)]
        let handle = {
            use std::os::windows::ffi::OsStrExt;
            use std::path::{Path, absolute};

            const LOAD_WITH_ALTERED_SEARCH_PATH: u32 = 8;
            let path = Path::new(path.to_str().map_err(|_| BAD)?);
            // Keep the system search for a bare DLL name. For a path, search
            // the codec's own directory for dependent DLLs first. The flag
            // requires an absolute path and does not change process-wide PATH.
            let (path, flags) = if path.parent().is_some_and(|p| !p.as_os_str().is_empty()) {
                (
                    absolute(path).map_err(|_| LOAD)?,
                    LOAD_WITH_ALTERED_SEARCH_PATH,
                )
            } else {
                (path.to_owned(), 0)
            };
            let file: Vec<_> = path.as_os_str().encode_wide().chain([0]).collect();
            LoadLibraryExW(file.as_ptr(), ptr::null_mut(), flags)
        };
        if handle.is_null() {
            return Err(LOAD);
        }
        let module = Module(handle);
        #[cfg(unix)]
        let p = dlsym(handle, c"plugin_info".as_ptr()).cast::<PluginInfo>();
        #[cfg(windows)]
        let p = GetProcAddress(handle, c"plugin_info".as_ptr()).cast::<PluginInfo>();
        if p.is_null() || (*p).version != 1 {
            return Err(LOAD);
        }
        register((*p).kind, (*p).plugin, p, Some(module))?;
        Ok(p)
    }
}
#[unsafe(no_mangle)]
unsafe extern "C" fn heif_load_plugin(
    file: *const c_char,
    out: Option<&mut *const PluginInfo>,
) -> Error {
    guarded(|| {
        if !cfg!(feature = "plugin-loading") {
            return Err(crate::UNSUPPORTED);
        }
        // SAFETY: the caller supplies a null or terminated path.
        let name = unsafe { text(file) }.ok_or(NULL)?;
        let result = load(&name);
        put(out, result.as_ref().copied().unwrap_or(ptr::null()));
        result.map(|_| ())
    })
}
#[unsafe(no_mangle)]
extern "C" fn heif_unload_plugin(p: *const PluginInfo) -> Error {
    guarded(|| {
        if !cfg!(feature = "plugin-loading") {
            return Err(crate::UNSUPPORTED);
        }
        if p.is_null() {
            return Err(NULL);
        }
        let mut entries = registry();
        let k = entries.iter().position(|e| e.reg.info == p).ok_or(error(
            11,
            6001,
            c"Plugin is not loaded",
        ))?;
        entries[k].count -= 1;
        if entries[k].count == 0 {
            let entry = entries.remove(k);
            drop(entries);
            drop(entry);
        }
        Ok(())
    })
}
#[unsafe(no_mangle)]
unsafe extern "C" fn heif_load_plugins(
    dir: *const c_char,
    out: *mut *const PluginInfo,
    n: Option<&mut i32>,
    cap: i32,
) -> Error {
    guarded(|| {
        if !cfg!(feature = "plugin-loading") {
            put(n, 0);
            return Err(crate::UNSUPPORTED);
        }
        // SAFETY: path is null or terminated.
        let name = unsafe { text(dir) }.ok_or(NULL)?;
        let mut count = 0;
        let limit = if out.is_null() { i32::MAX } else { cap };
        let status = scan(&name, limit, |plugin| {
            if !out.is_null() {
                // SAFETY: scan delivers at most cap successful registrations.
                unsafe { out.add(count as usize).write(plugin) }
            }
            count += 1;
        });
        if !out.is_null() && count < cap {
            // SAFETY: spare array entry for the optional terminator.
            unsafe { out.add(count as usize).write(ptr::null()) }
        }
        put(n, count);
        status
    })
}
fn scan(
    dir: &CStr,
    mut remaining: i32,
    mut loaded: impl FnMut(*const PluginInfo),
) -> Result<(), Error> {
    #[cfg(unix)]
    let dir = {
        use std::os::unix::ffi::OsStrExt;
        std::ffi::OsStr::from_bytes(dir.to_bytes())
    };
    #[cfg(windows)]
    let dir = std::ffi::OsStr::new(dir.to_str().map_err(|_| BAD)?);
    // libheif treats absent and empty directories as empty search results.
    let files = std::fs::read_dir(dir).into_iter().flatten();
    let mut status = Ok(());
    for entry in files.flatten() {
        if remaining <= 0 {
            break;
        }
        let path = entry.path();
        let module = path.extension().is_some_and(|ext| {
            if cfg!(windows) {
                ext.eq_ignore_ascii_case("dll")
            } else {
                ext == "so" || (cfg!(target_vendor = "apple") && ext == "dylib")
            }
        });
        if !module || !path.is_file() {
            continue;
        }
        #[cfg(windows)]
        let bytes = path.to_str().ok_or(BAD)?.as_bytes();
        #[cfg(unix)]
        let bytes = path.as_os_str().as_encoded_bytes();
        let name = CString::new(bytes).map_err(|_| BAD)?;
        match load(&name) {
            Ok(plugin) => {
                loaded(plugin);
                remaining -= 1;
            }
            Err(e) => status = Err(e),
        }
    }
    status
}

fn directories() -> Vec<CString> {
    if !cfg!(feature = "plugin-loading") {
        return Vec::new();
    }
    let paths = std::env::var_os("LIBHEIF_PLUGIN_PATH")
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| {
            option_env!("LIBHEIF_PLUGIN_DIRECTORY")
                .unwrap_or("/usr/local/lib/libheif")
                .into()
        });
    // std::getline keeps internal empty fields but omits a final empty one.
    let bytes = paths.as_encoded_bytes();
    let separator = if cfg!(windows) { b';' } else { b':' };
    bytes
        .strip_suffix(&[separator])
        .unwrap_or(bytes)
        .split(|&b| b == separator)
        .filter_map(|p| CString::new(p).ok())
        .collect()
}

#[unsafe(no_mangle)]
extern "C" fn heif_get_plugin_directories() -> *mut *mut c_char {
    let mut v: Vec<_> = directories().into_iter().map(CString::into_raw).collect();
    v.push(ptr::null_mut());
    Box::into_raw(v.into_boxed_slice()).cast()
}
#[unsafe(no_mangle)]
unsafe extern "C" fn heif_free_plugin_directories(p: *mut *mut c_char) {
    if p.is_null() {
        return;
    }
    // SAFETY: caller transfers an unmodified, null-terminated directory array.
    unsafe {
        let mut k = 0;
        while !(*p.add(k)).is_null() {
            drop(CString::from_raw(*p.add(k)));
            k += 1
        }
        drop(Box::from_raw(ptr::slice_from_raw_parts_mut(p, k + 1)))
    }
}

#[cfg(all(
    test,
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64")
))]
#[test]
fn c_layout() {
    crate::layout::fields!("heif_plugin_info",PluginInfo, version=>version, type=>kind, plugin=>plugin, internal_handle=>internal);
}
