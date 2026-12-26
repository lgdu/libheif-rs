// SPDX-License-Identifier: LGPL-3.0-or-later
use super::*;
use heif_core::{SequenceConfig, SequenceWriter, SingleImage, vvc};
use std::sync::{Mutex, MutexGuard, TryLockError};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EncoderBackend {
    Vvenc,
    Uvg266,
}

impl EncoderBackend {
    pub fn available(self) -> bool {
        match self {
            Self::Vvenc => cfg!(feature = "vvenc"),
            Self::Uvg266 => cfg!(feature = "uvg266"),
        }
    }
}

/// Picture structure for a sequence. Unrestricted leaves the backend's
/// native GOP policy in place. Only VVenC reorders by default.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Gop {
    #[default]
    Intra,
    LowDelay,
    Unrestricted,
}

/// Options shared by the still and animation encoders. The default selects
/// VVenC unless only uvg266 was built. Both support 8-bit I400 and I420.
/// VVenC also accepts their 10-bit variants. uvg266 allows a single live
/// encoder, returning [`Error::EncoderBusy`] on concurrent use.
#[derive(Clone, Copy, Debug)]
pub struct EncoderOptions {
    pub backend: EncoderBackend,
    /// Scale from 0 to 100, corresponding to the libheif plugin's QP mapping.
    pub quality: u8,
    /// Both reference encoders lack a verified lossless mode. The strict
    /// entry points reject this request before submitting any pixels.
    pub lossless: bool,
    pub gop: Gop,
    /// Intra period. Zero preserves the backend default. Ignored in intra mode.
    pub keyint: u32,
}
impl Default for EncoderOptions {
    fn default() -> Self {
        Self {
            backend: if cfg!(feature = "uvg266") && !cfg!(feature = "vvenc") {
                EncoderBackend::Uvg266
            } else {
                EncoderBackend::Vvenc
            },
            quality: 50,
            lossless: false,
            gop: Gop::Intra,
            keyint: 0,
        }
    }
}

/// Effect of a libheif 1.23.7 lossless request. Neither encoder guarantees
/// that its output can be reconstructed losslessly.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LosslessEffect {
    NotRequested,
    /// libheif stores the flag but still configures the usual lossy QP.
    IgnoredByVvenc,
    /// The flag reaches the encoder. uvg266 0.8.1 can emit unreadable VVC.
    ForwardedToUvg266,
}

impl EncoderOptions {
    /// Read the current plugin setting in libheif's generic string format.
    /// The lossless value is the requested flag, not a guarantee.
    pub fn get(&self, name: &str) -> Result<String> {
        match name {
            "quality" => Ok(self.quality.to_string()),
            "lossless" => Ok(u8::from(self.lossless).to_string()),
            _ => Err(Error::Unsupported("encoder parameter")),
        }
    }

    /// Apply libheif's generic string conversions. Quality takes a decimal
    /// prefix, while only "1" and "true" enable the lossless flag.
    pub fn set(&mut self, name: &str, value: &str) -> Result<()> {
        use heif_core::parameters::{boolean, integer};
        match name {
            "quality" => self.set_quality(integer(value).ok_or(Error::Invalid("quality"))?),
            "lossless" => self.set_lossless(boolean(value)),
            _ => Err(Error::Unsupported("encoder parameter")),
        }
    }

    /// Set quality in the inclusive range 0..=100. An invalid value leaves
    /// the previous setting intact.
    pub fn set_quality(&mut self, quality: i32) -> Result<()> {
        if !(0..=100).contains(&quality) {
            return Err(Error::Invalid("quality"));
        }
        self.quality = quality as u8;
        Ok(())
    }

    /// Store the request independently of quality, as both plugins do.
    pub fn set_lossless(&mut self, lossless: bool) -> Result<()> {
        self.lossless = lossless;
        Ok(())
    }

    /// Predict how the explicit libheif compatibility entry points handle
    /// the current lossless setting.
    pub fn libheif_lossless_effect(&self) -> LosslessEffect {
        match (self.lossless, self.backend) {
            (false, _) => LosslessEffect::NotRequested,
            (true, EncoderBackend::Vvenc) => LosslessEffect::IgnoredByVvenc,
            (true, EncoderBackend::Uvg266) => LosslessEffect::ForwardedToUvg266,
        }
    }

