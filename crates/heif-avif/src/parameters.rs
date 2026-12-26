// SPDX-License-Identifier: LGPL-3.0-or-later
//! The parameter list and generic accessors of libheif 1.23.7's rav1e
//! and SVT plugins. The native option block is private to the AV1 bridges.
use crate::{EncodeError, EncoderBackend, EncoderChoice, Format, PlanarImage};
use heif_core::parameters::{boolean, integer};
use heif_pixels::{PixelError, SequenceProfile};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Av1ParameterError {
    /// Unknown, disabled by the linked API, or not yet set (SVT `qp`).
    Unsupported,
    /// The parameter exists but the value is outside its domain.
    Invalid,
}

impl std::fmt::Display for Av1ParameterError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Unsupported => "unsupported AV1 encoder parameter",
            Self::Invalid => "invalid AV1 encoder parameter value",
        })
    }
}

impl std::error::Error for Av1ParameterError {}

use Av1ParameterError::{Invalid, Unsupported};

// C mirror in av1_parameters.h. The native library never retains this address.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Native {
    rows: u32,
    cols: u32,
    min_q: u32,
    max_q: u32,
    qp: i32,
    tune: u32,
    lossless: u32,
}

const RAV1E: &[&str] = &[
    "speed",
    "threads",
    "tile-rows",
    "tile-cols",
    "chroma",
    "min-q",
];
const SVT: &[&str] = &[
    "speed",
    "threads",
    "tile-rows",
    "tile-cols",
    "quality",
    "qp",
    "min-q",
    "max-q",
    "tune",
];
const SVT_LOSSLESS: &[&str] = &[
    "speed",
    "threads",
    "tile-rows",
    "tile-cols",
    "quality",
    "lossless",
    "qp",
    "min-q",
    "max-q",
    "tune",
];
const TUNES: &[&str] = &["vq", "psnr", "ssim", "iq", "ms-ssim"];
const CHROMA: &[&str] = &["420", "422", "444"];

/// A snapshot of rav1e or SVT encoder controls for a still or a picture track.
///
/// `set` and `get` only expose names registered by the upstream plugin.
/// Dedicated quality and lossless accessors are available separately. In
/// particular, the legacy lossless flag is not a guarantee of lossless coding.
/// Use `supports_lossless` to query that capability.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Av1EncoderParameters {
    backend: EncoderBackend,
    svt_api: u32,
    quality: u8,
    speed: u8,
    threads: u32,
    chroma: usize,
    preferred_only: bool,
    pub(crate) native: Native,
}

pub(crate) fn svt_api() -> u32 {
    #[cfg(feature = "svt")]
    {
        unsafe extern "C" {
            fn heif_rs_svt_api() -> u32;
        }
        // SAFETY: this returns a constant determined by the encoder headers.
        unsafe { heif_rs_svt_api() }
    }
    #[cfg(not(feature = "svt"))]
    {
        0
    }
}

impl Av1EncoderParameters {
    /// Select a compiled plugin and load its libheif defaults. The original
    /// rav1e plugin has no registered quality default and starts at zero.
    pub fn new(backend: EncoderBackend) -> Result<Self, EncodeError> {
        if backend == EncoderBackend::Aom {
            return Err(EncodeError::Invalid("expected rav1e or SVT-AV1 encoder"));
        }
        if !backend.available() {
            return Err(EncodeError::BackendUnavailable(backend));
        }
        let rav = backend == EncoderBackend::Rav1e;
        Ok(Self {
            backend,
            svt_api: if rav { 0 } else { svt_api() },
            quality: if rav { 0 } else { 50 },
            speed: if rav { 8 } else { 12 },
            threads: 4,
            chroma: 0,
            preferred_only: false,
            native: Native {
                rows: 4,
                cols: 4,
                min_q: 0,
                max_q: 63,
                qp: -1,
                tune: 1,
                lossless: 0,
            },
        })
    }

    /// Select libheif's `only_use_preferred_chroma_algorithm` policy.
    /// False (the default) permits conversion through RGB for 4:2:0 ↔ 4:2:2.
    /// True keeps the conversion in YCbCr and preserves the luma plane.
    pub fn set_only_use_preferred_chroma_algorithm(&mut self, only: bool) {
        self.preferred_only = only;
    }

    pub fn only_use_preferred_chroma_algorithm(&self) -> bool {
        self.preferred_only
    }

    pub fn backend(&self) -> EncoderBackend {
        self.backend
    }

