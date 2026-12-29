// SPDX-License-Identifier: LGPL-3.0-or-later
//! Preserve ten-bit gain samples through grid assembly, ordered transforms
//! and RGB conversion, up to the log-gain lookup.
use super::{Invalid, Rendition, Result, Target, Unsupported, grid, index};
use crate::{DerivedDecoder, PlaneView, WideFormat, grid::chroma::Native, with_coded};
use heif_core::{PrimaryImage, PrimaryItem};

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

/// Decode a coded, gridded or identity-derived ISO gain image with three
/// parameter sets and 10-bit samples. Returns the display-sized texture
/// before interpolation. The caller may supply a budget of 1 to 64 threads.
pub fn decode_iso_gain_map_rgb10_with_threads(data: &[u8], threads: u32) -> Result<Rgb10GainMap> {
    decode(Rendition::resolve(&index(data, threads)?)?, threads)
}

// The first leaf's configuration is only a dispatch hint. The decoder
// cross-checks the configuration and depth of every tile it consumes.
fn ten_bit(i: &PrimaryItem<'_>) -> bool {
    match &i.kind {
        b"av01" => i
            .av1_config
            .is_some_and(|v| v.get(2).is_some_and(|b| b & 0x60 == 0x40)),
        b"hvc1" => i
            .hevc_config
            .is_some_and(|v| v.get(17).is_some_and(|b| b & 7 == 2)),
        _ => false,
    }
}

pub(super) fn matches(item: &Rendition<'_>) -> bool {
    item.metadata().channels == 3
        && match item {
            Rendition::Graph(map) => map.image.nodes().first().is_some_and(|n| ten_bit(&n.item)),
            Rendition::Direct(map) => match &map.image {
                PrimaryImage::Coded(i) => ten_bit(i),
                PrimaryImage::Grid(g) => g.tiles.first().is_some_and(ten_bit),
            },
        }
}

pub(super) fn decode(texture: Rendition<'_>, threads: u32) -> Result<Rgb10GainMap> {
    if !matches(&texture) {
        return Err(Unsupported("expected RGB10 gain map"));
    }
    let headroom = texture.metadata().alternate_hdr_headroom.exp2() as f32;
    let target = Target::Wide(WideFormat::RgbLe);
    let packed = |pixels: heif_pixels::Output| {
        if pixels.format.bit_depth() != 10 {
            return Err(Invalid("RGB10 gain map depth"));
        }
        Ok(Rgb10GainMap {
            width: pixels.width,
            height: pixels.height,
            rgb10_le: pixels.bytes,
            headroom,
        })
    };
    let map = match texture {
        Rendition::Direct(map) => map,
        Rendition::Graph(map) => {
            let planes = DerivedDecoder::from_graph(map.image, true)?.run(threads, None)?;
            return packed(grid::planar::render(planes, target)?);
        }
    };
    let item = match map.image {
        PrimaryImage::Coded(item) => item,
        PrimaryImage::Grid(g) => {
            if g.has_auxiliary {
                return Err(Unsupported("gain map layout"));
            }
            return packed(grid::render(g, threads, None, target)?);
        }
    };
    if item.has_auxiliary {
        return Err(Unsupported("gain map layout"));
    }
    let render = |view: PlaneView<'_>| {
        if view.format().bit_depth() != 10 {
            return Err(Invalid("RGB10 gain map depth"));
        }
        let wide = if cfg!(heif_av1) {
            view.to_avif_wide_rgb(WideFormat::RgbLe)?
        } else {
            view.to_wide_rgb(WideFormat::RgbLe)?
        };
        Ok(Rgb10GainMap {
            width: wide.width,
            height: wide.height,
            rgb10_le: wide.bytes,
            headroom,
        })
    };
    if item.has_transform {
        let image = crate::transform::decode_ordered(
            item,
            &map.orientation,
            map.crop_index,
            threads,
            None,
        )?;
        return render(Native::new(image).view());
    }
    with_coded(item, threads, None, |pic| render(pic.view()))?
}
