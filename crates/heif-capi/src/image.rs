// SPDX-License-Identifier: LGPL-3.0-or-later
//! The image owns every visible row. A plane pointer is stable until resize or release.
use super::{
    Error, Failure, NULL,
    context::Handle,
    decode::{self, Output, Plane},
    guarded,
    options::{Options, Settings},
};
mod area;
pub(crate) mod background;
pub(crate) mod components;
mod scale;
pub(crate) mod unci;
mod writable;
use std::{ffi::c_int, ptr};

const RGB: c_int = 1;
const INTERLEAVED: c_int = 10;
const RGB8: c_int = 10;
const RGBA8: c_int = 11;

struct Channel {
    plane: Plane,
    stride: i32,
    offset: usize,
    physical: (u32, u32),
    _reservation: Option<crate::limits::Reservation>,
}

impl TryFrom<Plane> for Channel {
    type Error = Failure;
    fn try_from(mut plane: Plane) -> Result<Self, Failure> {
        if !matches!(plane.bits, 8 | 16 | 24 | 32 | 48 | 64)
            || !matches!(plane.range, 8 | 10 | 12 | 16)
            || plane.width == 0
            || plane.height == 0
        {
            return Err(Failure::Invalid);
        }
        let stride = i32::try_from(plane.width)
            .ok()
            .and_then(|w| w.checked_mul(plane.bits / 8))
            .ok_or(Failure::Limit)?;
        let height = i32::try_from(plane.height).map_err(|_| Failure::Limit)?;
        let len = (stride as usize)
            .checked_mul(height as usize)
            .ok_or(Failure::Limit)?;
        if len != plane.pixels.len() {
            return Err(Failure::Invalid);
        }
        // Vec<u8> only guarantees byte alignment. Never cast its allocation to
        // Vec<u16> (different allocator layout). Shift only on odd addresses.
        let mut offset = 0;
        if plane.range > 8 {
            if stride % 2 != 0 {
                return Err(Failure::Invalid);
            }
            if !plane.pixels.as_ptr().cast::<u16>().is_aligned() {
                plane
                    .pixels
                    .try_reserve_exact(1)
                    .map_err(|_| Failure::Memory)?;
                if !plane.pixels.as_ptr().cast::<u16>().is_aligned() {
                    plane.pixels.push(0);
                    plane.pixels.copy_within(..len, 1);
                    offset = 1;
                }
            }
        }
        Ok(Self {
            physical: (plane.width, plane.height),
            plane,
            stride,
            offset,
            _reservation: None,
        })
    }
}

pub(super) struct Image {
    pub(crate) camera: Option<crate::capture::Camera>,
    pub(crate) components: components::Store,
    pub(crate) extra: crate::sequence::ImageExtra,
    pub(super) warnings: Vec<super::warnings::Warning>,
    pub(crate) profiles: super::profiles::Profiles,
    pub(crate) _reservation: Option<super::limits::Reservation>,
    pub(crate) colorspace: i32,
    pub(crate) chroma: i32,
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) chroma_location: Option<u8>,
    pub(crate) premultiplied: bool,
    channels: Vec<Channel>,
}

// Visible rows start at byte 0. The slice can include trailing edge padding.
pub(crate) type PlaneView<'a> = (&'a [u8], usize, i32, u32, u32);

