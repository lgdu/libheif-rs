// SPDX-License-Identifier: LGPL-3.0-or-later
use super::*;
use heif_core::{SequenceConfig, SequenceWriter, SingleImage, avc};
use std::ffi::CString;

mod parameters;
pub use parameters::X264Parameters;

/// x264 options for a single sample description. Per-frame display durations
/// are signalled in the container independently of the nominal encoder FPS.
#[derive(Clone, Copy, Debug)]
pub struct EncoderOptions {
    /// 0–100, mapped to CRF (100 - quality)/2 as in libheif.
    pub quality: u8,
    /// Force constant QP 0. This takes precedence over quality.
    pub lossless: bool,
    pub preset: &'static str,
    pub tune: &'static str,
    /// Maximum IDR distance. 1 requests intra only.
    pub keyint: u32,
    /// Fixed spacing of B pictures (0–16). x264 may shorten the last group.
    pub bframes: u8,
    /// Allow the preset's B8×8 partition mode. Disabled by default for
    /// compatibility with OpenH264 2.6.0.
    pub b_subpartitions: bool,
    pub fps_num: u32,
    pub fps_den: u32,
}
impl Default for EncoderOptions {
    fn default() -> Self {
        Self {
            quality: 50,
            lossless: false,
            preset: "slow",
            tune: "ssim",
            keyint: 250,
            bframes: 0,
            b_subpartitions: false,
            fps_num: 25,
            fps_den: 1,
        }
    }
}

#[repr(C)]
struct Parameter {
    name: *const c_char,
    value: *const c_char,
}

#[repr(C)]
struct Config {
    w: c_int,
    h: c_int,
    depth: c_int,
    chroma: c_int,
    full: c_int,
    primaries: c_int,
    transfer: c_int,
    matrix: c_int,
    visible_w: c_int,
    visible_h: c_int,
    quality: c_int,
    lossless: c_int,
    keyint: c_int,
    bframes: c_int,
    fps_num: c_int,
    fps_den: c_int,
    still: c_int,
    b_subpartitions: c_int,
    preset: *const c_char,
    tune: *const c_char,
    parameters: *const Parameter,
    count: usize,
}

unsafe extern "C" {
    fn heif_rs_avc_encoder(c: &Config, bad_option: &mut c_int) -> *mut c_void;
    fn heif_rs_avc_free(e: *mut c_void);
    fn heif_rs_avc_headers(e: *mut c_void, data: &mut *const u8) -> c_int;
    fn heif_rs_avc_encode(
        e: *mut c_void,
        src: *const u8,
        len: usize,
        id: i64,
        data: &mut *const u8,
        out_id: &mut i64,
    ) -> c_int;
}
struct Encoder {
    ptr: NonNull<c_void>,
    format: Format,
    config: Option<Vec<u8>>,
}
impl Drop for Encoder {
    fn drop(&mut self) {
        // SAFETY: this handle owns one x264 encoder until drop.
        unsafe { heif_rs_avc_free(self.ptr.as_ptr()) }
    }
}

impl EncoderOptions {
    fn validate(self) -> Result<()> {
        if self.quality > 100
            || self.bframes > 16
            || u32::from(self.bframes) >= self.keyint
            || [self.keyint, self.fps_num, self.fps_den]
                .iter()
                .any(|&i| i == 0 || i > i32::MAX as u32)
            || !parameters::PRESETS.contains(&self.preset)
            || !parameters::TUNES.contains(&self.tune)
        {
            return Err(Error::Invalid("x264 options"));
        }
        Ok(())
    }
}

struct Sample {
    bytes: Vec<u8>,
    index: usize,
    idr: bool,
}

