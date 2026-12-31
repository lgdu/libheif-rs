// SPDX-License-Identifier: LGPL-3.0-or-later
//! Encoder selection is independent for the main picture and the auxiliary
//! tracks. Never reuse one library's handle with another library's bridge.
use super::*;
use crate::AlphaOptions;
use std::ffi::{CStr, c_char};

/// Optional encoders are listed even when their Cargo feature is disabled.
/// An explicit selection never falls back to a different implementation.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum EncoderBackend {
    #[cfg(heif_av1)]
    #[default]
    Aom,
    #[cfg(heif_av1)]
    Rav1e,
    #[cfg(heif_av1)]
    Svt,
    #[cfg(not(heif_av1))]
    #[default]
    X265,
    #[cfg(not(heif_av1))]
    Kvazaar,
}

/// Per-encoder controls. `None` keeps the backend's default speed.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct EncoderChoice {
    pub backend: EncoderBackend,
    pub speed: Option<u8>,
}

impl From<EncoderBackend> for EncoderChoice {
    fn from(backend: EncoderBackend) -> Self {
        Self {
            backend,
            speed: None,
        }
    }
}

/// Private snapshot preserves the public two-field EncoderChoice API.
#[derive(Clone, Copy, Default)]
pub(super) struct EncoderSettings {
    pub(super) choice: EncoderChoice,
    pub(super) quantizers: Option<(u32, u32)>,
    #[cfg(heif_av1)]
    pub(super) parameters: Option<crate::Av1EncoderParameters>,
}

impl From<EncoderChoice> for EncoderSettings {
    fn from(choice: EncoderChoice) -> Self {
        Self {
            choice,
            ..Self::default()
        }
    }
}

#[cfg(heif_av1)]
impl From<crate::Av1EncoderParameters> for EncoderSettings {
    fn from(options: crate::Av1EncoderParameters) -> Self {
        Self {
            choice: options.choice(),
            parameters: Some(options),
            quantizers: None,
        }
    }
}

struct Api {
    #[cfg(not(heif_av1))]
    open: unsafe extern "C" fn(&Config, &mut Packet, i32, i32) -> *mut c_void,
    #[cfg(heif_av1)]
    open: unsafe extern "C" fn(
        &Config,
        &mut Packet,
        i32,
        i32,
        *const crate::parameters::Native,
    ) -> *mut c_void,
    push: Push,
    close: Close,
    version: unsafe extern "C" fn() -> *const c_char,
}

type Push = unsafe extern "C" fn(*mut c_void, *const u8, usize, i64, &mut Packet) -> i32;
type Close = unsafe extern "C" fn(*mut c_void);

// Place bindings in separate scopes so unavailable plugins introduce no
// link-time references, even in a build with only the default encoder.
// Pass the open symbol and its optional AV1 argument together. In Rust
// 1.101 a cfg on a foreign argument can drop the function's link_name.
macro_rules! plugin {
    ($feature:literal, $name:literal, $open:ident $(, $options:ty)?) => {{
        #[cfg(feature = $feature)]
        {
            unsafe extern "C" {
                fn $open(
                    c: &Config,
                    h: &mut Packet,
                    still: i32,
                    speed: i32,
                    $(options: $options,)?
                ) -> *mut c_void;
                #[link_name = concat!("heif_rs_", $name, "_push")]
                fn submit(
                    ctx: *mut c_void,
                    data: *const u8,
                    len: usize,
                    index: i64,
                    out: &mut Packet,
                ) -> i32;
                #[link_name = concat!("heif_rs_", $name, "_close")]
                fn release(ctx: *mut c_void);
                #[link_name = concat!("heif_rs_", $name, "_version")]
                fn version() -> *const c_char;
            }
            Some(&Api {
                open: $open,
                push: submit,
                close: release,
                version,
            })
        }
        #[cfg(not(feature = $feature))]
        {
            None
        }
    }};
}

impl EncoderBackend {
    fn api(self) -> Option<&'static Api> {
        match self {
            #[cfg(heif_av1)]
            Self::Rav1e => plugin!(
                "rav1e",
                "rav1e",
                heif_rs_rav1e_open,
                *const crate::parameters::Native
            ),
            #[cfg(heif_av1)]
            Self::Svt => plugin!(
                "svt",
                "svt",
                heif_rs_svt_open,
                *const crate::parameters::Native
            ),
            #[cfg(not(heif_av1))]
            Self::Kvazaar => plugin!("kvazaar", "kvazaar", heif_rs_kvazaar_open),
            _ => None,
        }
    }

    pub fn available(self) -> bool {
        self == Self::default() || self.api().is_some()
    }

    /// Version of the selected library, or `None` when disabled.
    pub fn version(self) -> Option<&'static str> {
        if self == Self::default() {
            return Some(super::super::version());
        }
        // SAFETY: the selected plugin returns a permanent NUL-terminated string.
        let p = unsafe { (self.api()?.version)() };
        if p.is_null() {
            return None;
        }
        // SAFETY: see the library lifetime and string contract above.
        unsafe { CStr::from_ptr(p) }.to_str().ok()
    }
}