    fn validate(self, allow_unverified_lossless: bool) -> Result<()> {
        if self.quality > 100 || self.keyint > 1_000_000 {
            return Err(Error::Invalid("encoder options"));
        }
        if !self.backend.available() {
            return Err(Error::EncoderUnavailable(self.backend));
        }
        if self.lossless && !allow_unverified_lossless {
            return Err(Error::Unsupported("lossless VVC encoding"));
        }
        Ok(())
    }
}

#[repr(C)]
struct Config {
    uvg: c_int,
    width: c_int,
    height: c_int,
    depth: c_int,
    chroma: c_int,
    full: c_int,
    primaries: c_int,
    transfer: c_int,
    matrix: c_int,
    quality: c_int,
    lossless: c_int,
    gop: c_int,
    keyint: c_int,
    duration: c_int,
    timescale: c_int,
}

unsafe extern "C" {
    fn heif_rs_vvc_encoder(cfg: &Config) -> *mut c_void;
    fn heif_rs_vvc_free(encoder: *mut c_void);
    fn heif_rs_vvc_encode(
        encoder: *mut c_void,
        data: *const u8,
        index: i64,
        out: *mut *const u8,
        pts: *mut i64,
    ) -> c_int;
}

// Internal bridge status for a successful VVenC flush without an access
// unit and without encodeDone. Never resubmit input or retry a codec error.
const DRAIN_PENDING: c_int = -2;