impl Encoder {
    fn new(
        image: &PlanarImage,
        options: EncoderOptions,
        still_size: Option<(u32, u32)>,
        parameters: Option<&X264Parameters>,
    ) -> Result<Self> {
        options.validate()?;
        let still = still_size.is_some();
        let f = image.format;
        let c = image.source_color;
        let (w, h) = (image.width, image.height);
        if w < 64
            || h < 64
            || w % 2 != 0
            || h % 2 != 0
            || w > 65535
            || h > 65535
            || u64::from(w.next_multiple_of(16)) * u64::from(h.next_multiple_of(16)) > 64 << 20
        {
            return Err(Error::Unsupported("x264 dimensions"));
        }
        if f.bit_depth() > 10
            || (f.bit_depth() > 8 && cfg!(target_endian = "big"))
            || (f.plane_count() > 1 && c.matrix == 0)
        {
            return Err(Error::Unsupported("x264 pixel format"));
        }
        let preset = CString::new(options.preset).map_err(|_| Error::Invalid("preset"))?;
        let tune = CString::new(options.tune).map_err(|_| Error::Invalid("tune"))?;
        let entries = parameters.map(X264Parameters::native).unwrap_or_default();
        let (visible_w, visible_h) = still_size.unwrap_or((w, h));
        let cfg = Config {
            w: w as c_int,
            h: h as c_int,
            depth: f.bit_depth().into(),
            chroma: f.chroma_id().into(),
            full: c.full_range.into(),
            primaries: c.primaries.into(),
            transfer: c.transfer.into(),
            matrix: c.matrix.into(),
            visible_w: visible_w as c_int,
            visible_h: visible_h as c_int,
            quality: options.quality.into(),
            lossless: options.lossless.into(),
            keyint: options.keyint as c_int,
            bframes: options.bframes.into(),
            fps_num: if still { 1 } else { options.fps_num as c_int },
            fps_den: if still { 25 } else { options.fps_den as c_int },
            still: still.into(),
            b_subpartitions: options.b_subpartitions.into(),
            preset: preset.as_ptr(),
            tune: tune.as_ptr(),
            parameters: entries.as_ptr(),
            count: entries.len(),
        };
        let mut bad_option = 0;
        // SAFETY: all parameter strings and entries are live through
        // initialization. x264_param_parse copies retained strings.
        let raw = unsafe { heif_rs_avc_encoder(&cfg, &mut bad_option) };
        match bad_option {
            0 => (),
            2 => return Err(Error::Invalid("x264 crop exceeds padding")),
            3 => return Err(Error::Unsupported("x264 layout")),
            _ => return Err(Error::Unsupported("x264 parameter")),
        }
        let mut encoder = Self {
            ptr: NonNull::new(raw).ok_or(Error::Encode)?,
            format: f,
            config: None,
        };
        if !still && parameters.is_some() {
            let mut data = ptr::null();
            // SAFETY: the newly opened encoder owns the returned header data.
            let bytes = unsafe { heif_rs_avc_headers(encoder.ptr.as_ptr(), &mut data) };
            if bytes != 0 {
                // SAFETY: the header call just returned this range and the
                // encoder remains exclusively borrowed until it is copied.
                unsafe { encoder.split_nals(data, bytes)? };
                encoder.config.as_ref().ok_or(Error::Encode)?;
            }
        }
        Ok(encoder)
    }

    // Feed one validated input frame, or drain a single delayed frame.
    fn step(&mut self, image: Option<&PlanarImage>, index: usize) -> Result<Option<Sample>> {
        let src = image.map_or(ptr::null(), |img| img.bytes.as_ptr());
        let mut data = ptr::null();
        let mut out_index = -1;
        // SAFETY: callers validate the plane length, depth, sampling and
        // dimensions against this fixed encoder before each submission.
        let bytes = unsafe {
            heif_rs_avc_encode(
                self.ptr.as_ptr(),
                src,
                image.map_or(0, |img| img.bytes.len()),
                index as i64,
                &mut data,
                &mut out_index,
            )
        };
        if bytes == 0 {
            return Ok(None);
        }
        // SAFETY: no other call has invalidated the range just returned by
        // x264_encoder_encode. The slices are copied into the owned sample.
        let (media, idr) = unsafe { self.split_nals(data, bytes)? };
        Ok(Some(Sample {
            bytes: avc::pack(&media, 4)?,
            index: usize::try_from(out_index).map_err(|_| Error::Encode)?,
            idr,
        }))
    }

