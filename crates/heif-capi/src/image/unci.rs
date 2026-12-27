// SPDX-License-Identifier: LGPL-3.0-or-later
//! Native uncompressed stills and random-order storage tiles.
use super::{
    Handle, Image, Output, Plane,
    components::{Info, Pattern, Site, channel},
};
use crate::{
    Error, Failure, NULL, UNSUPPORTED,
    context::Context,
    encode::options::{self, EncodingOptions},
    ffi::*,
    guarded,
};
use heif_core::{ImageIndex, uncompressed as unc};
use std::ptr;
use unc::{Compression, Layout, SampleFormat, Sampling, UnciEncodingOptions, UnciParameters};

#[repr(C)]
#[derive(Clone, Copy)]
pub(crate) struct Parameters {
    version: i32,
    w: u32,
    h: u32,
    tw: u32,
    th: u32,
    compression: i32,
}
impl Default for Parameters {
    fn default() -> Self {
        Self {
            version: 1,
            w: 0,
            h: 0,
            tw: 0,
            th: 0,
            compression: 0,
        }
    }
}
impl Parameters {
    fn read(&self) -> Result<UnciParameters, Error> {
        if self.version < 1 {
            return Err(BAD);
        }
        Ok(UnciParameters {
            version: 1,
            image_width: self.w,
            image_height: self.h,
            tile_width: self.tw,
            tile_height: self.th,
            compression: match self.compression {
                0 => None,
                3 => Some(Compression::Deflate),
                4 => Some(Compression::Zlib),
                5 => Some(Compression::Brotli),
                _ => return Err(BAD),
            },
        })
    }
}
alloc!(heif_unci_image_parameters_alloc, Parameters);
release!(heif_unci_image_parameters_release, Parameters);
#[unsafe(no_mangle)]
unsafe extern "C" fn heif_unci_image_parameters_copy(dst: *mut Parameters, src: *const Parameters) {
    if dst.is_null() || src.is_null() {
        return;
    }
    // SAFETY: version 1 defines every field. Self-copy is permitted.
    unsafe {
        let version = (*dst).version;
        if version.min((*src).version) == 1 {
            *dst = Parameters { version, ..*src }
        }
    }
}

