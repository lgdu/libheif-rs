// SPDX-License-Identifier: LGPL-3.0-or-later
//! Decode only once. Materialize visible rows before the native frame expires.
//! Reference: libheif 1.23.7 context.cc and color-conversion/colorconversion.cc.
use super::{Codec, Failure, Info, pack};
use crate::options::Settings;
use heif_core::Nclx;
use heif_pixels::{
    AlphaPrecision, ChromaFilter, ENCODE_COLOR, Format, PlanarImage, PlaneView, Planes, WideFormat,
    reserve_pixels,
};

const YUV: i32 = 0;
const RGB: i32 = 1;
const MONO: i32 = 2;
const UNDEFINED: i32 = 99;

pub(crate) struct Output {
    pub nclx: Option<Nclx>,
    pub colorspace: i32,
    pub chroma: i32,
    pub premultiplied: bool,
    pub planes: Vec<Plane>,
}

pub(crate) struct Plane {
    pub channel: i32,
    pub width: u32,
    pub height: u32,
    pub bits: i32,
    pub range: i32,
    pub pixels: Vec<u8>,
}

pub(crate) fn planes(
    data: &[u8],
    info: &Info,
    colorspace: i32,
    chroma: i32,
    options: &Settings,
    threads: u32,
) -> Result<Output, Failure> {
    if info.mixed_grid {
        return Err(Failure::MixedGrid);
    }
    let progress = options.progress_observer();
    if matches!(info.codec, Codec::Hevc)
        && info.primary
        && info.coded
        && !info.alpha
        && info.luma == 8
        && (info.width, info.height) != (info.ispe_width, info.ispe_height)
        && (colorspace, chroma) == (RGB, 10)
        && !options.only_preferred
        && !options.ignore_transformations
        && !options.has_callbacks()
    {
        if let Some(image) = heif_heic::decode_transformed_rgb8_observed(
            data,
            info.id,
            threads,
            options.plane_options(),
            &progress,
        )? {
            if (image.width, image.height) != (info.width, info.height) {
                return Err(Failure::Invalid);
            }
            let result = Output {
                nclx: None,
                colorspace,
                chroma,
                premultiplied: false,
                planes: vec![Plane {
                    channel: 10,
                    width: image.width,
                    height: image.height,
                    bits: 24,
                    range: 8,
                    pixels: image.rgb,
                }],
            };
            OutputSpec {
                colorspace,
                chroma,
                size: (info.width, info.height),
                range: 8,
                alpha: None,
            }
            .check(Some(&result))?;
            return Ok(result);
        }
    }
    let render = |view: PlaneView<'_>, mask: Option<PlaneView<'_>>, prem| {
        let size = if options.ignore_transformations {
            (info.ispe_width, info.ispe_height)
        } else {
            (info.width, info.height)
        };
        if (view.width(), view.height()) != size
            || mask
                .as_ref()
                .is_some_and(|m| (m.width(), m.height()) != size)
        {
            return Err(if options.ignore_transformations && !info.coded {
                Failure::ImageSize
            } else {
                Failure::Invalid
            });
        }
        let _intermediate = if options.defer_rgb8_scratch {
            let signal = view.source_color();
            let direct = view.format() == Format::I420
                && mask.is_none()
                && signal.full_range
                && !matches!(signal.matrix, 0 | 8 | 11 | 14);
            options
                .budget
                .as_ref()
                .filter(|_| !direct)
                .map(|b| b.reserve_rgb_scratch(size.0, size.1, view.format().bit_depth()))
                .transpose()
                .map_err(|_| Failure::Limit)?
        } else {
            None
        };
        render(view, mask, prem, colorspace, chroma, options, info.overlay)
    };
    match info.codec {
        Codec::Plugin(_) => Err(Failure::UnsupportedFeature),
        Codec::Av1 => match heif_avif::with_item_planes_observed(
            data,
            info.id,
            threads,
            options.plane_options(),
            &progress,
            render,
        ) {
            // libheif exposes the first presentation for temporal AV1 items.
            // Never substitute a preview on an invalid point, a codec error
            // or a missing auxiliary image. Strict stills require one output.
            Err(heif_avif::DecodeError::Unsupported("AV1 picture layout"))
                if info.coded && !info.alpha && !options.strict && !options.has_callbacks() =>
            {
                let limit = options
                    .budget
                    .as_ref()
                    .map_or(0, |b| b.snapshot().max_sequence_frames);
                let frames = match limit {
                    0 => 1_000_000,
                    n => n.min(1_000_000) as usize,
                };
                heif_avif::with_item_temporal_preview(data, info.id, threads, frames, |view| {
                    render(view, None, false)
                })?
            }
            result => result?,
        },
        Codec::Hevc => heif_heic::with_item_planes_observed(
            data,
            info.id,
            threads,
            options.plane_options(),
            &progress,
            render,
        )?,
    }
}