fn poll_packet(mut retries: usize, mut step: impl FnMut() -> c_int) -> Result<c_int> {
    loop {
        let size = step();
        if size != DRAIN_PENDING {
            return (size >= 0).then_some(size).ok_or(Error::Encode);
        }
        retries = retries.checked_sub(1).ok_or(Error::Encode)?;
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
}

struct Sample {
    bytes: Vec<u8>,
    index: usize,
    sync: bool,
}

// uvg266's API permits a single open encoder. Do not deadlock a caller
// holding another live stream on the same thread.
static UVG: Mutex<()> = Mutex::new(());

struct Encoder {
    ptr: NonNull<c_void>,
    format: Format,
    config: Option<Vec<u8>>,
    _exclusive: Option<MutexGuard<'static, ()>>,
}
impl Drop for Encoder {
    fn drop(&mut self) {
        // SAFETY: this handle is uniquely owned until Drop. The uvg guard
        // is released only after encoder_close has finished.
        unsafe { heif_rs_vvc_free(self.ptr.as_ptr()) }
    }
}

impl Encoder {
    fn new(
        image: &PlanarImage,
        options: EncoderOptions,
        still: bool,
        duration: u32,
        timescale: u32,
    ) -> Result<Self> {
        // The still and sequence entry points validate options including
        // the requested lossless policy before opening this encoder.
        let (w, h) = (image.width, image.height);
        if !(64..=16384).contains(&w)
            || !(64..=16384).contains(&h)
            || w % 8 != 0
            || h % 8 != 0
            || w * h > 48 << 20
        {
            return Err(Error::Unsupported("encoder dimensions"));
        }
        let format = image.format;
        let uvg = options.backend == EncoderBackend::Uvg266;
        if (uvg && format.bit_depth() != 8)
            || !matches!(
                format,
                Format::I400 | Format::I400p10 | Format::I420 | Format::I420p10
            )
        {
            return Err(Error::Unsupported("encoder pixel format"));
        }
        // Native frame-rate fields are signed. Keep their products in
        // range, while the original timing is retained by the writer.
        let (mut a, mut b) = (timescale, duration);
        while b != 0 {
            (a, b) = (b, a % b);
        }
        if a == 0 || timescale == 0 || duration == 0 {
            return Err(Error::Invalid("frame rate"));
        }
        let (timescale, duration) = if u64::from(timescale) * u64::from(duration) > i32::MAX as u64
        {
            (timescale / a, duration / a)
        } else {
            (timescale, duration)
        };
        // VVenC derives a whole-frame intra period by integer division.
        // A rate below 1 fps would make the default period zero.
        if (!uvg && timescale < duration)
            || timescale > 1_000_000
            || duration > 1_000_000
            || u64::from(timescale) * u64::from(duration) > i32::MAX as u64
            || timescale > 1000 * duration
        {
            return Err(Error::Unsupported("encoder frame rate"));
        }
        let color = image.source_color;
        let cfg = Config {
            uvg: uvg.into(),
            width: w as i32,
            height: h as i32,
            depth: format.bit_depth().into(),
            chroma: format.chroma_id().into(),
            full: color.full_range.into(),
            primaries: color.primaries.into(),
            transfer: color.transfer.into(),
            matrix: color.matrix.into(),
            quality: options.quality.into(),
            lossless: options.lossless.into(),
            gop: if still {
                0
            } else {
                match options.gop {
                    Gop::Intra => 1,
                    Gop::LowDelay => 2,
                    Gop::Unrestricted => 0,
                }
            },
            keyint: if still { 0 } else { options.keyint as i32 },
            duration: duration as i32,
            timescale: timescale as i32,
        };
        let exclusive = if uvg {
            Some(match UVG.try_lock() {
                Ok(guard) => guard,
                Err(TryLockError::WouldBlock) => return Err(Error::EncoderBusy),
                // The lock has no data. Unwinding has already closed the
                // previous handle before releasing its guard.
                Err(TryLockError::Poisoned(err)) => err.into_inner(),
            })
        } else {
            None
        };
        // SAFETY: cfg contains only checked primitive values and is copied
        // during initialization. The resulting handle is owned by Self.
        let raw = unsafe { heif_rs_vvc_encoder(&cfg) };
        Ok(Self {
            ptr: NonNull::new(raw).ok_or(Error::Encode)?,
            format,
            config: None,
            _exclusive: exclusive,
        })
    }

    fn step(&mut self, image: Option<&PlanarImage>, index: usize) -> Result<Option<Sample>> {
        let src = image.map_or(ptr::null(), |img| img.bytes.as_ptr());
        let mut data = ptr::null();
        let mut out_index = -1;
        // Bound stalls between outputs. A zero result without the pending
        // status remains a terminal short drain if pictures are still owed.
        let retries = if src.is_null() { 1000 } else { 0 };
        let bytes = poll_packet(retries, || {
            // SAFETY: callers validate the tightly packed planes against the
            // encoder's immutable layout. Only a null input may be repeated.
            unsafe {
                heif_rs_vvc_encode(
                    self.ptr.as_ptr(),
                    src,
                    index as i64,
                    &mut data,
                    &mut out_index,
                )
            }
        })?;
        if bytes == 0 {
            return Ok(None);
        }
        if !(1..=256 << 20).contains(&bytes) || data.is_null() {
            return Err(Error::Encode);
        }
        // SAFETY: the bridge owns a checked contiguous output valid through
        // the next native call. pack and configuration make owned copies.
        let payload = unsafe { std::slice::from_raw_parts(data, bytes as usize) };
        let mut parameters = Vec::new();
        let mut media = Vec::new();
        let mut sync = false;
        let mut pos = 0;
        let mut start = None;
        // Both APIs emit Annex B. Split unescaped start codes, including
        // four-byte prefixes, without leaking zero bytes into adjacent NALs.
        while pos < payload.len() {
            if !payload[pos..].starts_with(&[0, 0, 1]) {
                pos += 1;
                continue;
            }
            let next = pos + 3;
            if let Some(begin) = start {
                let mut end = pos;
                while end > begin && payload[end - 1] == 0 {
                    end -= 1;
                }
                split(&payload[begin..end], &mut parameters, &mut media, &mut sync)?;
            } else if payload[..pos].iter().any(|&v| v != 0) {
                return Err(Error::Encode);
            }
            start = Some(next);
            pos = next;
        }
        split(
            &payload[start.ok_or(Error::Encode)?..],
            &mut parameters,
            &mut media,
            &mut sync,
        )?;
        if !parameters.is_empty() {
            let config = vvc::configuration(&parameters, 4)?;
            if self.config.as_ref().is_some_and(|x| *x != config) {
                return Err(Error::Encode);
            }
            self.config = Some(config);
        }
        Ok(Some(Sample {
            bytes: vvc::pack(&media, 4)?,
            index: usize::try_from(out_index).map_err(|_| Error::Encode)?,
            sync,
        }))
    }
}

fn split<'a>(
    nal: &'a [u8],
    parameters: &mut Vec<&'a [u8]>,
    media: &mut Vec<&'a [u8]>,
    sync: &mut bool,
) -> Result<()> {
    let kind = nal.get(1).ok_or(Error::Encode)? >> 3;
    if parameters.len() + media.len() >= 65536 {
        return Err(ItemError::Limit.into());
    }
    if matches!(kind, 12..=16) {
        parameters.push(nal);
    } else {
        *sync |= matches!(kind, 7..=9);
        media.push(nal);
    }
    Ok(())
}