pub(crate) fn format(l: &Layout) -> (i32, i32) {
    let kinds: Vec<_> = l.components.iter().map(|c| c.kind).collect();
    match &kinds[..] {
        [0 | 1] | [0 | 1, 7] => (2, 0),
        [1, 2, 3] | [1, 2, 3, 7] => (
            0,
            match l.sampling {
                Sampling::Full => 3,
                Sampling::Yuv420 => 1,
                Sampling::Yuv422 => 2,
                Sampling::Yuv411 => 99,
            },
        ),
        [4, 5, 6] | [4, 5, 6, 7] => (1, 3),
        [11] => (4, 0),
        _ => (3, 0),
    }
}
pub(crate) fn convert(img: &Image) -> Result<unc::Image, Error> {
    let mut specs = Vec::new();
    let mut planes = Vec::new();
    let mut take =
        |data: &[u8], stride: usize, info: Info, step: usize, swap: bool| -> Result<(), Error> {
            let mut c = unc::Component::unsigned(info.kind, info.bits as u16);
            c.format = match info.format {
                0 => SampleFormat::Unsigned,
                1 => SampleFormat::Float,
                2 => SampleFormat::Complex,
                3 => SampleFormat::Signed,
                _ => return Err(BAD),
            };
            let unit = c.bytes();
            let mut dst = Vec::new();
            if unit == 0 || step < unit {
                return Err(BAD);
            }
            for y in 0..info.height as usize {
                for x in 0..info.width as usize {
                    let i = stride * y + step * x;
                    dst.extend_from_slice(data.get(i..i + unit).ok_or(BAD)?);
                }
            }
            if swap {
                for v in dst.chunks_exact_mut(2) {
                    v.swap(0, 1)
                }
            }
            specs.push(c);
            planes.push(dst);
            Ok(())
        };
    for v in &img.channels {
        let p = &v.plane;
        let step = p.bits as usize / 8;
        let count = if p.channel == 10 {
            if matches!(img.chroma, 11 | 13 | 15) {
                4
            } else {
                3
            }
        } else {
            1
        };
        for k in 0..count {
            let kind = match p.channel {
                0 if img.colorspace == 2 => 0,
                0..=6 => (p.channel + 1) as u16,
                10 => 4 + k as u16,
                11 => 11,
                12 => 8,
                13 => 9,
                _ => return Err(BAD),
            };
            let data = p.pixels.get(v.offset + step / count * k..).ok_or(BAD)?;
            take(
                data,
                v.stride as usize,
                Info {
                    width: p.width,
                    height: p.height,
                    channel: p.channel,
                    bits: p.range,
                    format: 0,
                    kind,
                },
                step,
                p.channel == 10 && matches!(img.chroma, 12 | 13),
            )?;
        }
    }
    for v in &img.components.extra {
        if v.stride != 0 {
            take(
                v.bytes(),
                v.stride,
                v.info,
                (v.info.bits as usize).div_ceil(8).next_power_of_two(),
                false,
            )?
        }
    }
    // The plane and custom allocations are stored separately. Restore
    // insertion order before emitting cmpd/uncC and the component IDs.
    let mut tail = specs.len()
        - img
            .components
            .extra
            .iter()
            .filter(|v| v.stride != 0)
            .count();
    let mut references = 0;
    for extra in &img.components.extra {
        if extra.stride == 0 {
            references += 1;
            continue;
        }
        let at = extra.id as usize - 1 - references;
        specs[at..=tail].rotate_right(1);
        planes[at..=tail].rotate_right(1);
        tail += 1;
    }
    let mut layout = Layout::new(specs, unc::Interleave::Component);
    layout.sampling = match img.chroma {
        1 => Sampling::Yuv420,
        2 => Sampling::Yuv422,
        _ => Sampling::Full,
    };
    if let Some(p) = &img.components.pattern {
        let sites = p
            .sites
            .iter()
            .map(|s| {
                let (d, _, _) = img.component(s.id).ok_or(BAD)?;
                Ok(unc::Site {
                    kind: d.kind,
                    gain_bits: s.gain.to_bits(),
                })
            })
            .collect::<Result<_, Error>>()?;
        layout.pattern = Some(unc::BayerPattern {
            width: p.w,
            height: p.h,
            sites,
        });
    }
    Ok(unc::Image {
        width: img.width,
        height: img.height,
        color: img.profiles.nclx,
        layout,
        planes,
    })
}
pub(crate) unsafe fn encode(
    c: &mut Context,
    img: &Image,
    o: &EncodingOptions,
    direct: Option<&Parameters>,
    preserve_capture: bool,
) -> Result<Handle, Error> {
    c.limits.check_pixels(img.width, img.height)?;
    // Direct parameters take precedence, including over a nested value
    // which would fail validation if it were actually selected.
    let nested = if direct.is_some() {
        None
    } else {
        // SAFETY: the versioned copy preserves the caller's live nested borrow.
        unsafe { o.unci_parameters.cast::<Parameters>().as_ref() }
    }
    .map(Parameters::read)
    .transpose()?;
    let options = UnciEncodingOptions {
        version: o.version,
        prefer_short_form: o.prefer_short != 0,
        unci_parameters: nested,
    };
    if preserve_capture {
        img.check_sensor_state()?;
    }
    let template = convert(img)?;
    let sensors = img.sensor_properties(&template)?;
    let (file, encoder) = if let Some(p) = direct {
        c.limits.check_pixels(p.w, p.h)?;
        let mut e = options
            .add_empty(Some(p.read()?), &template)
            .map_err(Failure::from)?;
        e.set_sensors(sensors);
        (e.snapshot().map_err(Failure::from)?, Some(e))
    } else {
        (
            options
                .encode_with_sensors(&template, &sensors)
                .map_err(Failure::from)?,
            None,
        )
    };
    let file = if preserve_capture {
        crate::capture::unci(file, img)?
    } else {
        file
    };
    let handle = c.install_single(file)?;
    c.settings.notes().unci = encoder;
    for (&id, s) in &img.components.content {
        crate::annotations::component_id(&handle, id - 1, s.clone());
    }
    Ok(handle)
}
#[unsafe(no_mangle)]
unsafe extern "C" fn heif_context_add_empty_unci_image(
    c: Option<&mut Context>,
    p: Option<&Parameters>,
    o: *const EncodingOptions,
    img: Option<&Image>,
    out: Option<&mut *mut Handle>,
) -> Error {
    guarded(|| {
        let out = out.ok_or(NULL)?;
        *out = ptr::null_mut();
        let mut opts = EncodingOptions::default();
        // SAFETY: only the versioned prefix and live nested parameters are read.
        unsafe {
            options::heif_encoding_options_copy(&mut opts, o);
            let img = img.ok_or(NULL)?;
            let params = p
                .or_else(|| opts.unci_parameters.cast::<Parameters>().as_ref())
                .ok_or(BAD)?;
            *out = owned(encode(c.ok_or(NULL)?, img, &opts, Some(params), false)?)
        }
        Ok(())
    })
}
pub(crate) fn tile(c: &Context, x: u32, y: u32, img: &Image) -> Result<(), Error> {
    let v = convert(img)?;
    c.settings
        .notes()
        .unci
        .as_mut()
        .ok_or(BAD)?
        .set_tile(x, y, &v)
        .map_err(|e| Failure::from(e).into())
}
pub(crate) fn decode(
    h: &Handle,
    space: i32,
    chroma: i32,
    xy: Option<(u32, u32)>,
    ignore_transformations: bool,
) -> Result<Image, Error> {
    let mut img = decode_pixels(h, space, chroma, xy, ignore_transformations)?;
    if h.info.coded {
        let props = ImageIndex::parse(h.bytes())
            .and_then(|i| i.associated_properties(h.info.id))
            .map_err(Failure::from)?;
        img.read_sensors(&props)?;
    }
    Ok(img)
}