impl EncoderChoice {
    pub(super) fn check(self, threads: u32) -> Result<(), EncodeError> {
        use EncodeError::Invalid;
        if !self.backend.available() {
            return Err(EncodeError::BackendUnavailable(self.backend));
        }
        if !(1..=64).contains(&threads) {
            return Err(Invalid("thread count"));
        }
        #[cfg(heif_av1)]
        if self.backend != EncoderBackend::Aom {
            if threads > 16 {
                return Err(Invalid("AV1 plugin thread count"));
            }
            let limit = if self.backend == EncoderBackend::Rav1e {
                10
            } else {
                13
            };
            if self.speed.is_some_and(|s| s > limit) {
                return Err(Invalid("encoder speed"));
            }
            return Ok(());
        }
        if self.speed.is_some() {
            return Err(Invalid("speed unavailable on this encoder"));
        }
        Ok(())
    }

    fn check_layout(self, c: &Config, still: bool) -> Result<(), EncodeError> {
        use EncodeError::Invalid;
        self.check(c.threads)?;
        if c.quality > 100 {
            return Err(Invalid("quality"));
        }
        if self.backend == EncoderBackend::default() {
            return Ok(());
        }
        if c.b_frames != 0 || c.open_gop != 0 || c.b_pyramid != 0 {
            return Err(Invalid("GOP unavailable on this encoder"));
        }
        #[cfg(heif_av1)]
        {
            if c.lossless != 0
                && (self.backend != EncoderBackend::Svt || crate::parameters::svt_api() < 3)
            {
                return Err(Invalid("lossless requires libaom or SVT-AV1 3+"));
            }
            if self.backend == EncoderBackend::Svt {
                if c.chroma != 1 || c.depth > 10 {
                    return Err(Invalid("SVT-AV1 requires 8/10-bit 4:2:0"));
                }
                if c.width < 64 || c.height < 64 || (c.width | c.height) % 2 != 0 {
                    return Err(Invalid("SVT-AV1 dimensions"));
                }
            } else if !still && (c.width < 16 || c.height < 16) {
                return Err(Invalid("rav1e sequence dimensions"));
            }
        }
        #[cfg(not(heif_av1))]
        {
            let _ = still;
            if c.depth != 8 || c.chroma > 1 || (c.width | c.height) % 8 != 0 {
                return Err(Invalid(
                    "Kvazaar requires aligned 8-bit monochrome or 4:2:0",
                ));
            }
        }
        Ok(())
    }
}

pub(super) struct Encoder {
    ptr: NonNull<c_void>,
    push: Push,
    close: Close,
    pub(super) backend: EncoderBackend,
}

impl Drop for Encoder {
    fn drop(&mut self) {
        // SAFETY: start pairs each owned handle with its matching destructor.
        unsafe { (self.close)(self.ptr.as_ptr()) };
    }
}

impl Encoder {
    pub(super) fn start(
        c: &Config,
        settings: EncoderSettings,
        still: bool,
        headers: &mut Packet,
    ) -> Result<Self, EncodeError> {
        let choice = settings.choice;
        choice.check_layout(c, still)?;
        let backend = choice.backend;
        if let Some(api) = backend.api() {
            // SAFETY: config is validated. The bridge copies it and borrows no Rust data.
            let handle = unsafe {
                (api.open)(
                    c,
                    headers,
                    still.into(),
                    choice.speed.map_or(-1, i32::from),
                    #[cfg(heif_av1)]
                    settings
                        .parameters
                        .as_ref()
                        .map_or(ptr::null(), |p| &p.native),
                )
            };
            return Ok(Self {
                ptr: NonNull::new(handle).ok_or(EncodeError::BackendFailed(backend))?,
                push: api.push,
                close: api.close,
                backend,
            });
        }
        if still || backend != EncoderBackend::default() {
            return Err(EncodeError::BackendUnavailable(backend));
        }
        // SAFETY: the default bridge accepts the validated layout and initializes headers.
        let Some(ptr) = NonNull::new(unsafe { open(c, headers) }) else {
            #[cfg(not(heif_av1))]
            // SAFETY: null disables timing. This only queries the supported bit depth.
            if unsafe { super::super::heif_rs_x265_api(c.depth, ptr::null_mut()) }.is_null() {
                return Err(EncodeError::UnsupportedBitDepth(c.depth as u8));
            }
            return Err(EncodeError::Codec);
        };
        Ok(Self {
            ptr,
            push,
            close,
            backend,
        })
    }