// Round the coded size to whole 8x8 units and extend each plane independently.
fn pad(image: &PlanarImage) -> Result<Option<PlanarImage>> {
    if image.width > 16384 || image.height > 16384 {
        return Err(ItemError::Limit.into());
    }
    let width = image.width.max(64).next_multiple_of(8);
    let height = image.height.max(64).next_multiple_of(8);
    if (width, height) == (image.width, image.height) {
        return Ok(None);
    }
    if u64::from(width.next_multiple_of(16)) * u64::from(height.next_multiple_of(16)) > 48 << 20 {
        return Err(ItemError::Limit.into());
    }
    let format = image.format;
    let len = PlanarInfo::required_bytes(width, height, format).ok_or(ItemError::Limit)?;
    let mut bytes = heif_pixels::reserve_pixels(len)?;
    let mut src = image.bytes.as_slice();
    let b = format.bytes_per_sample();
    for i in 0..format.plane_count() {
        let sx = if i == 0 { 1 } else { format.chroma_divisor() };
        let sy = if i == 0 { 1 } else { format.chroma_divisor_y() };
        let in_row = (image.width as usize).div_ceil(sx) * b;
        let out_row = width as usize / sx * b;
        let rows = (image.height as usize).div_ceil(sy);
        for _ in 0..rows {
            bytes.extend_from_slice(&src[..in_row]);
            for _ in 0..(out_row - in_row) / b {
                bytes.extend_from_slice(&src[in_row - b..in_row]);
            }
            src = &src[in_row..];
        }
        for _ in rows..height as usize / sy {
            bytes.extend_from_within(bytes.len() - out_row..);
        }
    }
    Ok(Some(PlanarImage {
        width,
        height,
        format,
        source_color: image.source_color,
        bytes,
    }))
}

/// Encode a progressive VVC primary item. For odd or small images, store
/// edge padding in the coded picture and the original bounds in clap.
pub fn encode_planar(image: &PlanarImage, options: EncoderOptions) -> Result<Vec<u8>> {
    options.validate(false)?;
    encode_still(image, options)
}

/// Replay the libheif 1.23.7 encoder parameters, including the unverified
/// lossless path. VVenC ignores that flag and uvg266 0.8.1 can produce an
/// unreadable bitstream. Use [`encode_planar`] for strict handling.
pub fn encode_planar_with_libheif_parameters(
    image: &PlanarImage,
    options: EncoderOptions,
) -> Result<(Vec<u8>, LosslessEffect)> {
    options.validate(true)?;
    Ok((
        encode_still(image, options)?,
        options.libheif_lossless_effect(),
    ))
}

fn encode_still(image: &PlanarImage, options: EncoderOptions) -> Result<Vec<u8>> {
    image.validate()?;
    let (width, height) = (image.width, image.height);
    let padded = pad(image)?;
    let image = padded.as_ref().unwrap_or(image);
    let mut encoder = Encoder::new(image, options, true, 1, 25)?;
    let frame = match encoder.step(Some(image), 0)? {
        Some(frame) => frame,
        None => encoder.step(None, 0)?.ok_or(Error::Encode)?,
    };
    if !frame.sync || frame.index != 0 {
        return Err(Error::Encode);
    }
    let config = encoder.config.as_deref().ok_or(Error::Encode)?;
    Ok(SingleImage::Vvc {
        config,
        packet: &frame.bytes,
    }
    .mux_vvc_cropped(width, height, image.source_color)?)
}

/// Stream a single VVC description in display order. The native encoder
/// produces packets in decode order. The frame tag indexes the original
/// display durations. Dimensions must be multiples of eight and at least 64.
/// The first duration sets the nominal encoder frame rate (up to 1,000 fps,
/// minimum 1 fps for VVenC). Subsequent frames can have arbitrary durations
/// representable by the container.
pub struct SequenceEncoder {
    writer: SequenceWriter,
    timescale: u32,
    size: (u32, u32),
    color: Nclx,
    options: EncoderOptions,
    encoder: Option<Encoder>,
    durations: Vec<u32>,
    emitted: usize,
    failed: bool,
}
impl SequenceEncoder {
    pub fn new(
        width: u16,
        height: u16,
        timescale: u32,
        plays: SequencePlays,
        color: Nclx,
        options: EncoderOptions,
    ) -> Result<Self> {
        options.validate(false)?;
        Self::create(width, height, timescale, plays, color, options)
    }

