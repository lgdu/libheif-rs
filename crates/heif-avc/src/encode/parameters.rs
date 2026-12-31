// SPDX-License-Identifier: LGPL-3.0-or-later
//! Ordered parameter handling for the libheif 1.23.7 x264 plugin.
use super::*;
use heif_core::parameters::{boolean, integer};

pub(super) const PRESETS: &[&str] = &[
    "ultrafast",
    "superfast",
    "veryfast",
    "faster",
    "fast",
    "medium",
    "slow",
    "slower",
    "veryslow",
    "placebo",
];
pub(super) const TUNES: &[&str] = &["psnr", "ssim", "grain", "fastdecode"];

/// libheif-compatible x264 parameters for still images and sequences.
///
/// The upstream `lossless` switch sets QP to zero without selecting constant
/// QP mode. Use `set("x264:qp", "0")` as well for actual lossless encoding,
/// or use the existing [`EncoderOptions::lossless`] convenience option.
///
/// Native `x264:*` strings go to x264_param_parse when the encoder opens.
/// Use trusted settings only. File-backed modes and crops larger than
/// the padding are rejected before opening the encoder. For interlaced
/// encoding supply both fields woven into each input frame. Set `x264:tff`
/// or `x264:bff` for field order, or `x264:fake-interlaced` for progressive
/// pictures in an interlace-capable stream. Use FFmpeg for decoding these.
/// The HEIF container requires length-prefixed NAL units even if an
/// `x264:annexb` setting requests start codes.
#[derive(Clone, Debug)]
pub struct X264Parameters {
    options: EncoderOptions,
    chroma: &'static str,
    preferred_only: bool,
    // libheif removes a previous setting of the same name and appends
    // the replacement. Order matters, particularly for CRF and QP.
    ordered: Vec<(CString, CString)>,
}

impl Default for X264Parameters {
    fn default() -> Self {
        Self {
            options: EncoderOptions::default(),
            chroma: "420",
            preferred_only: false,
            ordered: vec![
                (c"quality".into(), c"50".into()),
                (c"lossless".into(), c"0".into()),
                (c"tu-intra-depth".into(), c"2".into()),
            ],
        }
    }
}

fn member(list: &'static [&'static str], value: &str) -> Result<&'static str> {
    list.iter()
        .copied()
        .find(|&s| s == value)
        .ok_or(Error::Invalid("x264 parameter value"))
}

impl X264Parameters {
    /// The seven named parameters in the order reported by libheif.
    /// The write-only native prefix is not a parameter descriptor.
    pub const NAMES: [&'static str; 7] = [
        "quality",
        "lossless",
        "preset",
        "tune",
        "tu-intra-depth",
        "complexity",
        "chroma",
    ];

    /// Discard named and native overrides, as if acquiring a fresh encoder.
    /// Existing sequence encoders retain their own snapshot.
    pub fn reset(&mut self) {
        *self = Self::default();
    }

    /// Whether libheif applies a default to this parameter.
    pub fn has_default(&self, name: &str) -> bool {
        name != "complexity" && Self::NAMES.contains(&name)
    }

    /// Read back the plugin value. Unset complexity reads as 0 even
    /// though its inactive default field in the descriptor is 50.
    pub fn get(&self, name: &str) -> Result<String> {
        match name {
            "preset" => Ok(self.options.preset.into()),
            "tune" => Ok(self.options.tune.into()),
            "chroma" => Ok(self.chroma.into()),
            "quality" | "lossless" | "tu-intra-depth" | "complexity" => Ok(self
                .ordered
                .iter()
                .find(|(key, _)| key.as_bytes() == name.as_bytes())
                .map_or_else(
                    || "0".into(),
                    |(_, value)| value.to_string_lossy().into_owned(),
                )),
            _ => Err(Error::Unsupported("x264 parameter")),
        }
    }

    /// Apply the string API of libheif. Invalid named settings leave the
    /// encoder unchanged. Unknown native keys and values fail at encoding.
    pub fn set(&mut self, name: &str, value: &str) -> Result<()> {
        if name.contains('\0') || value.contains('\0') {
            return Err(Error::Invalid("x264 parameter string"));
        }
        match name {
            "preset" => self.options.preset = member(PRESETS, value)?,
            "tune" => self.options.tune = member(TUNES, value)?,
            "chroma" => self.chroma = member(&["420", "422", "444"], value)?,
            "quality" | "tu-intra-depth" | "complexity" => {
                let range = if name == "tu-intra-depth" {
                    1..=4
                } else {
                    0..=100
                };
                let number = integer(value)
                    .filter(|n| range.contains(n))
                    .ok_or(Error::Invalid("x264 parameter value"))?;
                self.store(name, &number.to_string())?;
            }
            "lossless" => self.set_lossless(boolean(value))?,
            _ if name.starts_with("x264:") => self.store(name, value)?,
            _ => return Err(Error::Unsupported("x264 parameter")),
        }
        Ok(())
    }

    fn store(&mut self, name: &str, value: &str) -> Result<()> {
        let key = CString::new(name).map_err(|_| Error::Invalid("x264 parameter name"))?;
        let value = CString::new(value).map_err(|_| Error::Invalid("x264 parameter value"))?;
        self.ordered.retain(|(k, _)| *k != key);
        self.ordered.push((key, value));
        Ok(())
    }

    /// Set libheif quality from 0 to 100, inclusive.
    pub fn set_quality(&mut self, quality: i32) -> Result<()> {
        self.set("quality", &quality.to_string())
    }

    /// Apply the original x264 plugin's lossless flag, preserving its
    /// current rate-control mode. See [`X264Parameters`].
    pub fn set_lossless(&mut self, enabled: bool) -> Result<()> {
        self.store("lossless", if enabled { "1" } else { "0" })
    }

    /// Select libheif's preferred-only chroma policy. The default allows
    /// conversion via RGB when switching between 4:2:0 and 4:2:2.
    pub fn set_only_use_preferred_chroma_algorithm(&mut self, only: bool) {
        self.preferred_only = only;
    }

    pub fn only_use_preferred_chroma_algorithm(&self) -> bool {
        self.preferred_only
    }

    pub(super) fn convert(&self, image: &PlanarImage) -> Result<Option<PlanarImage>> {
        let chroma = match self.chroma {
            "420" => 1,
            "422" => 2,
            _ => 3,
        };
        image
            .convert_encoder_chroma(chroma, self.preferred_only)
            .map_err(Error::Pixels)
    }

    /// Encode a still after selecting the requested chroma layout.
    /// Monochrome stays monochrome for any chroma setting.
    pub fn encode_planar(&self, image: &PlanarImage) -> Result<Vec<u8>> {
        let converted = self.convert(image)?;
        encode_still(
            converted.as_ref().unwrap_or(image),
            self.options,
            Some(self),
        )
    }

    /// Start a sequence with a snapshot of the named settings. Additional
    /// native GOP options, such as `x264:keyint`, apply on the first frame.
    pub fn sequence_encoder(
        &self,
        width: u16,
        height: u16,
        timescale: u32,
        plays: SequencePlays,
        color: Nclx,
    ) -> Result<SequenceEncoder> {
        let mut encoder =
            SequenceEncoder::new(width, height, timescale, plays, color, self.options)?;
        encoder.parameters = Some(self.clone());
        Ok(encoder)
    }

    pub(super) fn native(&self) -> Vec<Parameter> {
        self.ordered
            .iter()
            .map(|(name, value)| Parameter {
                name: name.as_ptr(),
                value: value.as_ptr(),
            })
            .collect()
    }
}