/// Render a validated source image or tile with identical conversion semantics.
pub(crate) fn render(
    view: PlaneView<'_>,
    mask: Option<PlaneView<'_>>,
    prem: bool,
    colorspace: i32,
    chroma: i32,
    options: &Settings,
    overlay: bool,
) -> Result<Output, Failure> {
    let (source, spec) = request(&view, mask.as_ref(), colorspace, chroma, options, overlay);
    let (colorspace, chroma) = (spec.colorspace, spec.chroma);
    let mut out = Output {
        nclx: None,
        colorspace,
        chroma,
        premultiplied: prem,
        planes: Vec::new(),
    };
    match (colorspace, chroma) {
        (RGB, 10..=15) => out.packed(&view, mask.as_ref(), options)?,
        (RGB, 3) | (YUV, 1..=3) | (MONO, 0) => out.planar(&view, mask.as_ref(), source, options)?,
        _ => return Err(Failure::Conversion),
    }
    spec.check(Some(&out))?;
    Ok(out)
}

fn request(
    view: &PlaneView<'_>,
    mask: Option<&PlaneView<'_>>,
    colorspace: i32,
    chroma: i32,
    options: &Settings,
    overlay: bool,
) -> (i32, OutputSpec) {
    let sampling = i32::from(view.format().chroma_id());
    let source = if overlay {
        RGB
    } else if sampling == 0 {
        MONO
    } else {
        YUV
    };
    let colorspace = if colorspace == UNDEFINED {
        source
    } else {
        colorspace
    };
    let chroma = if chroma == UNDEFINED {
        sampling
    } else {
        chroma
    };
    let depth = view.format().bit_depth();
    let range = match chroma {
        10 | 11 => 8,
        12..=15 => depth.max(10),
        _ if options.convert_hdr_to_8bit => 8,
        _ => depth,
    };
    let target = options.profile.unwrap_or(if options.passthrough {
        view.source_color()
    } else {
        ENCODE_COLOR
    });
    let (input_signal, output_signal) = yuv_profiles(view.source_color(), target, options);
    let preserve = source == colorspace
        && chroma == sampling
        && range == depth
        && (colorspace != YUV || input_signal == output_signal);
    let alpha = mask.map(|m| {
        if preserve {
            m.format().bit_depth()
        } else {
            range
        }
    });
    let spec = OutputSpec {
        colorspace,
        chroma,
        range,
        alpha,
        size: (view.width(), view.height()),
    };
    (source, spec)
}

/// The plugin's input and output can have different sampling and precision.
/// Use the same plane contract as the renderer, and hold the returned
/// reservation across the conversion and the lifetime of its output.
pub(crate) fn reserve_external(
    view: &PlaneView<'_>,
    mask: Option<&PlaneView<'_>>,
    space: i32,
    chroma: i32,
    options: &Settings,
    budget: &std::sync::Arc<crate::limits::Budget>,
) -> Result<crate::limits::Reservation, crate::Error> {
    let (_, spec) = request(view, mask, space, chroma, options, false);
    let limits = budget.snapshot();
    let channels = spec.channels()?;
    let alpha = spec.alpha.filter(|_| spec.chroma < 10).map(|_| 6);
    budget.retain_frame(channels.iter().copied().chain(alpha).map(|channel| {
        let (w, h, _, bits) = spec.layout(channel)?;
        limits
            .plane_layout(w, h, (bits / 8) as u64)
            .map(|(_, size)| size)
    }))
}

