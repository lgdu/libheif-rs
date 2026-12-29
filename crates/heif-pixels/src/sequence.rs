// SPDX-License-Identifier: LGPL-3.0-or-later
//! Value types corresponding to libheif 1.23.7 heif_sequences.h.
//! The native codec bridges receive resolved values only.
use crate::{ChromaFilter, Format, Nclx, PixelError, PlanarImage, PlanarInfo, reserve_pixels};
use heif_core::VisualHandler;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[repr(u8)]
pub enum SequenceGop {
    IntraOnly = 0,
    #[default]
    LowDelay = 1,
    Unrestricted = 2,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[repr(u8)]
pub enum SequenceContentKind {
    #[default]
    Auto = 0,
    ImageSequence = 1,
    Video = 2,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[repr(u8)]
pub enum ChromaDownsampling {
    Nearest = 1,
    #[default]
    Average = 2,
    /// Use SharpYUV for 4:2:0. The default build uses sharpyuv-rs.
    /// When disabled, fall back to Average unless strict selection is requested.
    SharpYuv = 3,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[repr(u8)]
pub enum ChromaUpsampling {
    Nearest = 1,
    #[default]
    Bilinear = 2,
}

/// Sequence-specific chroma preferences. The default downsampling method
/// differs from some still image paths.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SequenceColorOptions {
    pub version: u8,
    pub downsampling: ChromaDownsampling,
    pub upsampling: ChromaUpsampling,
    pub only_use_preferred_chroma_algorithm: bool,
}

impl Default for SequenceColorOptions {
    fn default() -> Self {
        Self {
            version: 1,
            downsampling: Default::default(),
            upsampling: Default::default(),
            only_use_preferred_chroma_algorithm: false,
        }
    }
}

/// Versioned sequence encoder options. Owning NCLX by value avoids a
/// lifetime dependency on the caller's profile. Zero distances leave the
/// respective libheif plugin defaults intact. For high-depth HEVC a
/// zero maximum means all-intra, as in the upstream x265 plugin.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SequenceProfile {
    pub version: u8,
    pub output_nclx_profile: Option<Nclx>,
    pub color_conversion_options: SequenceColorOptions,
    pub gop_structure: SequenceGop,
    pub keyframe_distance_min: u32,
    pub keyframe_distance_max: u32,
    pub save_alpha_channel: bool,
    pub content_kind: SequenceContentKind,
}

impl Default for SequenceProfile {
    fn default() -> Self {
        Self {
            version: 3,
            output_nclx_profile: None,
            color_conversion_options: Default::default(),
            gop_structure: Default::default(),
            keyframe_distance_min: 0,
            keyframe_distance_max: 0,
            save_alpha_channel: true,
            content_kind: Default::default(),
        }
    }
}

impl SequenceProfile {
    /// Copy only the common version's fields. Never copy the version itself.
    /// Replicate the upstream switch, including its no-op for unknown common versions.
    pub fn copy_from(&mut self, source: Option<&Self>) {
        let Some(src) = source else { return };
        let version = self.version.min(src.version);
        if !(1..=3).contains(&version) {
            return;
        }
        self.output_nclx_profile = src.output_nclx_profile;
        self.color_conversion_options = src.color_conversion_options;
        if version >= 2 {
            self.gop_structure = src.gop_structure;
            self.keyframe_distance_min = src.keyframe_distance_min;
            self.keyframe_distance_max = src.keyframe_distance_max;
            self.save_alpha_channel = src.save_alpha_channel;
        }
        if version >= 3 {
            self.content_kind = src.content_kind;
        }
    }

    /// Start from current defaults, then resolve Auto from the main track.
    /// The same effective intent applies to auxiliary encoders.
    pub fn resolve(source: Option<&Self>, handler: VisualHandler) -> Self {
        let mut profile = Self::default();
        profile.copy_from(source);
        if profile.content_kind == SequenceContentKind::Auto {
            profile.content_kind = match handler {
                VisualHandler::Picture => SequenceContentKind::ImageSequence,
                VisualHandler::Video => SequenceContentKind::Video,
            };
        }
        profile
    }