    // SAFETY: a positive byte count must describe the last contiguous NAL
    // range returned by this encoder. The mutable borrow prevents another
    // call until the returned slices have been consumed.
    unsafe fn split_nals(&mut self, data: *const u8, bytes: c_int) -> Result<(Vec<&[u8]>, bool)> {
        if !(1..=256 << 20).contains(&bytes) || data.is_null() {
            return Err(Error::Encode);
        }
        // SAFETY: x264 guarantees contiguous NAL storage of the returned
        // size, valid until the next call. Only owned data escapes.
        let mut nals = unsafe { std::slice::from_raw_parts(data, bytes as usize) };
        let (mut sps, mut pps) = (None, None);
        let mut media = Vec::new();
        let mut idr = false;
        while !nals.is_empty() {
            let prefix = nals.get(..4).ok_or(Error::Encode)?;
            let len = u32::from_be_bytes(prefix.try_into().unwrap()) as usize;
            let nal = nals[4..].get(..len).ok_or(Error::Encode)?;
            match nal.first().ok_or(Error::Encode)? & 31 {
                7 => sps = Some(nal),
                8 => pps = Some(nal),
                kind => {
                    idr |= kind == 5;
                    media.push(nal);
                }
            }
            nals = &nals[4 + len..];
        }
        if sps.is_some() || pps.is_some() {
            let config =
                avc::configuration(sps.ok_or(Error::Encode)?, pps.ok_or(Error::Encode)?, 4)?;
            if self.config.as_ref().is_some_and(|x| *x != config) {
                return Err(Error::Encode);
            }
            self.config = Some(config);
        }
        Ok((media, idr))
    }
}

// libheif's x264 plugin rounds each dimension up to an even number
// and requires at least 64 pixels. Extend each plane independently.
fn pad(image: &PlanarImage) -> Result<Option<PlanarImage>> {
    if image.width > 65534 || image.height > 65534 {
        return Err(ItemError::Limit.into());
    }
    let width = image.width.max(64).next_multiple_of(2);
    let height = image.height.max(64).next_multiple_of(2);
    if (width, height) == (image.width, image.height) {
        return Ok(None);
    }
    if u64::from(width.next_multiple_of(16)) * u64::from(height.next_multiple_of(16)) > 64 << 20 {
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

/// Encode a progressive AVC primary item. For odd or small images, store
/// edge padding in the coded picture and the original bounds in clap.
pub fn encode_planar(image: &PlanarImage, options: EncoderOptions) -> Result<Vec<u8>> {
    encode_still(image, options, None)
}

fn encode_still(
    image: &PlanarImage,
    options: EncoderOptions,
    parameters: Option<&X264Parameters>,
) -> Result<Vec<u8>> {
    image.validate()?;
    let (width, height) = (image.width, image.height);
    let padded = pad(image)?;
    let image = padded.as_ref().unwrap_or(image);
    let mut encoder = Encoder::new(image, options, Some((width, height)), parameters)?;
    let frame = match encoder.step(Some(image), 0)? {
        Some(frame) => frame,
        None => encoder.step(None, 0)?.ok_or(Error::Encode)?,
    };
    if !frame.idr || frame.index != 0 {
        return Err(Error::Encode);
    }
    let config = encoder.config.as_deref().ok_or(Error::Encode)?;
    Ok(SingleImage::Avc {
        config,
        packet: &frame.bytes,
    }
    .mux_avc_cropped(width, height, image.source_color)?)
}

/// Stream a single AVC description in display order. x264 produces packets
/// in decode order. The frame tag indexes the original display durations.
pub struct SequenceEncoder {
    writer: SequenceWriter,
    size: (u32, u32),
    color: Nclx,
    options: EncoderOptions,
    encoder: Option<Encoder>,
    parameters: Option<X264Parameters>,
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
        options.validate()?;
        Ok(Self {
            writer: SequenceWriter::new(width, height, timescale, plays, color)?,
            size: (width.into(), height.into()),
            color,
            options,
            encoder: None,
            parameters: None,
            durations: vec![],
            emitted: 0,
            failed: false,
        })
    }
    fn append(&mut self, frame: Sample) -> Result<()> {
        let duration = *self.durations.get(frame.index).ok_or(Error::Encode)?;
        self.writer
            .push_sample_at(&frame.bytes, duration, frame.idr, frame.index)?;
        self.emitted += 1;
        Ok(())
    }
    pub fn push_frame(&mut self, image: &PlanarImage, duration: u32) -> Result<()> {
        if self.failed {
            return Err(Error::Encode);
        }
        let converted = match &self.parameters {
            Some(p) => p.convert(image)?,
            None => None,
        };
        let image = converted.as_ref().unwrap_or(image);
        if (image.width, image.height) != self.size
            || image.source_color != self.color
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
                None,
                self.parameters.as_ref(),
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
        Ok(self.writer.finish(SequenceConfig::Avc(config), None)?)
    }
}
