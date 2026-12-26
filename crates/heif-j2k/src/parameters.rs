// SPDX-License-Identifier: LGPL-3.0-or-later
//! libheif 1.23.7 string parameters for the JPEG 2000 family.
use super::*;
use heif_core::parameters::{boolean, integer};

const INVALID: ItemError = ItemError::Invalid("JPEG 2000 parameter value");
const UNSUPPORTED: ItemError = ItemError::Unsupported("JPEG 2000 parameter");
const ORDERS: [&str; 5] = ["LRCP", "RLCP", "RPCL", "PCRL", "CPRL"];
const PARTS: [&str; 4] = ["none", "resolution", "component", "both"];

#[derive(Clone, Debug)]
enum Backend {
    OpenJpeg {
        lossless: bool,
    },
    OpenJph {
        options: HtOptions<'static>,
        comment: String,
        markers: bool,
    },
}

/// Settings corresponding to the public string API of libheif's OpenJPEG or
/// OpenJPH plugin. The dedicated quality and lossless setters are separate
/// from the list of named parameters. No native resources are kept between
/// encodes.
#[derive(Clone, Debug)]
pub struct J2kParameters {
    backend: Backend,
    quality: i32,
    chroma: Option<u8>,
    preferred_only: bool,
}

impl J2kParameters {
    /// OpenJPEG starts in reversible mode. Its initial, unspecified chroma
    /// reads as "undefined" and selects 4:4:4 for YCbCr inputs.
    pub fn openjpeg() -> Self {
        Self {
            backend: Backend::OpenJpeg { lossless: true },
            quality: 70,
            chroma: None,
            preferred_only: false,
        }
    }

    /// The original plugin built against the pinned OpenJPH 0.21.2
    /// headers does not expose the optional TLM and tile-part controls.
    /// It stores `codestream_comment` without emitting an extra COM marker.
    pub fn openjph() -> Self {
        Self {
            backend: Backend::OpenJph {
                options: HtOptions::default(),
                comment: String::new(),
                markers: false,
            },
            quality: 70,
            chroma: Some(3),
            preferred_only: false,
        }
    }

    /// Enable TLM, tile-part controls and COM marker emission for builds
    /// with both upstream version checks enabled. The typed [`HtOptions`]
    /// interface supports all three independently.
    pub fn openjph_with_tile_parts() -> Self {
        let mut p = Self::openjph();
        if let Backend::OpenJph { markers, .. } = &mut p.backend {
            *markers = true;
        }
        p
    }

    pub fn has_default(&self, name: &str) -> bool {
        match &self.backend {
            Backend::OpenJpeg { .. } => false,
            Backend::OpenJph { markers, .. } => match name {
                "lossless" | "chroma" | "num_decompositions" | "progression_order"
                | "tile_size" | "block_dimensions" => true,
                "tlm_marker" | "tilepart_division" => *markers,
                _ => false,
            },
        }
    }

    pub fn get(&self, name: &str) -> Result<String> {
        if name == "chroma" {
            return Ok(match self.chroma {
                None => "undefined",
                Some(1) => "420",
                Some(2) => "422",
                _ => "444",
            }
            .into());
        }
        let Backend::OpenJph {
            options: o,
            comment,
            markers,
        } = &self.backend
        else {
            return Err(UNSUPPORTED.into());
        };
        Ok(match name {
            "lossless" => u8::from(o.lossless).to_string(),
            "num_decompositions" => o.decompositions.to_string(),
            "progression_order" => ORDERS[o.progression as usize].into(),
            "codestream_comment" => comment.clone(),
            "tile_size" => {
                let (w, h) = o.tile.unwrap_or_default();
                format!("{w},{h}")
            }
            "block_dimensions" => format!("{},{}", o.block.0, o.block.1),
            "tlm_marker" if *markers => u8::from(o.tlm).to_string(),
            "tilepart_division" if *markers => PARTS[o.tile_parts as usize].into(),
            _ => return Err(UNSUPPORTED.into()),
        })
    }