    /// Convert planar pixels for the requested NCLX and subsampling. Returns
    /// None when the input can be used as-is. No implicit bit-depth, primary
    /// or transfer changes. Handles full/limited range and matrix changes
    /// between GBR, BT.601, BT.709 and BT.2020 non-constant luminance.
    pub fn convert(
        &self,
        input: &PlanarImage,
        output: Format,
    ) -> Result<Option<PlanarImage>, PixelError> {
        let from = input.source_color;
        let to = self.output_nclx_profile.unwrap_or(from);
        let options = self.color_conversion_options;
        let source = input.format;
        input.validate()?;
        if options.version != 1
            || source.bit_depth() != output.bit_depth()
            || source.plane_count() != output.plane_count()
        {
            return Err(PixelError::Layout);
        }
        if (from.matrix == 0 && source.chroma_id() != 3)
            || (to.matrix == 0 && output.chroma_id() != 3)
            || (from.primaries, from.transfer) != (to.primaries, to.transfer)
        {
            return Err(PixelError::UnsupportedMatrix);
        }
        if source == output && from == to {
            return Ok(None);
        }
        let mut frame = None;
        // A range-only change can be done directly on the sampled planes.
        if source.chroma_id() != 3
            && source.plane_count() > 1
            && (from.matrix != to.matrix || source != output)
        {
            let full = match source.bit_depth() {
                8 => Format::I444,
                10 => Format::I444p10,
                _ => Format::I444p12,
            };
            let filter = match options.upsampling {
                ChromaUpsampling::Nearest => ChromaFilter::Nearest,
                ChromaUpsampling::Bilinear => ChromaFilter::Bilinear,
            };
            frame = Some(input.resample_chroma(full, filter)?);
        }
        #[cfg(heif_sharpyuv)]
        if options.downsampling == ChromaDownsampling::SharpYuv && output.chroma_id() == 1 {
            let current = frame.as_ref().unwrap_or(input);
            if current.format.chroma_id() == 3 {
                let rgb = Nclx {
                    matrix: 0,
                    full_range: true,
                    ..to
                };
                let gbr;
                let view = if current.source_color == rgb {
                    current
                } else {
                    gbr = current.convert_via_rgb(current.format, rgb)?;
                    &gbr
                };
                return crate::convert::sharp::convert(view, output, to).map(Some);
            }
        }
        if from != to {
            frame = Some(recode(frame.as_ref().unwrap_or(input), to)?);
        }
        let current = frame.as_ref().unwrap_or(input);
        if current.format == output {
            return Ok(frame);
        }
        match options.downsampling {
            ChromaDownsampling::SharpYuv if options.only_use_preferred_chroma_algorithm => {
                Err(PixelError::Layout)
            }
            ChromaDownsampling::Nearest => nearest(current, output).map(Some),
            _ => current
                .resample_chroma(output, ChromaFilter::Average)
                .map(Some),
        }
    }
}

pub(super) fn nearest(image: &PlanarImage, format: Format) -> Result<PlanarImage, PixelError> {
    let (w, h) = (image.width as usize, image.height as usize);
    let b = format.bytes_per_sample();
    let mut bytes = reserve_pixels(
        PlanarInfo::required_bytes(image.width, image.height, format).ok_or(PixelError::Limit)?,
    )?;
    bytes.extend_from_slice(&image.bytes[..w * h * b]);
    for channel in 1..3 {
        for y in (0..h).step_by(format.chroma_divisor_y()) {
            for x in (0..w).step_by(format.chroma_divisor()) {
                let i = (channel * w * h + y * w + x) * b;
                bytes.extend_from_slice(&image.bytes[i..i + b]);
            }
        }
    }
    Ok(PlanarImage {
        width: image.width,
        height: image.height,
        format,
        source_color: image.source_color,
        bytes,
    })
}

fn coefficients(matrix: u16) -> Result<(f64, f64), PixelError> {
    match matrix {
        0 => Ok((0., 0.)),
        1 => Ok((0.2126, 0.0722)),
        5 | 6 => Ok((0.299, 0.114)),
        9 => Ok((0.2627, 0.0593)),
        _ => Err(PixelError::UnsupportedMatrix),
    }
}

fn recode(image: &PlanarImage, to: Nclx) -> Result<PlanarImage, PixelError> {
    let from = image.source_color;
    let format = image.format;
    let n = image.width as usize * image.height as usize;
    let b = format.bytes_per_sample();
    let step = (1u32 << (format.bit_depth() - 8)) as f64;
    let max = 256. * step - 1.;
    let range = |full: bool| {
        if full {
            (0., max, max)
        } else {
            (16. * step, 219. * step, 224. * step)
        }
    };
    let (black, y_span, c_span) = range(from.full_range);
    let (base, y_out, c_out) = range(to.full_range);
    let center = 128. * step;
    let read = |i: usize| {
        if b == 1 {
            image.bytes[i] as f64
        } else {
            u16::from_le_bytes([image.bytes[2 * i], image.bytes[2 * i + 1]]) as f64
        }
    };
    let mut bytes = reserve_pixels(image.bytes.len())?;
    bytes.resize(image.bytes.len(), 0);
    let mut put = |i: usize, v: f64| {
        let code = v.round().clamp(0., max) as u16;
        bytes[i * b..i * b + b].copy_from_slice(&code.to_le_bytes()[..b]);
    };
    if from.matrix == to.matrix || format.plane_count() == 1 {
        if from.matrix != to.matrix {
            return Err(PixelError::UnsupportedMatrix);
        }
        for i in 0..image.bytes.len() / b {
            let v = if i < n || from.matrix == 0 {
                base + (read(i) - black) * y_out / y_span
            } else {
                center + (read(i) - center) * c_out / c_span
            };
            put(i, v);
        }
    } else {
        let (kr, kb) = coefficients(from.matrix)?;
        let (r2, b2) = coefficients(to.matrix)?;
        for i in 0..n {
            let y = (read(i) - black) / y_span;
            let (r, g, blue) = if from.matrix == 0 {
                (
                    (read(i + 2 * n) - black) / y_span,
                    y,
                    (read(i + n) - black) / y_span,
                )
            } else {
                let blue = y + 2. * (1. - kb) * (read(i + n) - center) / c_span;
                let r = y + 2. * (1. - kr) * (read(i + 2 * n) - center) / c_span;
                (r, (y - kr * r - kb * blue) / (1. - kr - kb), blue)
            };
            if to.matrix == 0 {
                for (plane, v) in [g, blue, r].into_iter().enumerate() {
                    put(i + plane * n, base + v * y_out);
                }
            } else {
                let l = r2 * r + (1. - r2 - b2) * g + b2 * blue;
                put(i, base + y_out * l);
                put(i + n, center + c_out * (blue - l) / (2. * (1. - b2)));
                put(i + 2 * n, center + c_out * (r - l) / (2. * (1. - r2)));
            }
        }
    }
    Ok(PlanarImage {
        width: image.width,
        height: image.height,
        format,
        source_color: to,
        bytes,
    })
}