impl Image {
    pub(crate) fn plane(&self, channel: i32) -> Option<PlaneView<'_>> {
        let Some(c) = self.find(channel) else {
            // heif_image_add_component can allocate a channel-backed plane,
            // notably the filter array used by the upstream Bayer generator.
            let e = self.components.extra.iter().find(|e| e.is_plane(channel))?;
            return Some((
                e.bytes(),
                e.stride,
                e.info.bits,
                e.info.width,
                e.info.height,
            ));
        };
        let p = &c.plane;
        Some((
            &p.pixels[c.offset..],
            c.stride as usize,
            p.range,
            p.width,
            p.height,
        ))
    }

    pub(crate) fn new(output: Output) -> Result<Self, Failure> {
        if output.planes.is_empty() {
            return Err(Failure::Decode);
        }
        Ok(Self {
            camera: None,
            components: Default::default(),
            extra: Default::default(),
            warnings: Vec::new(),
            profiles: super::profiles::Profiles {
                nclx: output.nclx,
                ..Default::default()
            },
            _reservation: None,
            colorspace: output.colorspace,
            chroma: output.chroma,
            width: output.planes[0].width,
            height: output.planes[0].height,
            chroma_location: None,
            channels: output
                .planes
                .into_iter()
                .map(Channel::try_from)
                .collect::<Result<_, _>>()?,
            premultiplied: output.premultiplied,
        })
    }
    /// Compressed encoders consume one visual plane set. Custom data with
    /// no colour meaning may accompany it. Check every storage entry here,
    /// since a lookup by channel alone cannot detect duplicate components.
    pub(crate) fn check_encoding_layout(&self) -> Result<(), Error> {
        let required: &[i32] = match (self.colorspace, self.chroma) {
            (0, 1..=3) => &[0, 1, 2],
            (RGB, 3) => &[3, 4, 5],
            (RGB, 10..=15) => &[INTERLEAVED],
            (0 | 2, 0) => &[0],
            _ => return Err(Failure::Conversion.into()),
        };
        let invalid = crate::error(5, 2006, c"Invalid plane layout for this image format");
        let mut seen = [false; 11];
        let channels = self.channels.iter().map(|c| c.plane.channel);
        let extra = self.components.extra.iter().map(|c| c.info.channel);
        for channel in channels.chain(extra).filter(|&c| c != 65535) {
            let alpha = channel == 6 && self.chroma < 10;
            if (!alpha && !required.contains(&channel)) || seen[channel as usize] {
                return Err(invalid);
            }
            seen[channel as usize] = true;
            let (_, _, _, w, h) = self.plane(channel).ok_or(invalid)?;
            if (w, h) != writable::subsampled(self.chroma, channel, self.width, self.height) {
                return Err(invalid);
            }
        }
        if required.iter().any(|&ch| !seen[ch as usize]) {
            return Err(invalid);
        }
        Ok(())
    }

    fn find(&self, channel: c_int) -> Option<&Channel> {
        self.channels.iter().find(|c| c.plane.channel == channel)
    }
}

fn packed(chroma: i32, plane: Plane, premultiplied: bool) -> Output {
    Output {
        nclx: None,
        colorspace: RGB,
        chroma,
        planes: vec![plane],
        premultiplied,
    }
}

fn decode_image(
    data: &[u8],
    h: &Handle,
    colorspace: i32,
    chroma: i32,
    o: &Settings,
) -> Result<Output, Failure> {
    let threads = h.threads(o.codec_threads);
    if let Some(bg) = background::requested(o, colorspace, chroma)? {
        return background::background(data, h, o, threads, chroma, bg);
    }
    // Coded items go through the plane visitor to inspect the original
    // colour signal before colr overrides it. Keep direct Grid rendering.
    if !h.info.coded
        && h.info.primary
        && colorspace == RGB
        && matches!(chroma, RGB8 | RGBA8)
        && !o.ignore_transformations
        && !o.only_preferred
        && !o.strict
        && !o.autocorrect
        && !o.has_callbacks()
        && o.profile.is_none()
        && !o.passthrough
    {
        let alpha = chroma == RGBA8;
        let pixels = decode::rgb(data, &h.info, alpha, threads)?;
        return Ok(packed(
            chroma,
            Plane {
                channel: INTERLEAVED,
                width: h.info.width,
                height: h.info.height,
                bits: if alpha { 32 } else { 24 },
                range: 8,
                pixels,
            },
            h.info.premultiplied,
        ));
    }
    decode::planes(data, &h.info, colorspace, chroma, o, threads)
}