/// Validate the actual result against the requested state, independently of
/// the chosen conversion route. This also covers no-op plane copies.
struct OutputSpec {
    colorspace: i32,
    chroma: i32,
    size: (u32, u32),
    range: u8,
    alpha: Option<u8>,
}
impl OutputSpec {
    fn channels(&self) -> Result<&'static [i32], Failure> {
        let channels: &[i32] = match (self.colorspace, self.chroma) {
            (YUV, 1..=3) => &[0, 1, 2],
            (RGB, 3) => &[3, 4, 5],
            (RGB, 10..=15) => &[10],
            (MONO, 0) => &[0],
            _ => return Err(Failure::Conversion),
        };
        Ok(channels)
    }

    fn layout(&self, channel: i32) -> Result<(u32, u32, u8, i32), Failure> {
        let (w, h) = self.size;
        let range = if channel == 6 {
            self.alpha.ok_or(Failure::Conversion)?
        } else {
            self.range
        };
        let count = if channel == 10 {
            3 + (self.chroma & 1)
        } else {
            1
        };
        let bits = count * if range > 8 { 16 } else { 8 };
        let (width, height) = crate::image::channel_dimensions(self.chroma, channel, w, h);
        Ok((width, height, range, bits))
    }

    fn check(&self, output: Option<&Output>) -> Result<(), Failure> {
        let output = output.ok_or(Failure::Conversion)?;
        let (w, h) = self.size;
        if (output.colorspace, output.chroma) != (self.colorspace, self.chroma) || w == 0 || h == 0
        {
            return Err(Failure::Conversion);
        }
        let channels = self.channels()?;
        let alpha = self.alpha.filter(|_| self.chroma < 10);
        if output.planes.len() != channels.len() + usize::from(alpha.is_some()) {
            return Err(Failure::Conversion);
        }
        for (i, p) in output.planes.iter().enumerate() {
            let channel = channels.get(i).copied().unwrap_or(6);
            let (width, height, range, bits) = self.layout(channel)?;
            let len = (width as usize)
                .checked_mul(height as usize)
                .and_then(|n| n.checked_mul(bits as usize / 8))
                .ok_or(Failure::Limit)?;
            if (
                p.channel,
                p.range,
                p.bits,
                p.width,
                p.height,
                p.pixels.len(),
            ) != (channel, i32::from(range), bits, width, height, len)
            {
                return Err(Failure::Conversion);
            }
        }
        Ok(())
    }
}

impl Output {
    pub(crate) fn packed(
        &mut self,
        view: &PlaneView<'_>,
        mask: Option<&PlaneView<'_>>,
        options: &Settings,
    ) -> Result<(), Failure> {
        let prepared = if options.only_preferred
            && matches!(view.format().chroma_id(), 1 | 2)
            && options.upsampling != 1
        {
            if options.upsampling != 2 {
                return Err(Failure::Conversion);
            }
            // The reference changes precision before filtering unless
            // the request also drops stored alpha, which instead follows
            // the filter -> planar RGB -> target depth path.
            let depth = view.format().bit_depth();
            let filtered_depth = if mask.is_some() && self.chroma & 1 == 0 {
                depth
            } else if self.chroma < 12 {
                8
            } else {
                depth.max(10)
            };
            Some(Native::new(bilinear(view.to_planar()?, filtered_depth)?))
        } else if matches!(self.chroma, 12 | 14) && mask.is_some() && view.format() == Format::I444
        {
            // Dropping an 8-bit alpha plane on 4:4:4 selects the
            // YCbCr8 -> YCbCr10 -> RGB10 route, unlike opaque RGB.
            Some(Native::new(intermediate(view.to_planar()?, 10)?))
        } else {
            None
        };
        let filtered = prepared.as_ref().map(Native::view);
        let view = filtered.as_ref().unwrap_or(view);
        let (width, height) = (view.width(), view.height());
        let alpha = self.chroma & 1 != 0;
        let precision = AlphaPrecision::Libheif;
        let (pixels, bits, range) = if self.chroma < 12 {
            let bytes = if mask.is_some() && alpha {
                view.to_rgba8_with_precision(mask, self.premultiplied, precision)?
                    .rgba
            } else {
                pack(
                    view.to_avif_rgb8()?.rgb,
                    width as usize * height as usize,
                    false,
                    alpha,
                )?
            };
            (bytes, if alpha { 32 } else { 24 }, 8)
        } else {
            // A wide request forces a minimum target depth of ten. The
            // reference has no direct 12 -> 10 conversion in its pipeline.
            if options.convert_hdr_to_8bit && view.format().bit_depth() == 12 {
                return Err(Failure::Conversion);
            }
            let format = match self.chroma {
                12 => WideFormat::RgbBe,
                13 => WideFormat::RgbaBe,
                14 => WideFormat::RgbLe,
                15 => WideFormat::RgbaLe,
                _ => return Err(Failure::Conversion),
            };
            let wide = if let Some(mask) = mask.filter(|_| alpha) {
                view.to_wide_rgba_with_precision(format, mask, precision)?
            } else {
                view.to_avif_wide_rgb(format)?
            };
            (
                wide.bytes,
                if alpha { 64 } else { 48 },
                i32::from(wide.bit_depth),
            )
        };
        // libheif carries the image's premultiplication flag through
        // conversion even when the caller omits the alpha channel.
        self.planes.push(Plane {
            channel: 10,
            width,
            height,
            bits,
            range,
            pixels,
        });
        Ok(())
    }

