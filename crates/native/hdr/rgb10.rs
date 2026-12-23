// SPDX-License-Identifier: LGPL-3.0-or-later
//! Full-resolution AVIF gain textures. Preserve every code through the
//! RGB conversion and orientation, up to the log-gain lookup.
use super::{Invalid, Result, Transform, Unsupported, index, iso_item};
use crate::{WideFormat, with_coded};
use heif_core::{IsoGainMap, PrimaryImage};

/// Display-oriented RGB gain samples packed in little-endian words.
/// Each value is an unsigned 10-bit code in the range 0 through 1023.
/// No display transfer function is applied to these data samples.
#[derive(Debug)]
pub struct Rgb10GainMap {
    pub width: u32,
    pub height: u32,
    pub rgb10_le: Vec<u8>,
    /// Alternate HDR headroom relative to SDR reference white.
    pub headroom: f32,
}

/// Decode a single coded AV1 gain image with three ISO parameter sets
/// and 10-bit samples. The caller may supply a budget of 1 to 64 threads.
pub fn decode_iso_gain_map_rgb10_with_threads(data: &[u8], threads: u32) -> Result<Rgb10GainMap> {
    decode(iso_item(&index(data, threads)?)?, threads)
}

/// This is only a dispatch hint. The decoder checks the entire av1C
/// record, pixi and bitstream before reading any pixels.
pub(super) fn matches(map: &IsoGainMap<'_>) -> bool {
    map.metadata.channels == 3
        && matches!(&map.image, PrimaryImage::Coded(i) if &i.kind == b"av01"
            && i.av1_config.is_some_and(|v| v.get(2).is_some_and(|b| b & 0x60 == 0x40)))
}

pub(super) fn decode(map: IsoGainMap<'_>, threads: u32) -> Result<Rgb10GainMap> {
    if !matches(&map) {
        return Err(Unsupported("expected coded RGB10 gain map"));
    }
    let PrimaryImage::Coded(mut item) = map.image else {
        return Err(Unsupported("RGB10 gain map grid"));
    };
    if item.clean_aperture.is_some() || item.has_auxiliary {
        return Err(Unsupported("gain map layout"));
    }
    item.has_orientation = false;
    item.has_transform = false;
    let plane = with_coded(item, threads, None, |pic| {
        let view = pic.view();
        if view.format().bit_depth() != 10 {
            return Err(Invalid("RGB10 gain map depth"));
        }
        let wide = view.to_wide_rgb(WideFormat::RgbLe)?;
        Ok(heif_pixels::Output {
            width: wide.width,
            height: wide.height,
            bytes: wide.bytes,
            color: wide.source_color,
            format: view.format(),
        })
    })??;
    let layout = Transform::new(&map.orientation);
    let (width, height) = layout.axes(plane.width as usize, plane.height as usize);
    let rgb10_le = if map.orientation.is_empty() {
        plane.bytes
    } else {
        let mut dst = heif_pixels::reserve_pixels(plane.bytes.len())?;
        dst.resize(plane.bytes.len(), 0);
        layout.blit::<6>(&mut dst, width * 6, 0, 0, &plane);
        dst
    };
    Ok(Rgb10GainMap {
        width: width as u32,
        height: height as u32,
        rgb10_le,
        headroom: map.metadata.alternate_hdr_headroom.exp2() as f32,
    })
}