#[unsafe(no_mangle)]
pub(crate) unsafe extern "C" fn heif_decode_image(
    handle: *const Handle,
    out: *mut *mut Image,
    colorspace: c_int,
    chroma: c_int,
    options: *const Options,
) -> Error {
    guarded(|| {
        if out.is_null() {
            return Err(NULL);
        }
        // SAFETY: caller owns the writable result slot.
        unsafe { out.write(ptr::null_mut()) };
        // SAFETY: the caller retains the handle and its input through this call.
        let h = unsafe { handle.as_ref() }.ok_or(NULL)?;
        if h.info.invalid_derivation {
            return Err(Failure::Invalid.into());
        }
        if !h.info.unci {
            h.require_decoder()?;
        }
        // SAFETY: the input options and its strings remain valid during plugin selection.
        let plugin = unsafe { crate::plugins::select(h, options) };
        // SAFETY: the declared options prefix and any callback payloads are
        // live for this synchronous decode. No borrowed pointer is retained.
        let mut o = unsafe {
            Settings::read(
                options,
                h.info.decoder(),
                h.info.alpha,
                h.decoder_bound() || plugin.is_some(),
            )
        }?;
        o.grid_threads = h.grid_threads();
        o.budget = Some(h.limits().clone());
        h.limits().check_area(&h.info)?;
        let data = h.decode_data()?;
        let reservation = h.limits().reserve_decode(&h.info, chroma, &data)?;
        let mut img = if let Some(p) = plugin {
            p.decode(h, &o, colorspace, chroma)?
        } else if h.info.mask {
            if !matches!(colorspace, 2 | 99) || !matches!(chroma, 0 | 99) {
                return Err(crate::UNSUPPORTED);
            }
            let index = heif_core::ImageIndex::parse(&data).map_err(Failure::from)?;
            let plane = |id, channel| -> Result<Plane, Failure> {
                let mask = index
                    .mask_plane(id, o.ignore_transformations)
                    .map_err(|e| match e {
                        heif_core::ItemError::Invalid("identity mask dimensions") => {
                            Failure::ImageSize
                        }
                        _ => Failure::from(e),
                    })?;
                Ok(Plane {
                    channel,
                    width: mask.width,
                    height: mask.height,
                    bits: mask.bits.into(),
                    range: mask.bits.into(),
                    pixels: mask.bytes,
                })
            };
            let mut planes = vec![plane(h.info.id, 0)?];
            if let Some(id) = index.alpha_image_id(h.info.id).map_err(Failure::from)? {
                let alpha = plane(id, 6)?;
                if alpha.width != planes[0].width || alpha.height != planes[0].height {
                    return Err(Failure::ImageSize.into());
                }
                planes.push(alpha);
            }
            Image::new(Output {
                nclx: None,
                colorspace: 2,
                chroma: 0,
                premultiplied: false,
                planes,
            })?
        } else if h.info.unci {
            unci::decode(h, colorspace, chroma, None, &o)?
        } else {
            let decoded = decode_image(&data, h, colorspace, chroma, &o)
                .map_err(|e| h.limits().snapshot().decode_failure(e, &h.info, &data))?;
            Image::new(decoded)?
        };
        img._reservation = Some(reservation.into_image());
        img.warnings.extend(super::warnings::collect(h, &o)?);
        img.set_profiles(h)?;
        crate::capture::attach(h, &mut img, o.ignore_transformations)?;
        crate::annotations::attach(h, &mut img);
        h.bind_decoder();
        // SAFETY: publish one independent, fully initialized image on success.
        unsafe { out.write(Box::into_raw(Box::new(img))) };
        Ok(())
    })
}

#[unsafe(no_mangle)]
unsafe extern "C" fn heif_image_release(image: *const Image) {
    if !image.is_null() {
        // SAFETY: each successful create or decode transfers exactly one box.
        drop(unsafe { Box::from_raw(image.cast_mut()) });
    }
}

macro_rules! property {
    ($name:ident,$arg:ident,$expr:expr) => {
        #[unsafe(no_mangle)]
        unsafe extern "C" fn $name(image: *const Image) -> c_int {
            // SAFETY: a non-null image is live through this query.
            unsafe { image.as_ref() }.map_or(-1, |$arg| $expr)
        }
    };
}
fn dimension(size: u32) -> i32 {
    i32::try_from(size).ok().filter(|n| *n > 0).unwrap_or(-1)
}
property!(heif_image_get_primary_width, i, dimension(i.width));
property!(heif_image_get_primary_height, i, dimension(i.height));
property!(heif_image_get_chroma_format, i, i.chroma);
property!(heif_image_get_colorspace, i, i.colorspace);
#[unsafe(no_mangle)]
extern "C" fn heif_image_is_premultiplied_alpha(image: Option<&Image>) -> c_int {
    i32::from(image.is_some_and(|i| i.premultiplied))
}

#[unsafe(no_mangle)]
unsafe extern "C" fn heif_image_has_channel(image: *const Image, channel: c_int) -> c_int {
    // SAFETY: caller retains the image for this query.
    i32::from(unsafe { image.as_ref() }.is_some_and(|i| i.plane(channel).is_some()))
}

macro_rules! channel {
    ($name:ident,$field:ident,$extra:expr) => {
        #[unsafe(no_mangle)]
        unsafe extern "C" fn $name(image: *const Image, channel: c_int) -> c_int {
            // SAFETY: a non-null image is live through this query.
            unsafe { image.as_ref() }
                .and_then(|i| {
                    i.find(channel).map(|c| c.plane.$field as i32).or_else(|| {
                        i.components
                            .extra
                            .iter()
                            .find(|e| e.is_plane(channel))
                            .map(|e| ($extra)(e.info))
                    })
                })
                .unwrap_or(-1)
        }
    };
}
channel!(heif_image_get_width, width, |i: components::Info| i.width
    as i32);