    fn planar(
        &mut self,
        view: &PlaneView<'_>,
        mask: Option<&PlaneView<'_>>,
        source: i32,
        options: &Settings,
    ) -> Result<(), Failure> {
        let original = view.format();
        let depth = original.bit_depth();
        let range = if options.convert_hdr_to_8bit {
            8
        } else {
            depth
        };
        let same_layout =
            source == self.colorspace && i32::from(original.chroma_id()) == self.chroma;
        let color = view.source_color();
        let target_profile = options.profile.unwrap_or(if options.passthrough {
            color
        } else {
            ENCODE_COLOR
        });
        let target = format(self.chroma, depth)?;
        let converted = match self.colorspace {
            MONO if source != MONO => return Err(Failure::Conversion),
            MONO => None,
            RGB if source == RGB => None,
            RGB => Some(to_rgb(view, target, options)?),
            _ => to_yuv(view, target, target_profile, options)?,
        };
        let owned = converted.map(Native::new);
        let output = owned.as_ref().map(Native::view);
        let image = output.as_ref().unwrap_or(view);
        if self.colorspace != RGB {
            // Color conversions that go via RGB tag the final YUV planes
            // with the conversion target. Unconverted output keeps the
            // source tags, including deliberately unspecified fields.
            self.nclx = Some(image.source_color());
        }
        for i in 0..image.format().plane_count() {
            // Planar RGB is stored in G,B,R order in the Rust adapters.
            let (channel, plane) = if self.colorspace == RGB {
                (3 + i as i32, [2, 0, 1][i])
            } else {
                (i as i32, i)
            };
            self.planes.push(copy_plane(image, plane, channel, range)?);
        }
        if let Some(mask) = mask {
            // When no conversion is needed, the decoder's independent
            // alpha precision survives. Otherwise coverage follows color.
            let untouched = same_layout && range == depth && owned.is_none();
            let bits = if untouched {
                mask.format().bit_depth()
            } else {
                range
            };
            self.planes.push(copy_plane(mask, 0, 6, bits)?);
        }
        Ok(())
    }
}

fn intermediate(mut image: PlanarImage, depth: u8) -> Result<PlanarImage, Failure> {
    let original = image.format;
    let target = format(original.chroma_id().into(), depth)?;
    let n = image.bytes.len();
    if depth > original.bit_depth() {
        image
            .bytes
            .try_reserve_exact(n)
            .map_err(|_| Failure::Memory)?;
        image.bytes.resize(n * 2, 0);
        // Expand backwards so the 8-bit input can share the allocation.
        for i in (0..n).rev() {
            let word = original.rescale_alpha(image.bytes[i].into(), target);
            image.bytes[2 * i..2 * i + 2].copy_from_slice(&word.to_le_bytes());
        }
    } else if depth < original.bit_depth() {
        for i in 0..n / 2 {
            let word = u16::from_le_bytes([image.bytes[2 * i], image.bytes[2 * i + 1]]);
            image.bytes[i] = (word >> (original.bit_depth() - 8)) as u8;
        }
        image.bytes.truncate(n / 2);
    }
    image.format = target;
    if image.source_color.matrix == 2 {
        image.source_color.matrix = ENCODE_COLOR.matrix;
    }
    Ok(image)
}