fn decode_pixels(
    h: &Handle,
    space: i32,
    chroma: i32,
    xy: Option<(u32, u32)>,
    ignore_transformations: bool,
) -> Result<Image, Error> {
    let raw = if !h.info.coded {
        let mut grid = unc::GridReader::parse(h.bytes()).map_err(Failure::from)?;
        match xy {
            Some((x, y)) => grid.decode_tile(x, y),
            None => grid.decode(),
        }
    } else {
        let item = ImageIndex::parse(h.bytes())
            .and_then(|i| i.resolve(h.info.id))
            .map_err(Failure::from)?;
        // Do not silently return the stored pixels when the caller
        // requested a presentation transform we cannot yet perform.
        if item.has_transform && !ignore_transformations {
            return Err(UNSUPPORTED);
        }
        let item = item.coded_view();
        match xy {
            Some((x, y)) => item.decode_uncompressed_tile(x, y),
            None => item.decode_uncompressed(),
        }
    }
    .map_err(Failure::from)?;
    let (width, height) = (raw.width, raw.height);
    let (cs, ch) = format(&raw.layout);
    if space == 1 && matches!(chroma, 10 | 11) {
        let mut bytes = if cs == 1 && raw.planes.len() == 3 {
            let rgb = raw.to_sdr8().map_err(Failure::from)?;
            let step = if chroma == 10 { 3 } else { 4 };
            let mut data = vec![255; rgb.planes[0].len() * step];
            for (k, channel) in rgb.planes.iter().enumerate() {
                for (pixel, sample) in data.chunks_exact_mut(step).zip(channel) {
                    pixel[k] = *sample;
                }
            }
            data
        } else {
            raw.to_rgba8().map_err(Failure::from)?
        };
        if chroma == 10 && raw.planes.len() != 3 {
            bytes = bytes
                .chunks_exact(4)
                .flat_map(|v| v[..3].iter().copied())
                .collect()
        }
        return Ok(Image::new(super::packed(
            chroma,
            Plane {
                channel: 10,
                width,
                height,
                bits: if chroma == 10 { 24 } else { 32 },
                range: 8,
                pixels: bytes,
            },
            false,
        ))?);
    }
    if ![cs, 99].contains(&space) || ![ch, 99].contains(&chroma) {
        return Err(UNSUPPORTED);
    }
    let descriptions = raw.component_descriptions().map_err(Failure::from)?;
    if cs < 3
        && raw
            .layout
            .components
            .iter()
            .all(|c| c.format == SampleFormat::Unsigned && matches!(c.depth, 8 | 10 | 12 | 16))
    {
        let planes = descriptions
            .entries
            .iter()
            .zip(raw.planes)
            .map(|(d, pixels)| Plane {
                channel: channel(d.kind),
                width: d.width,
                height: d.height,
                bits: if d.depth > 8 { 16 } else { 8 },
                range: d.depth.into(),
                pixels,
            })
            .collect();
        return Ok(Image::new(Output {
            colorspace: cs,
            chroma: ch,
            nclx: raw.color,
            premultiplied: false,
            planes,
        })?);
    }
    let mut img = Image {
        width,
        height,
        colorspace: cs,
        chroma: ch,
        extra: Default::default(),
        camera: None,
        components: Default::default(),
        profiles: Default::default(),
        _reservation: None,
        warnings: vec![],
        channels: vec![],
        chroma_location: None,
        premultiplied: false,
    };
    for (k, d) in descriptions.entries.iter().enumerate() {
        img.add_extra(Info {
            channel: channel(d.kind),
            kind: d.kind,
            bits: d.depth.into(),
            width: d.width,
            height: d.height,
            format: if d.depth == 0 { 255 } else { d.format as i32 },
        })?;
        if let Some(data) = raw.planes.get(k) {
            let v = &mut img.components.extra[k];
            let stride = v.stride;
            let unit = raw.layout.components[k].bytes();
            for (src, dst) in data
                .chunks_exact(d.width as usize * unit)
                .zip(v.bytes_mut().chunks_exact_mut(stride))
            {
                for (s, d) in src
                    .chunks_exact(unit)
                    .zip(dst.chunks_exact_mut(unit.next_power_of_two()))
                {
                    d[..unit].copy_from_slice(s)
                }
            }
        }
    }
    if let Some(b) = raw.layout.pattern {
        let sites = b
            .sites
            .iter()
            .zip(descriptions.site_ids)
            .map(|(s, id)| Site {
                id,
                gain: f32::from_bits(s.gain_bits),
            })
            .collect();
        img.components.pattern = Some(Pattern {
            w: b.width,
            h: b.height,
            sites,
        });
    }
    Ok(img)
}

#[cfg(all(
    test,
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64")
))]
#[test]
fn c_layout() {
    crate::layout::fields!("heif_unci_image_parameters", Parameters, version=>version,
        image_width=>w, image_height=>h, tile_width=>tw, tile_height=>th, compression=>compression);
}