channel!(
    heif_image_get_height,
    height,
    |i: components::Info| i.height as i32
);
channel!(
    heif_image_get_bits_per_pixel,
    bits,
    |i: components::Info| (i.bits as u32).div_ceil(8).next_power_of_two() as i32 * 8
);
channel!(
    heif_image_get_bits_per_pixel_range,
    range,
    |i: components::Info| i.bits
);

#[unsafe(no_mangle)]
unsafe extern "C" fn heif_image_get_plane_readonly(
    image: *const Image,
    channel: c_int,
    stride: *mut c_int,
) -> *const u8 {
    if stride.is_null() {
        return ptr::null();
    }
    // SAFETY: caller retains image and supplies separate writable stride storage.
    let Some((bytes, step, ..)) = unsafe { image.as_ref() }.and_then(|i| i.plane(channel)) else {
        // SAFETY: stride is non-null and points to a caller-owned int.
        unsafe { stride.write(0) };
        return ptr::null();
    };
    // SAFETY: initialized channel stride always fits in an int.
    unsafe { stride.write(step as i32) };
    bytes.as_ptr()
}

#[unsafe(no_mangle)]
unsafe extern "C" fn heif_image_get_plane_readonly2(
    image: *const Image,
    channel: c_int,
    stride: *mut usize,
) -> *const u8 {
    if stride.is_null() {
        return ptr::null();
    }
    let mut n = 0;
    // SAFETY: same image contract. n has the type expected by the legacy API.
    let p = unsafe { heif_image_get_plane_readonly(image, channel, &mut n) };
    // SAFETY: caller provides writable size_t storage.
    unsafe { stride.write(n as usize) };
    p
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(channel: i32, width: u32, height: u32, value: u16) -> Plane {
        Plane {
            channel,
            width,
            height,
            bits: 16,
            range: 10,
            pixels: value.to_ne_bytes().repeat(width as usize * height as usize),
        }
    }

    #[test]
    fn odd_planar_rows_use_channel_geometry_and_byte_strides() {
        let image = Image::new(Output {
            nclx: None,
            colorspace: 0,
            chroma: 1,
            premultiplied: true,
            planes: vec![
                words(0, 5, 3, 1005),
                words(1, 3, 2, 501),
                words(2, 3, 2, 42),
                words(6, 5, 3, 700),
            ],
        })
        .unwrap();
        let mut stride = 0;
        let mut size = 0;
        // SAFETY: image and output slots stay live, reads use the last visible
        // sample on the final row within each independently sized allocation.
        unsafe {
            assert_eq!(heif_image_get_primary_width(&image), 5);
            assert_eq!(heif_image_get_primary_height(&image), 3);
            for (ch, w, h, value) in [
                (0, 5, 3, 1005),
                (1, 3, 2, 501),
                (2, 3, 2, 42),
                (6, 5, 3, 700),
            ] {
                assert_eq!(heif_image_get_width(&image, ch), w);
                assert_eq!(heif_image_get_height(&image, ch), h);
                assert_eq!(heif_image_get_bits_per_pixel_range(&image, ch), 10);
                assert_eq!(heif_image_get_bits_per_pixel(&image, ch), 16);
                let p = heif_image_get_plane_readonly(&image, ch, &mut stride);
                assert_eq!(p, heif_image_get_plane_readonly2(&image, ch, &mut size));
                assert_eq!(stride, 2 * w);
                assert_eq!(size, stride as usize);
                assert!(p.cast::<u16>().is_aligned());
                assert_eq!(*p.cast::<u16>().add((w * h - 1) as usize), value);
            }
            for ch in [-1, 3, 4, 5, 10, i32::MAX] {
                assert_eq!(heif_image_has_channel(&image, ch), 0);
                assert!(heif_image_get_plane_readonly(&image, ch, &mut stride).is_null());
                assert_eq!(stride, 0);
                assert_eq!(heif_image_get_bits_per_pixel(&image, ch), -1);
            }
        }
    }

    #[test]
    fn validates_plane_lengths_and_byte_stride_before_publication() {
        let mut short = words(0, 2, 2, 0);
        short.pixels.pop();
        assert!(matches!(Channel::try_from(short), Err(Failure::Invalid)));
        let mut wide = words(10, 1, 1, 0);
        wide.width = 1 << 30;
        wide.bits = 64;
        assert!(matches!(Channel::try_from(wide), Err(Failure::Limit)));
    }
}
