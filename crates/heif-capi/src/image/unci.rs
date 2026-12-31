// SPDX-License-Identifier: LGPL-3.0-or-later
//! Native uncompressed stills and random-order storage tiles.
use super::{
    Handle, Image, Plane,
    components::{Info, Pattern, Site, channel},
};
use crate::{
    Error, Failure, NULL,
    context::Context,
    encode::options::{self, EncodingOptions},
    ffi::*,
    guarded,
};
use heif_core::{ImageIndex, uncompressed as unc};
use std::ptr;
use unc::{Compression, Layout, SampleFormat, Sampling, UnciEncodingOptions, UnciParameters};

pub(crate) struct Draft {
    // Conversion to dense Rust planes erases packed vs planar and byte order.
    // Keep the original C storage contract for all subsequent tile writes.
    format: (i32, i32),
    pub(crate) encoder: unc::UnciEncoder,
}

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

pub(crate) fn format(components: &[unc::Component], sampling: Sampling) -> (i32, i32) {
    // Declaration order is significant for component IDs, not for
    // identifying RGB or YCbCr. Padding has no visual channel.
    let mut kinds: Vec<_> = components
        .iter()
        .map(|c| c.kind)
        .filter(|&k| k != 12)
        .collect();
    kinds.sort_unstable();
    match &kinds[..] {
        [0 | 1] | [0 | 1, 7] => (2, 0),
        [1, 2, 3] | [1, 2, 3, 7] => (
            0,
            match sampling {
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
    let mut take = |data: &[u8],
                    stride: usize,
                    info: Info,
                    step: usize,
                    swap: bool,
                    uri: Option<String>|
     -> Result<(), Error> {
        let mut c = unc::Component::unsigned(info.kind, info.bits as u16);
        c.uri = uri;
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
        if (p.width, p.height)
            != super::writable::subsampled(img.chroma, p.channel, img.width, img.height)
        {
            return Err(BAD);
        }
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
                None,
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
                v.uri.clone(),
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
    let file = if let Some((kind, icc)) = img.profiles.icc.as_ref().filter(|_| direct.is_none()) {
        let mut payload = Vec::new();
        payload
            .try_reserve_exact(4usize.checked_add(icc.len()).ok_or(Failure::Limit)?)
            .map_err(|_| Failure::Memory)?;
        payload.extend_from_slice(&kind.to_be_bytes());
        payload.extend_from_slice(icc);
        let primary = ImageIndex::parse(&file)
            .map_err(Failure::from)?
            .primary_id();
        heif_core::RegionWriter::new(&file)
            .and_then(|w| w.write_with_property(primary, *b"colr", &payload, false))
            .map_err(Failure::from)?
    } else {
        file
    };
    let handle = c.install_single(file)?;
    c.settings.notes().unci = encoder.map(|encoder| Draft {
        format: (img.colorspace, img.chroma),
        encoder,
    });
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
    let mut notes = c.settings.notes();
    let draft = notes.unci.as_mut().ok_or(BAD)?;
    if draft.format != (img.colorspace, img.chroma) {
        return Err(BAD);
    }
    draft
        .encoder
        .set_tile(x, y, &convert(img)?)
        .map_err(|e| Failure::from(e).into())
}

fn grid_error(err: heif_core::ItemError) -> Error {
    use heif_core::ItemError::Invalid;
    match err {
        Invalid("compressed unit length") => {
            crate::error(2, 150, c"Invalid decompressed data length")
        }
        Invalid("grid tile pixel depth") => crate::error(2, 132, c"Inconsistent grid pixel depth"),
        Invalid("grid tile chroma format") => Failure::MixedGrid.into(),
        Invalid("grid tile components") => crate::error(2, 118, c"Inconsistent grid components"),
        _ => Failure::from(err).into(),
    }
}

pub(crate) fn decode(
    h: &Handle,
    space: i32,
    chroma: i32,
    xy: Option<(u32, u32)>,
    options: &super::Settings,
) -> Result<Image, Error> {
    let data = h.decode_data_for_tile(xy)?;
    decode_data(h, &data, space, chroma, xy, options)
}

pub(crate) fn decode_data(
    h: &Handle,
    data: &[u8],
    space: i32,
    chroma: i32,
    xy: Option<(u32, u32)>,
    options: &super::Settings,
) -> Result<Image, Error> {
    if !h.info.coded {
        let mut grid = unc::GridReader::parse(data).map_err(grid_error)?;
        let (raw, missing, alpha_warning) = if let Some((x, y)) = xy {
            (grid.decode_tile(x, y).map_err(grid_error)?, 0, false)
        } else {
            let out = match grid.decode_with_diagnostics(!options.strict) {
                Ok(output) => output,
                Err(e) => {
                    // On a later conflict, retain the native layout of the
                    // first tile that did decode. Never publish partial pixels.
                    if let Some(layout) = grid.selected_layout() {
                        let mut notes = h.settings().notes();
                        let expected = notes
                            .unci_grids
                            .entry(h.info.id)
                            .or_insert_with(|| layout.clone());
                        expected.check_grid_tile(layout).map_err(grid_error)?;
                    }
                    return Err(grid_error(e));
                }
            };
            (out.image, out.missing.len(), out.alpha_without_opaque_value)
        };
        // Different calls may request the same RGB conversion. Compare the
        // native components instead, and only commit a successful decode.
        let layout = raw.layout.clone();
        let mut image = with_settings(raw, space, chroma, options)?;
        image
            .warnings
            .try_reserve(missing + usize::from(alpha_warning))
            .map_err(|_| crate::ALLOCATION)?;
        if missing != 0 {
            image.warnings.resize(
                missing,
                crate::warnings::Warning::new(2, 100, "Short uncompressed grid tile".into()),
            );
        }
        if alpha_warning {
            image.warnings.push(crate::warnings::Warning::new(
                4,
                3002,
                "The alpha plane of the grid has no defined opaque value".into(),
            ));
        }
        let mut notes = h.settings().notes();
        if let Some(expected) = notes.unci_grids.get(&h.info.id) {
            expected.check_grid_tile(&layout).map_err(grid_error)?;
        } else {
            notes.unci_grids.insert(h.info.id, layout);
        }
        return Ok(image);
    }
    let ignore_transformations = options.ignore_transformations;
    let id = h.info.id;
    let index = ImageIndex::parse(data).map_err(Failure::from)?;
    let item = index.resolve(id).map_err(Failure::from)?;
    let coded = item.uncompressed_raster();
    let props = index.associated_properties(id).map_err(Failure::from)?;
    let mut tile_capture = None;
    let raw = if let Some((x, y)) = xy {
        // The public tile lattice is oriented, but a clean aperture only
        // offsets it. Tile contents never include the parent crop.
        use heif_core::{GridTransform as Op, uncompressed::RasterTransform};
        let mut ops = Vec::new();
        if !ignore_transformations {
            for p in &props {
                match (&p.kind, p.payload) {
                    (b"irot", [r]) => ops.push(Op::Rotate(*r & 3)),
                    (b"imir", [m]) => ops.push(Op::Mirror(*m & 1)),
                    _ => {}
                }
            }
        }
        let grid = coded.uncompressed_tiling().map_err(Failure::from)?;
        let map = RasterTransform::new(grid, &ops).map_err(Failure::from)?;
        if x >= map.display_size().0 || y >= map.display_size().1 {
            return Err(BAD);
        }
        let (col, row) = map.original(x, y);
        let tile = coded
            .decode_uncompressed_tile(col as u32, row as u32)
            .map_err(grid_error)?;
        let local = RasterTransform::new((tile.width, tile.height), &ops).map_err(Failure::from)?;
        ops.insert(
            0,
            Op::Crop {
                left: col as u32 * tile.width,
                top: row as u32 * tile.height,
                width: tile.width,
                height: tile.height,
            },
        );
        let full = RasterTransform::new((item.width, item.height), &ops).map_err(Failure::from)?;
        tile_capture = Some(full);
        tile.into_display(local).map_err(Failure::from)?
    } else {
        let raw = coded.decode_uncompressed().map_err(grid_error)?;
        if item.has_transform && !ignore_transformations {
            let t = index.raster_transform(id).map_err(Failure::from)?;
            raw.into_display(t).map_err(Failure::from)?
        } else {
            raw
        }
    };
    let mut img = with_settings(raw, space, chroma, options)?;
    img.read_sensors(&props)?;
    if let Some(t) = tile_capture {
        crate::capture::attach(h, &mut img, true, Some(&index), &props);
        img.transform_capture(t);
    }
    Ok(img)
}

fn conversion(err: heif_core::ItemError) -> Error {
    match err {
        heif_core::ItemError::Unsupported(_) => Failure::Conversion.into(),
        _ => Failure::from(err).into(),
    }
}

pub(crate) fn with_settings(
    mut raw: unc::Image,
    space: i32,
    chroma: i32,
    o: &super::Settings,
) -> Result<Image, Error> {
    let (cs, _) = format(&raw.layout.components, raw.layout.sampling);
    if o.convert_hdr_to_8bit && raw.layout.component_depths(true).1 > 8 {
        if cs == 4 && matches!(space, 4 | 99) {
            return Err(Failure::Conversion.into());
        }
        if cs != 4 {
            raw = raw.to_sdr8().map_err(conversion)?;
        }
    }
    if let Some(bg) = o.background.filter(|_| {
        cs == 1
            && space == 1
            && chroma == 10
            && raw
                .layout
                .components
                .iter()
                .any(|c| c.kind == unc::kind::ALPHA)
    }) {
        let rgba = raw.to_rgba8().map_err(conversion)?;
        let w = raw.width as usize;
        let mut bytes = Vec::new();
        bytes
            .try_reserve_exact(rgba.len() / 4 * 3)
            .map_err(|_| crate::ALLOCATION)?;
        for (i, pixel) in rgba.chunks_exact(4).enumerate() {
            let a = u16::from(pixel[3]);
            let background = super::background::pixel(bg, i % w, i / w);
            for (v, b) in pixel.iter().zip(background) {
                bytes.push(((u16::from(*v) * a + (b >> 8) * (255 - a)) >> 8) as u8);
            }
        }
        return packed(&raw, chroma, 8, bytes);
    }
    from_raw(raw, space, chroma)
}

fn packed(raw: &unc::Image, chroma: i32, depth: u16, mut bytes: Vec<u8>) -> Result<Image, Error> {
    let unit = usize::from(depth.div_ceil(8));
    let alpha = chroma & 1 == 1;
    let count = raw.width as usize * raw.height as usize;
    if alpha && bytes.len() == count * 3 * unit {
        let opaque = ((1u32 << depth) - 1).to_le_bytes();
        let mut rgba = Vec::new();
        rgba.try_reserve_exact(count * 4 * unit)
            .map_err(|_| crate::ALLOCATION)?;
        for pixel in bytes.chunks_exact(3 * unit) {
            rgba.extend_from_slice(pixel);
            rgba.extend_from_slice(&opaque[..unit]);
        }
        bytes = rgba;
    }
    if matches!(chroma, 12 | 13) {
        for word in bytes.chunks_exact_mut(2) {
            word.swap(0, 1);
        }
    }
    Ok(Image::new(super::packed(
        chroma,
        Plane {
            channel: 10,
            width: raw.width,
            height: raw.height,
            bits: (if alpha { 32 } else { 24 }) * unit as i32,
            range: i32::from(depth),
            pixels: bytes,
        },
        false,
    ))?)
}

pub(crate) fn from_raw(mut raw: unc::Image, space: i32, chroma: i32) -> Result<Image, Error> {
    let (width, height) = (raw.width, raw.height);
    let (mut cs, mut ch) = format(&raw.layout.components, raw.layout.sampling);
    // The uncompressed YCbCr converter currently implements full-range
    // BT.601 only. Never silently reinterpret an explicit different profile.
    if cs == 0
        && space == 1
        && raw
            .color
            .is_some_and(|c| !c.full_range || !matches!(c.matrix, 2 | 5 | 6))
    {
        return Err(Failure::Conversion.into());
    }
    if space == 1 && matches!(chroma, 10..=15) {
        let (depth, bytes) = if cs == 4 {
            let depth = if chroma <= 11 {
                8
            } else {
                raw.layout.components[0].depth.max(10)
            };
            (depth, raw.demosaic_rgb(depth).map_err(conversion)?)
        } else if chroma <= 11 {
            let data = if cs == 1 && raw.planes.len() == 4 {
                let mut data = raw.to_rgba8().map_err(conversion)?;
                if chroma == 10 {
                    for i in 0..data.len() / 4 {
                        data.copy_within(i * 4..i * 4 + 3, i * 3);
                    }
                    data.truncate(data.len() / 4 * 3);
                }
                data
            } else {
                raw.to_rgb8_interleaved().map_err(conversion)?
            };
            (8, data)
        } else if cs == 0 {
            (16, raw.to_rgb16_le().map_err(conversion)?)
        } else {
            return Err(Failure::Conversion.into());
        };
        return packed(&raw, chroma, depth, bytes);
    }
    if space == 1 && chroma == 3 && cs == 0 {
        raw = raw.to_rgb16_bt601_full().map_err(conversion)?;
        (cs, ch) = (1, 3);
    }
    if ![cs, 99].contains(&space) || ![ch, 99].contains(&chroma) {
        return Err(Failure::Conversion.into());
    }
    let descriptions = raw.component_descriptions().map_err(Failure::from)?;
    let mut img = Image {
        width,
        height,
        colorspace: cs,
        chroma: ch,
        extra: Default::default(),
        camera: None,
        components: Default::default(),
        profiles: crate::profiles::Profiles {
            nclx: raw.color,
            ..Default::default()
        },
        _reservation: None,
        warnings: vec![],
        channels: Vec::with_capacity(raw.planes.len()),
        chroma_location: None,
        premultiplied: false,
    };
    if cs < 3
        && raw
            .layout
            .components
            .iter()
            .all(|c| c.format == SampleFormat::Unsigned && matches!(c.depth, 8 | 10 | 12 | 16))
    {
        let mut bytes = 0_u64;
        for (d, pixels) in descriptions.entries.iter().zip(raw.planes) {
            img.components.monochrome |= d.kind == 0;
            let sample = if d.depth > 8 { 2 } else { 1 };
            let (stride, size) = crate::limits::DISABLED.plane_layout(d.width, d.height, sample)?;
            bytes = bytes
                .checked_add(size)
                .filter(|&b| b <= 256 << 20)
                .ok_or(Failure::Limit)?;
            let mut dest = super::Channel::allocate(
                Plane {
                    channel: channel(d.kind),
                    width: d.width,
                    height: d.height,
                    bits: sample as i32 * 8,
                    range: d.depth.into(),
                    pixels: Vec::new(),
                },
                (
                    stride.try_into().map_err(|_| Failure::Limit)?,
                    size as usize,
                    None,
                ),
            )?;
            let row = d.width as usize * sample as usize;
            for (src, target) in pixels
                .chunks_exact(row)
                .zip(dest.plane.pixels[dest.offset..].chunks_exact_mut(stride as usize))
            {
                target[..row].copy_from_slice(src);
            }
            img.channels.push(dest);
        }
        return Ok(img);
    }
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
            v.uri = raw.layout.components[k].uri.clone();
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
    target_pointer_width = "64",
    any(target_arch = "x86_64", target_arch = "aarch64")
))]
#[test]
fn c_layout() {
    crate::layout::fields!("heif_unci_image_parameters", Parameters, version=>version,
        image_width=>w, image_height=>h, tile_width=>tw, tile_height=>th, compression=>compression);
}