    /// Registered parameter names in plugin order. SVT's chroma selection
    /// is disabled upstream. Only SVT 3 and later advertise `lossless`.
    pub fn names(&self) -> &'static [&'static str] {
        if self.backend == EncoderBackend::Rav1e {
            RAV1E
        } else if self.supports_lossless() {
            SVT_LOSSLESS
        } else {
            SVT
        }
    }

    pub fn has_default(&self, name: &str) -> bool {
        name != "qp" && self.names().contains(&name)
    }

    /// The exact set of strings accepted by a registered string parameter.
    pub fn choices(&self, name: &str) -> Option<&'static [&'static str]> {
        match (self.backend, name) {
            (EncoderBackend::Rav1e, "chroma") => Some(CHROMA),
            (EncoderBackend::Svt, "tune") => Some(if self.svt_api >= 4 {
                TUNES
            } else {
                &TUNES[..3]
            }),
            _ => None,
        }
    }

    /// The SVT `qp` value is unset until explicitly assigned. An explicit
    /// value takes precedence over all later changes to `quality`.
    pub fn get(&self, name: &str) -> Result<String, Av1ParameterError> {
        if !self.names().contains(&name) {
            return Err(Unsupported);
        }
        Ok(match name {
            "speed" => self.speed.to_string(),
            "threads" => self.threads.to_string(),
            "tile-rows" => self.native.rows.to_string(),
            "tile-cols" => self.native.cols.to_string(),
            "min-q" => self.native.min_q.to_string(),
            "max-q" => self.native.max_q.to_string(),
            "qp" if self.native.qp >= 0 => self.native.qp.to_string(),
            "tune" => TUNES[self.native.tune as usize].to_owned(),
            "chroma" => CHROMA[self.chroma].to_owned(),
            "quality" => self.quality.to_string(),
            "lossless" => self.native.lossless.to_string(),
            _ => return Err(Unsupported),
        })
    }

    /// Set a named parameter using libheif's generic string conversions.
    /// Invalid assignments leave the old value intact. Some combinations
    /// (e.g. unsupported tile counts for a given size) can still fail when
    /// opening the native encoder.
    pub fn set(&mut self, name: &str, value: &str) -> Result<(), Av1ParameterError> {
        if !self.names().contains(&name) {
            return Err(Unsupported);
        }
        let number = |min, max| {
            integer(value)
                .filter(|v| (min..=max).contains(v))
                .ok_or(Invalid)
        };
        let rav = self.backend == EncoderBackend::Rav1e;
        match name {
            "speed" => self.speed = number(0, if rav { 10 } else { 13 })? as u8,
            "threads" => self.threads = number(1, 16)? as u32,
            "tile-rows" | "tile-cols" => {
                let count = number(1, 64)? as u32;
                if !count.is_power_of_two() {
                    return Err(Invalid);
                }
                if name == "tile-rows" {
                    self.native.rows = count;
                } else {
                    self.native.cols = count;
                }
            }
            "min-q" => self.native.min_q = number(0, if rav { 255 } else { 63 })? as u32,
            "max-q" => self.native.max_q = number(0, 63)? as u32,
            "quality" => self.set_quality(integer(value).ok_or(Invalid)?)?,
            "lossless" => self.set_lossless(boolean(value)),
            "qp" => self.native.qp = number(0, 63)?,
            "chroma" => self.chroma = CHROMA.iter().position(|&s| s == value).ok_or(Invalid)?,
            "tune" => {
                // Unlike rav1e chroma, the SVT plugin returns "unsupported"
                // for a tune string outside the active version's list.
                self.native.tune = self
                    .choices(name)
                    .ok_or(Unsupported)?
                    .iter()
                    .position(|&s| s == value)
                    .ok_or(Unsupported)? as u32;
            }
            _ => return Err(Unsupported),
        }
        Ok(())
    }

    pub fn quality(&self) -> u8 {
        self.quality
    }

    pub fn set_quality(&mut self, value: i32) -> Result<(), Av1ParameterError> {
        if !(0..=100).contains(&value) {
            return Err(Invalid);
        }
        self.quality = value as u8;
        Ok(())
    }

    /// True for SVT 3+ when coding the encoder's native samples. Converting
    /// the input to a different subsampling can still discard information.
    pub fn supports_lossless(&self) -> bool {
        self.svt_api >= 3
    }

    /// Mirrors the dedicated plugin getter. For rav1e this tests only the
    /// minimum quantizer and can be true even for a lossy configuration.
    pub fn lossless(&self) -> bool {
        let n = self.native;
        match self.backend {
            EncoderBackend::Rav1e => n.min_q == 0,
            _ if self.supports_lossless() => n.lossless != 0,
            _ => n.min_q == 0 && n.max_q == 0 && (n.qp == 0 || self.quality == 100),
        }
    }

    /// Reproduce libheif's general lossless switch. On rav1e and SVT < 3,
    /// enabling it only changes quantizer settings. Disabling it on these
    /// versions leaves those settings unchanged. For a lossless guarantee
    /// use a supported encoder with `EncodeMode::Lossless`.
    pub fn set_lossless(&mut self, enable: bool) {
        if self.supports_lossless() {
            self.native.lossless = enable.into();
        } else if enable {
            self.native.min_q = 0;
            if self.backend == EncoderBackend::Svt {
                self.native.max_q = 0;
                self.native.qp = 0;
                self.quality = 100;
            }
        }
    }

    pub(crate) fn choice(self) -> EncoderChoice {
        EncoderChoice {
            backend: self.backend,
            speed: Some(self.speed),
        }
    }

    pub(crate) fn threads(self) -> u32 {
        self.threads
    }

    pub(crate) fn convert(
        self,
        image: &PlanarImage,
        profile: SequenceProfile,
        target: Option<Format>,
    ) -> Result<Option<PlanarImage>, EncodeError> {
        use Format::*;
        let format = match image.format.bit_depth() {
            8 => [I420, I422, I444],
            10 => [I420p10, I422p10, I444p10],
            _ => [I420p12, I422p12, I444p12],
        }[self.chroma];
        if target.is_some_and(|f| f != format) {
            return Err(EncodeError::Invalid("conflicting AV1 encoder layout"));
        }
        let converted = if profile.color_conversion_options == Default::default()
            && profile.output_nclx_profile.is_none()
            && image.format.chroma_id() != 0
        {
            image.convert_encoder_chroma(format.chroma_id(), self.preferred_only)
        } else {
            profile.convert(image, format)
        };
        converted.map_err(|e| match e {
            PixelError::Limit => EncodeError::Limit,
            _ => EncodeError::Invalid("AV1 parameter input layout"),
        })
    }
}