    pub(super) fn step(
        &mut self,
        input: Option<&[u8]>,
        index: usize,
    ) -> Result<Option<Packet>, EncodeError> {
        let mut packet = Packet::EMPTY;
        let (data, len) = input.map_or((ptr::null(), 0), |p| (p.as_ptr(), p.len()));
        // SAFETY: the input was prepared for this layout. Each bridge checks its
        // length, copies input synchronously and accepts null for draining.
        match unsafe { (self.push)(self.ptr.as_ptr(), data, len, index as i64, &mut packet) } {
            0 => Ok(None),
            1 => Ok(Some(packet)),
            _ if self.backend == EncoderBackend::default() => Err(EncodeError::Codec),
            _ => Err(EncodeError::BackendFailed(self.backend)),
        }
    }
}

/// Encode an opaque planar still using the requested encoder and thread budget.
pub fn encode_planar_with_backend(
    image: &PlanarImage,
    mode: EncodeMode,
    threads: u32,
    choice: EncoderChoice,
) -> Result<Vec<u8>, EncodeError> {
    choice.check(threads)?;
    if choice.backend == EncoderBackend::default() {
        return super::super::encode_planar_with_threads(image, mode, threads);
    }
    still(image, mode, threads, choice.into(), false)
}

#[cfg(heif_av1)]
impl crate::Av1EncoderParameters {
    /// Encode an opaque planar still with these plugin settings. Resample
    /// YCbCr to the requested chroma at the original bit depth. The default
    /// libheif 4:2:0 ↔ 4:2:2 path can round-trip through RGB and alter luma.
    /// Use [`Self::set_only_use_preferred_chroma_algorithm`] to preserve Y.
    pub fn encode_planar(&self, image: &PlanarImage) -> Result<Vec<u8>, EncodeError> {
        let converted = self.convert(image, SequenceProfile::default(), None)?;
        still(
            converted.as_ref().unwrap_or(image),
            EncodeMode::Lossy(self.quality()),
            self.threads(),
            (*self).into(),
            false,
        )
    }
}

/// Choose color and Alpha encoders independently. The planes may have different
/// bit depths. Alpha must be monochrome and have the same visible dimensions.
pub fn encode_planar_with_alpha_backends(
    image: &PlanarImage,
    alpha: &PlanarImage,
    options: AlphaOptions,
    color: EncoderChoice,
    mask: EncoderChoice,
) -> Result<Vec<u8>, EncodeError> {
    if (image.width, image.height) != (alpha.width, alpha.height) || alpha.format.plane_count() != 1
    {
        return Err(EncodeError::Invalid("Alpha layout"));
    }
    let threads = options.threads.unwrap_or(1);
    mask.check(threads)?;
    if mask.backend == EncoderBackend::default() && color.backend == EncoderBackend::default() {
        color.check(threads)?;
        return crate::encode_planar_with_alpha_depth(
            image,
            &alpha.bytes,
            alpha.format.bit_depth(),
            options,
        );
    }
    alpha
        .validate()
        .map_err(|_| EncodeError::Invalid("Alpha samples"))?;
    let main = encode_planar_with_backend(image, options.color, threads, color)?;
    let aux = if mask.backend == EncoderBackend::default() {
        super::super::encode_alpha(
            &alpha.bytes,
            alpha.width,
            alpha.height,
            alpha.format,
            options,
            None,
        )?
    } else {
        still(alpha, options.alpha, threads, mask.into(), true)?
    };
    heif_core::mux_alpha(&main, &aux, options.premultiplied).map_err(container)
}