    /// Explicitly accept the same unverified lossless handling as
    /// [`encode_planar_with_libheif_parameters`]. The effect applies to
    /// the entire sequence. Frame timing follows the Rust writer.
    pub fn new_with_libheif_parameters(
        width: u16,
        height: u16,
        timescale: u32,
        plays: SequencePlays,
        color: Nclx,
        options: EncoderOptions,
    ) -> Result<(Self, LosslessEffect)> {
        options.validate(true)?;
        Ok((
            Self::create(width, height, timescale, plays, color, options)?,
            options.libheif_lossless_effect(),
        ))
    }

    fn create(
        width: u16,
        height: u16,
        timescale: u32,
        plays: SequencePlays,
        color: Nclx,
        options: EncoderOptions,
    ) -> Result<Self> {
        Ok(Self {
            timescale,
            writer: SequenceWriter::new(width, height, timescale, plays, color)?,
            size: (width.into(), height.into()),
            color,
            options,
            encoder: None,
            durations: vec![],
            emitted: 0,
            failed: false,
        })
    }
    fn append(&mut self, frame: Sample) -> Result<()> {
        let duration = *self.durations.get(frame.index).ok_or(Error::Encode)?;
        self.writer
            .push_sample_at(&frame.bytes, duration, frame.sync, frame.index)?;
        self.emitted += 1;
        Ok(())
    }
    pub fn push_frame(&mut self, image: &PlanarImage, duration: u32) -> Result<()> {
        if self.failed {
            return Err(Error::Encode);
        }
        if (image.width, image.height) != self.size {
            return Err(Error::Invalid(
                "sequence frame must match the size of the first frame",
            ));
        }
        if image.source_color != self.color
            || duration == 0
            || self
                .encoder
                .as_ref()
                .is_some_and(|e| e.format != image.format)
        {
            return Err(Error::Invalid("sequence frame"));
        }
        image.validate()?;
        if self.durations.len() >= 1_000_000 {
            return Err(ItemError::Limit.into());
        }
        self.durations
            .try_reserve(1)
            .map_err(|_| ItemError::Limit)?;
        let encoder = match &mut self.encoder {
            Some(e) => e,
            None => self.encoder.insert(Encoder::new(
                image,
                self.options,
                false,
                duration,
                self.timescale,
            )?),
        };
        self.failed = true;
        let index = self.durations.len();
        self.durations.push(duration);
        if let Some(frame) = encoder.step(Some(image), index)? {
            self.append(frame)?;
        }
        self.failed = false;
        Ok(())
    }
    pub fn finish(mut self) -> Result<Vec<u8>> {
        if self.failed {
            return Err(Error::Encode);
        }
        while self.emitted < self.durations.len() {
            let frame = self
                .encoder
                .as_mut()
                .ok_or(Error::Encode)?
                .step(None, 0)?
                .ok_or(Error::Encode)?;
            self.append(frame)?;
        }
        let config = self
            .encoder
            .as_ref()
            .and_then(|e| e.config.as_deref())
            .ok_or(Error::Invalid("empty sequence"))?;
        Ok(self.writer.finish(SequenceConfig::Vvc(config), None)?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_unfinished_empty_flushes_are_repeated() {
        let mut replies = [DRAIN_PENDING, DRAIN_PENDING, 37, 0, -1, 19].into_iter();
        let mut step = || replies.next().unwrap();
        assert_eq!(poll_packet(2, &mut step).unwrap(), 37);
        assert_eq!(poll_packet(2, &mut step).unwrap(), 0);
        assert!(matches!(poll_packet(2, &mut step), Err(Error::Encode)));
        assert_eq!(poll_packet(0, &mut step).unwrap(), 19);

        let mut calls = 0;
        let mut stalled = || {
            calls += 1;
            DRAIN_PENDING
        };
        assert!(matches!(poll_packet(0, &mut stalled), Err(Error::Encode)));
        assert!(matches!(poll_packet(2, &mut stalled), Err(Error::Encode)));
        assert_eq!(calls, 4);
    }
}