fn bilinear(image: PlanarImage, depth: u8) -> Result<PlanarImage, Failure> {
    Ok(intermediate(image, depth)?.resample_chroma(format(3, depth)?, ChromaFilter::Bilinear)?)
}

fn copy_plane(
    view: &PlaneView<'_>,
    index: usize,
    channel: i32,
    range: u8,
) -> Result<Plane, Failure> {
    let (width, height) = view.dimensions(index).ok_or(Failure::Invalid)?;
    let dest = format(0, range)?;
    let unit = dest.bytes_per_sample();
    let size = width
        .checked_mul(height)
        .and_then(|n| n.checked_mul(unit))
        .ok_or(Failure::Limit)?;
    let mut pixels = reserve_pixels(size)?;
    let src = view.format();
    for y in 0..height {
        let row = view.row(index, y).ok_or(Failure::Invalid)?;
        if src.bit_depth() == range {
            pixels.extend_from_slice(row);
        } else {
            for code in row.chunks_exact(src.bytes_per_sample()) {
                let sample = if src.bit_depth() == 8 {
                    u16::from(code[0])
                } else {
                    u16::from_ne_bytes([code[0], code[1]])
                };
                let value = src.rescale_alpha(sample, dest);
                if range == 8 {
                    pixels.push(value as u8);
                } else {
                    pixels.extend_from_slice(&value.to_ne_bytes());
                }
            }
        }
    }
    Ok(Plane {
        channel,
        width: width as u32,
        height: height as u32,
        bits: (unit * 8) as i32,
        range: range.into(),
        pixels,
    })
}

pub(crate) fn format(chroma: i32, depth: u8) -> Result<Format, Failure> {
    use Format::*;
    let formats = match chroma {
        0 => [I400, I400p10, I400p12],
        1 => [I420, I420p10, I420p12],
        2 => [I422, I422p10, I422p12],
        3 => [I444, I444p10, I444p12],
        _ => return Err(Failure::Conversion),
    };
    match depth {
        8 => Ok(formats[0]),
        10 => Ok(formats[1]),
        12 => Ok(formats[2]),
        _ => Err(Failure::Conversion),
    }
}

fn to_rgb(
    view: &PlaneView<'_>,
    target: Format,
    options: &Settings,
) -> Result<PlanarImage, Failure> {
    let mut image = view.to_planar()?;
    if matches!(image.format.chroma_id(), 1 | 2)
        && options.only_preferred
        && options.upsampling != 1
    {
        if options.upsampling != 2 {
            return Err(Failure::Conversion);
        }
        let depth = if options.convert_hdr_to_8bit {
            8
        } else {
            image.format.bit_depth()
        };
        image = bilinear(image, depth)?;
    }
    let target = format(target.chroma_id().into(), image.format.bit_depth())?;
    Ok(image.convert_via_rgb(
        target,
        Nclx {
            matrix: 0,
            ..ENCODE_COLOR
        },
    )?)
}

// Output validation and the converter must agree on whether the target
// profile actually changes sample values, including unspecified NCLX tags.
fn yuv_profiles(mut source: Nclx, mut profile: Nclx, options: &Settings) -> (Nclx, Nclx) {
    // Resolve unspecified input values first. Unspecified fields of an
    // explicit target inherit the resolved input. Transfer alone is ignored.
    if source.matrix == 2 {
        source.matrix = ENCODE_COLOR.matrix;
    }
    if source.primaries == 2 {
        source.primaries = ENCODE_COLOR.primaries;
    }
    if profile.matrix == 2 {
        profile.matrix = source.matrix;
    }
    if profile.primaries == 2 {
        profile.primaries = source.primaries;
    }
    // libheif ignores transfer on an explicit target. A conversion via
    // RGB inherits the resolved input transfer, but a direct return
    // below preserves the original signal even when it is unspecified.
    if options.profile.is_some() || profile.transfer == 2 {
        profile.transfer = if source.transfer == 2 {
            ENCODE_COLOR.transfer
        } else {
            source.transfer
        };
    }
    source.transfer = profile.transfer;
    (source, profile)
}