fn still(
    image: &PlanarImage,
    mode: EncodeMode,
    threads: u32,
    settings: EncoderSettings,
    alpha: bool,
) -> Result<Vec<u8>, EncodeError> {
    let choice = settings.choice;
    use EncodeError::{Invalid, Limit, Packet as InvalidPacket};
    if image.source_color != heif_pixels::ENCODE_COLOR && !alpha {
        return Err(Invalid("expected full-range NCLX 1/13/6"));
    }
    let (w, h) = (image.width, image.height);
    if w == 0 || h == 0 {
        return Err(Invalid("dimensions"));
    }
    if w > 65535 || h > 65535 {
        return Err(Limit);
    }
    let align = |n: u32| match choice.backend {
        #[cfg(heif_av1)]
        EncoderBackend::Svt => n.max(64).next_multiple_of(2),
        #[cfg(not(heif_av1))]
        EncoderBackend::Kvazaar => n.next_multiple_of(8),
        _ => n,
    };
    let (width, height) = (align(w), align(h));
    if width > 65535 || height > 65535 || width * height > crate::MAX_PIXELS {
        return Err(Limit);
    }
    let format = image.format;
    let color = heif_pixels::ENCODE_COLOR;
    let config = Config {
        width,
        height,
        depth: format.bit_depth().into(),
        chroma: format.chroma_id().into(),
        lossless: u32::from(mode == EncodeMode::Lossless),
        quality: match mode {
            EncodeMode::Lossy(q) => q.into(),
            EncodeMode::Lossless => 100,
        },
        threads,
        keyint: 1,
        primaries: color.primaries.into(),
        transfer: color.transfer.into(),
        matrix: color.matrix.into(),
        full_range: 1,
        timescale: 25,
        first_duration: 1,
        b_frames: 0,
        open_gop: 0,
        b_pyramid: 0,
        keyint_min: 0,
        content: 1,
        alpha: alpha.into(),
        gop: 0,
        min_q: 0,
        max_q: 63,
    };
    let input = prepare_planar(&image.bytes, w, h, format, width, height).map_err(|e| match e {
        PixelError::Limit => Limit,
        _ => Invalid("planar samples"),
    })?;
    let mut headers = Packet::EMPTY;
    let mut enc = Encoder::start(&config, settings, true, &mut headers)?;
    #[cfg(not(heif_av1))]
    // SAFETY: open is the most recent call. Preserve its headers before submission.
    let params = unsafe { enc.bytes(&headers)? }.to_vec();
    let packet = match enc.step(Some(&input), 0)? {
        Some(p) => p,
        None => enc.step(None, 0)?.ok_or(InvalidPacket)?,
    };
    if packet.index != 0 || packet.sync == 0 {
        return Err(InvalidPacket);
    }
    // SAFETY: no further calls are made while the packet is borrowed.
    let bytes = unsafe { enc.bytes(&packet)? };
    #[cfg(heif_av1)]
    {
        let config = av1_config(bytes, width, height, format)?;
        heif_core::SingleImage::Avif {
            config,
            packet: bytes,
        }
        .mux_avif_cropped(
            (w, h),
            (width, height),
            format.bit_depth(),
            format.chroma_id(),
        )
        .map_err(container)
    }
    #[cfg(not(heif_av1))]
    {
        let mut nals = Vec::new();
        for mut rest in [params.as_slice(), bytes] {
            while !rest.is_empty() {
                let (prefix, tail) = rest.split_at_checked(4).ok_or(InvalidPacket)?;
                let size = u32::from_be_bytes(prefix.try_into().unwrap()) as usize;
                let (nal, tail) = tail.split_at_checked(size).ok_or(InvalidPacket)?;
                if nal.len() < 3 || nals.len() >= 65536 {
                    return Err(InvalidPacket);
                }
                nals.push(nal);
                rest = tail;
            }
        }
        mux::heic_coded(
            &nals,
            w,
            h,
            format,
            super::super::Color::Planar,
            (width, height),
        )
    }
}

#[cfg(heif_av1)]
pub(super) fn av1_config(
    data: &[u8],
    w: u32,
    h: u32,
    format: Format,
) -> Result<[u8; 4], EncodeError> {
    unsafe extern "C" {
        fn heif_rs_av1_encoder_config(
            data: *const u8,
            len: usize,
            w: u32,
            h: u32,
            depth: i32,
            chroma: i32,
            out: &mut [u8; 4],
        ) -> i32;
    }
    let mut out = [0u8; 4];
    // SAFETY: the dav1d parser reads the borrowed OBUs synchronously, writing four bytes.
    let ok = unsafe {
        heif_rs_av1_encoder_config(
            data.as_ptr(),
            data.len(),
            w,
            h,
            format.bit_depth().into(),
            format.chroma_id().into(),
            &mut out,
        )
    };
    match ok {
        1 => Ok(out),
        2 => {
            out[1] |= mux::level(data, out[1] >> 5).ok_or(EncodeError::Packet)?;
            Ok(out)
        }
        _ => Err(EncodeError::Packet),
    }
}