    /// Update a single parameter. The implicit tile size reads as "0,0",
    /// but explicit tile dimensions must be positive. Runtime limits on
    /// tile grids are also checked when image dimensions become available.
    pub fn set(&mut self, name: &str, value: &str) -> Result<()> {
        if name.contains('\0') || value.contains('\0') {
            return Err(INVALID.into());
        }
        if name == "chroma" {
            self.chroma = Some(match value {
                "420" => 1,
                "422" => 2,
                "444" => 3,
                _ => return Err(INVALID.into()),
            });
            return Ok(());
        }
        let Backend::OpenJph {
            options: o,
            comment,
            markers,
        } = &mut self.backend
        else {
            return Err(UNSUPPORTED.into());
        };
        match name {
            "lossless" => o.lossless = boolean(value),
            "num_decompositions" => {
                let levels = integer(value)
                    .filter(|n| (0..=32).contains(n))
                    .ok_or(INVALID)?;
                o.decompositions = levels as u8;
            }
            "progression_order" => {
                o.progression = match value {
                    "LRCP" => Progression::Lrcp,
                    "RLCP" => Progression::Rlcp,
                    "RPCL" => Progression::Rpcl,
                    "PCRL" => Progression::Pcrl,
                    "CPRL" => Progression::Cprl,
                    _ => return Err(INVALID.into()),
                }
            }
            "codestream_comment" => {
                if value.len() > 65531 {
                    return Err(ItemError::Limit.into());
                }
                value.clone_into(comment);
            }
            "tile_size" => o.tile = Some(dimensions(value)?),
            "block_dimensions" => {
                let (width, height) = dimensions(value)?;
                if !valid_block(width, height) {
                    return Err(INVALID.into());
                }
                o.block = (width as u16, height as u16);
            }
            "tlm_marker" if *markers => o.tlm = boolean(value),
            "tilepart_division" if *markers => {
                o.tile_parts = match value {
                    "none" => TileParts::None,
                    "resolution" => TileParts::Resolution,
                    "component" => TileParts::Component,
                    "both" => TileParts::Both,
                    _ => return Err(INVALID.into()),
                }
            }
            _ => return Err(UNSUPPORTED.into()),
        }
        Ok(())
    }

    /// The OpenJPEG plugin accepts 0–100. OpenJPH stores the requested
    /// integer but does not map it to a quantizer.
    pub fn set_quality(&mut self, quality: i32) -> Result<()> {
        if matches!(self.backend, Backend::OpenJpeg { .. }) && !(0..=100).contains(&quality) {
            return Err(INVALID.into());
        }
        self.quality = quality;
        Ok(())
    }

    pub fn quality(&self) -> i32 {
        self.quality
    }

    pub fn set_lossless(&mut self, enabled: bool) -> Result<()> {
        match &mut self.backend {
            Backend::OpenJpeg { lossless } => *lossless = enabled,
            Backend::OpenJph { options, .. } => options.lossless = enabled,
        }
        Ok(())
    }

    pub fn lossless(&self) -> bool {
        match &self.backend {
            Backend::OpenJpeg { lossless } => *lossless,
            Backend::OpenJph { options, .. } => options.lossless,
        }
    }

    fn encoder(&self) -> Encoder<'_> {
        match &self.backend {
            Backend::OpenJpeg { lossless: true } => Encoder::OpenJpeg(EncodeMode::Lossless),
            Backend::OpenJpeg { lossless: false } => {
                Encoder::OpenJpeg(EncodeMode::Lossy(self.quality as u8))
            }
            Backend::OpenJph {
                options,
                comment,
                markers,
            } => Encoder::OpenJph(HtOptions {
                comment: (*markers && !comment.is_empty()).then_some(comment.as_str()),
                ..*options
            }),
        }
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

    /// Encode the requested layout, keeping monochrome inputs monochrome.
    pub fn encode_planar(&self, image: &PlanarImage) -> Result<Vec<u8>> {
        Layout::new(image.width, image.height, image.format)?;
        let converted = image
            .convert_encoder_chroma(self.chroma.unwrap_or(3), self.preferred_only)
            .map_err(Error::Pixels)?;
        encode_planar(converted.as_ref().unwrap_or(image), self.encoder())
    }
}

// The upstream plugin reads decimal prefixes using std::stoul. Missing or
// overflowing components return an error here rather than throwing.
fn dimensions(value: &str) -> Result<(u32, u32)> {
    fn dimension(value: &str) -> Result<u32> {
        let value = value.trim_start_matches(|c: char| c.is_ascii_whitespace() || c == '\x0b');
        let digits = value.strip_prefix('+').unwrap_or(value);
        let count = digits.bytes().take_while(u8::is_ascii_digit).count();
        let n = digits[..count].parse::<u32>().map_err(|_| INVALID)?;
        if n == 0 {
            return Err(INVALID.into());
        }
        Ok(n)
    }
    let (w, h) = value.split_once(',').ok_or(INVALID)?;
    Ok((dimension(w)?, dimension(h)?))
}

pub(super) fn valid_block(width: u32, height: u32) -> bool {
    width.is_power_of_two()
        && height.is_power_of_two()
        && width.min(height) >= 4
        && u64::from(width) * u64::from(height) <= 4096
}