fn to_yuv(
    view: &PlaneView<'_>,
    target: Format,
    profile: Nclx,
    options: &Settings,
) -> Result<Option<PlanarImage>, Failure> {
    let (source, profile) = yuv_profiles(view.source_color(), profile, options);
    let input = view.format();
    if input == target && source == profile {
        return Ok(None);
    }
    let mut image = view.to_planar()?;
    let full = format(3, input.bit_depth())?;
    if input.plane_count() == 1 {
        let len = heif_pixels::PlanarInfo::required_bytes(image.width, image.height, target)
            .ok_or(Failure::Limit)?;
        image
            .bytes
            .try_reserve_exact(len - image.bytes.len())
            .map_err(|_| Failure::Memory)?;
        if input.bit_depth() == 8 {
            image.bytes.resize(len, 128);
        } else {
            let mid = (1u16 << (input.bit_depth() - 1)).to_le_bytes();
            while image.bytes.len() < len {
                image.bytes.extend_from_slice(&mid);
            }
        }
        image.format = target;
        return Ok(Some(image));
    }
    // The reference has direct bilinear and averaging operators. Its
    // nearest-neighbour operators are the two halves of the RGB round
    // trip. This affects luma as well as chroma, especially near clipping.
    if source == profile && source.matrix != 0 {
        if target == full && options.upsampling == 2 {
            return Ok(Some(image.resample_chroma(full, ChromaFilter::Bilinear)?));
        }
        if input == full && options.downsampling == 2 {
            return Ok(Some(image.resample_chroma(target, ChromaFilter::Average)?));
        }
        if options.only_preferred && (options.upsampling, options.downsampling) == (2, 2) {
            return Ok(image.convert_chroma(target.chroma_id())?);
        }
    }
    if options.only_preferred && input != full {
        match options.upsampling {
            1 => (),
            2 => image = image.resample_chroma(full, ChromaFilter::Bilinear)?,
            _ => return Err(Failure::Conversion),
        }
    }
    let output_depth = if options.convert_hdr_to_8bit {
        8
    } else {
        target.bit_depth()
    };
    // Only the indirect YUV conversion passes through three full-resolution
    // RGB planes. Passthrough and direct resampling return above.
    let _rgb = options
        .budget
        .as_ref()
        .map(|budget| budget.reserve_rgb_scratch(image.width, image.height, input.bit_depth()))
        .transpose()
        .map_err(|_| Failure::Limit)?;
    let output_format = format(target.chroma_id().into(), output_depth)?;
    if options.only_preferred && target != full {
        match options.downsampling {
            1 => (),
            2 => {
                let converted = image.convert_via_rgb(format(3, output_depth)?, profile)?;
                return Ok(Some(
                    converted.resample_chroma(output_format, ChromaFilter::Average)?,
                ));
            }
            #[cfg(heif_sharpyuv)]
            3 if target.chroma_id() == 1 && profile.matrix != 0 => {
                // Keep the decoded depth through RGB. SharpYUV quantizes
                // directly to the requested YUV depth, including HDR→8.
                let gbr = if image.format == full && source.matrix == 0 && source.full_range {
                    image
                } else {
                    image.convert_via_rgb(
                        full,
                        Nclx {
                            matrix: 0,
                            full_range: true,
                            ..profile
                        },
                    )?
                };
                return Ok(Some(heif_pixels::sharp_gbr(
                    &gbr.bytes,
                    gbr.width,
                    gbr.height,
                    input.bit_depth(),
                    output_format,
                    profile,
                )?));
            }
            _ => return Err(Failure::Conversion),
        }
    }
    Ok(Some(image.convert_via_rgb(output_format, profile)?))
}

// All adapter-owned planes are little endian. Re-establish the native
// word order expected by PlaneView exactly once after a conversion.
pub(crate) struct Native(PlanarImage);

impl Native {
    pub(crate) fn new(mut image: PlanarImage) -> Self {
        if cfg!(target_endian = "big") && image.format.bit_depth() > 8 {
            for word in image.bytes.chunks_exact_mut(2) {
                word.swap(0, 1);
            }
        }
        Self(image)
    }
    pub(crate) fn view(&self) -> PlaneView<'_> {
        PlaneView::new(
            self,
            self.0.width,
            self.0.height,
            self.0.source_color,
            self.0.format,
        )
    }
}

impl Planes for Native {
    fn row(&self, plane: usize, row: usize) -> &[u8] {
        let (w, h) = (self.0.width as usize, self.0.height as usize);
        let fmt = self.0.format;
        let cw = w.div_ceil(fmt.chroma_divisor());
        let ch = h.div_ceil(fmt.chroma_divisor_y());
        let unit = fmt.bytes_per_sample();
        let (offset, width) = if plane == 0 {
            (0, w)
        } else {
            (w * h + (plane - 1) * cw * ch, cw)
        };
        let start = (offset + width * row) * unit;
        &self.0.bytes[start..start + width * unit]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings() -> Settings {
        // SAFETY: a null options pointer asks for current defaults.
        unsafe { Settings::read(std::ptr::null(), "dav1d", false, false) }
            .ok()
            .unwrap()
    }

    fn test_frame(format: Format, source_color: Nclx, codes: &[u16]) -> Native {
        let bytes = codes
            .iter()
            .flat_map(|v| v.to_le_bytes().into_iter().take(format.bytes_per_sample()))
            .collect();
        let frame = PlanarImage {
            width: 3,
            height: 1,
            format,
            source_color,
            bytes,
        };
        frame.validate().unwrap();
        Native::new(frame)
    }

    fn output(colorspace: i32, chroma: i32) -> Output {
        Output {
            nclx: None,
            colorspace,
            chroma,
            premultiplied: false,
            planes: Vec::new(),
        }
    }

    #[test]
    fn odd_yuv12_keeps_two_chroma_samples_and_truncates_only_on_request() {
        let color = test_frame(
            Format::I420p12,
            ENCODE_COLOR,
            &[0, 0x78f, 4095, 5, 4094, 2048, 16],
        );
        let mut opts = settings();
        let mut native = output(YUV, 1);
        native.planar(&color.view(), None, YUV, &opts).unwrap();
        assert_eq!(native.planes.len(), 3);
        let cb = &native.planes[1];
        assert_eq!((cb.width, cb.height, cb.bits, cb.range), (2, 1, 16, 12));
        assert_eq!(cb.pixels, [5u16, 4094].map(u16::to_ne_bytes).as_flattened());
        opts.convert_hdr_to_8bit = true;
        let mut reduced = output(YUV, 1);
        reduced.planar(&color.view(), None, YUV, &opts).unwrap();
        assert_eq!(reduced.planes[0].pixels, [0, 0x78, 255]);
        assert_eq!(reduced.planes[1].pixels, [0, 255]);
        assert_eq!(reduced.planes[2].pixels, [128, 1]);
    }

    #[test]
    fn monochrome_with_independent_alpha_and_wide_words() {
        let y = test_frame(Format::I400p10, ENCODE_COLOR, &[1, 512, 1023]);
        let a = test_frame(Format::I400p12, ENCODE_COLOR, &[4, 4095, 0]);
        let opts = settings();
        let mut native = output(MONO, 0);
        native
            .planar(&y.view(), Some(&a.view()), MONO, &opts)
            .unwrap();
        assert_eq!(native.planes.len(), 2);
        assert_eq!((native.planes[1].channel, native.planes[1].range), (6, 12));
        for chroma in [12, 13, 14, 15] {
            let mut packed = output(RGB, chroma);
            packed.packed(&y.view(), Some(&a.view()), &opts).unwrap();
            let p = &packed.planes[0];
            let alpha = chroma % 2 == 1;
            assert_eq!(
                (p.channel, p.bits, p.range),
                (10, if alpha { 64 } else { 48 }, 10)
            );
            let mut expected = Vec::new();
            for (v, a) in [(1u16, 1u16), (512, 1023), (1023, 0)] {
                for code in [v, v, v, a].into_iter().take(if alpha { 4 } else { 3 }) {
                    expected.extend_from_slice(&if chroma < 14 {
                        code.to_be_bytes()
                    } else {
                        code.to_le_bytes()
                    });
                }
            }
            assert_eq!(p.pixels, expected);
        }
    }

    #[test]
    fn normalized_yuv_noop_preserves_independent_alpha() {
        let unknown = Nclx {
            primaries: 2,
            matrix: 2,
            transfer: 2,
            full_range: true,
        };
        let color = test_frame(Format::I444p12, unknown, &[2048; 9]);
        let mask = test_frame(Format::I400p10, unknown, &[0, 511, 1023]);
        let mut opts = settings();
        opts.passthrough = false;
        // An explicit transfer-only change and resolving unspecified defaults
        // both leave YUV data, source tags and the 10-bit mask intact.
        for profile in [
            None,
            Some(Nclx {
                transfer: 16,
                ..ENCODE_COLOR
            }),
        ] {
            opts.profile = profile;
            let output =
                render(color.view(), Some(mask.view()), false, YUV, 3, &opts, false).unwrap();
            assert_eq!(output.nclx, Some(unknown));
            let a = &output.planes[3];
            assert_eq!(a.range, 10);
            assert_eq!(
                a.pixels,
                [0u16, 511, 1023].map(u16::to_ne_bytes).as_flattened()
            );
        }
        opts.profile = Some(Nclx {
            full_range: false,
            ..ENCODE_COLOR
        });
        let changed = render(color.view(), Some(mask.view()), false, YUV, 3, &opts, false).unwrap();
        assert_eq!(changed.planes[3].range, 12);
    }

    #[test]
    fn native_and_explicit_profile_preserve_different_codes() {
        let color = test_frame(
            Format::I420,
            Nclx {
                full_range: false,
                ..ENCODE_COLOR
            },
            &[16, 235, 16, 128, 128, 128, 128],
        );
        let mut opts = settings();
        opts.passthrough = true;
        let mut native = output(YUV, 1);
        native.planar(&color.view(), None, YUV, &opts).unwrap();
        assert_eq!(native.planes[0].pixels, [16, 235, 16]);
        opts.passthrough = false;
        opts.profile = Some(ENCODE_COLOR);
        let mut full = output(YUV, 1);
        full.planar(&color.view(), None, YUV, &opts).unwrap();
        assert_eq!(full.planes[0].pixels, [0, 255, 0]);
        assert_eq!(full.planes[1].pixels, [128; 2]);
        assert_eq!(full.planes[2].pixels, [128; 2]);
        assert!(matches!(
            output(MONO, 0).planar(&color.view(), None, YUV, &opts),
            Err(Failure::Conversion)
        ));
    }

    #[test]
    fn dropping_444_alpha_widens_yuv_before_rgb() {
        // The reference's opaque and drop-alpha paths round in a different order.
        let yuv = test_frame(
            Format::I444,
            ENCODE_COLOR,
            &[33, 33, 33, 109, 109, 109, 134, 134, 134],
        );
        let mask = test_frame(Format::I400, ENCODE_COLOR, &[255, 127, 0]);
        let mut wide = output(RGB, 14);
        wide.packed(&yuv.view(), Some(&mask.view()), &settings())
            .unwrap();
        assert_eq!(wide.planes[0].pixels, [168, 0, 139, 0, 0, 0].repeat(3));
        let mut opaque = output(RGB, 14);
        opaque.packed(&yuv.view(), None, &settings()).unwrap();
        assert_eq!(opaque.planes[0].pixels, [164, 0, 140, 0, 0, 0].repeat(3));
    }

    #[test]
    fn planar_rgb_reorders_identity_gbr_channels() {
        let color = test_frame(
            Format::I444,
            Nclx {
                matrix: 0,
                ..ENCODE_COLOR
            },
            &[1, 2, 3, 4, 5, 6, 7, 8, 9],
        );
        let mut rgb = output(RGB, 3);
        rgb.planar(&color.view(), None, YUV, &settings()).unwrap();
        for (plane, expected) in rgb.planes.iter().zip([[7, 8, 9], [1, 2, 3], [4, 5, 6]]) {
            assert_eq!(plane.pixels, expected);
        }
    }
}

#[cfg(test)]
mod contracts;
