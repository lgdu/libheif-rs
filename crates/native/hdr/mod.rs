// SPDX-License-Identifier: LGPL-3.0-or-later
//! Apple and ISO 21496-1 gain maps share oriented tile decode and
//! interpolation. Their metadata sources and gain equations are distinct.
use crate::{
    DecodeError::{self, Container, Invalid, Unsupported},
    Format, check_brand,
    grid::{self, Luma, Target},
    with_coded,
};
use heif_core::{ImageIndex, IsoGainMapMetadata, Orientation, PrimaryImage, VividLayout};

// An AVIF gain image can be larger than the base rendition.
pub(crate) const MAX_RGB_GAIN_RATIO: usize = if cfg!(heif_av1) { 2 } else { 1 };
mod applied;
#[cfg(target_arch = "x86_64")]
mod avx2;
mod display;
mod texture;
use texture::Rendition;
mod icc;
pub(crate) mod overlay;
use display::Display;
pub use display::{HdrPrimaries, IsoHdrOptions};
use icc::srgb_curves;
pub use icc::{IccLut, base_transfer, decode_icc_bt2020_with_threads};
#[cfg(not(heif_av1))]
pub mod huawei;
#[cfg(target_arch = "aarch64")]
mod neon;
#[cfg(not(heif_av1))]
#[cfg(feature = "oppo")]
pub mod oppo;
mod output;
mod scalar;
pub use output::{HdrTransfer, SdrToneMap};
mod alpha;
#[cfg(all(test, feature = "encode", not(heif_av1)))]
mod apple_graphs;
#[cfg(heif_av1)]
mod libavif;
#[cfg(all(test, feature = "encode"))]
mod transformed;
#[cfg(heif_av1)]
pub(crate) use libavif::full_alpha;
#[cfg(heif_av1)]
pub use libavif::{
    AvifTileTransforms, decode_iso_hdr_rgba_libavif, decode_iso_hdr_rgba_libavif_with_tiles,
};
mod precise;
mod rgb;
#[cfg(heif_av1)]
mod rgb10;
pub use alpha::{
    HdrRgbaImage, decode_iso_hdr_rgba, decode_iso_hdr_rgba_with_options,
    decode_iso_hdr_rgba_with_threads,
};
#[cfg(not(heif_av1))]
pub use alpha::{decode_hdr_rgba, decode_hdr_rgba_with_threads};
pub use rgb::{RgbGainMap, decode_iso_gain_map_rgb, decode_iso_gain_map_rgb_with_threads};
#[cfg(heif_av1)]
pub use rgb10::{Rgb10GainMap, decode_iso_gain_map_rgb10_with_threads};

type Result<T> = std::result::Result<T, DecodeError>;

/// Native Y8 samples after applying the auxiliary's own aperture and orientation.
/// `headroom` is a linear luminance ratio, not a number of stops.
#[derive(Debug)]
pub struct GainMap {
    pub width: u32,
    pub height: u32,
    pub headroom: Option<f32>,
    pub samples: Vec<u8>,
}

/// Display-oriented HDR in the original base primaries unless an explicit
/// output colour space was requested. Each packed
/// little-endian RGB16 sample represents `sample * headroom / 65535` in
/// linear light. Reference SDR white is 1.0. No display tone mapping.
#[derive(Debug)]
pub struct HdrImage {
    pub width: u32,
    pub height: u32,
    pub headroom: f32,
    pub rgb16_le: Vec<u8>,
}

/// Decode only the Apple HDR auxiliary associated with the primary image.
#[cfg(not(heif_av1))]
pub fn decode_gain_map(data: &[u8]) -> Result<GainMap> {
    decode_gain_map_with_threads(data, 1)
}

/// Like [`decode_gain_map`] with a 1–64 worker budget for grid tiles.
/// A single coded map uses one codec context.
#[cfg(not(heif_av1))]
pub fn decode_gain_map_with_threads(data: &[u8], threads: u32) -> Result<GainMap> {
    gain(&index(data, threads)?, threads)
}

fn index(data: &[u8], threads: u32) -> Result<ImageIndex<'_>> {
    if !(1..=64).contains(&threads) {
        return Err(Invalid("thread count"));
    }
    check_brand(data)?;
    ImageIndex::parse(data).map_err(Container)
}

#[cfg(not(heif_av1))]
fn gain(index: &ImageIndex<'_>, threads: u32) -> Result<GainMap> {
    if index
        .auxiliary_images(index.primary_id())
        .any(|id| index.is_nested_derived(id))
    {
        if let Some(map) = index.derived_apple_gain_map().map_err(Container)? {
            let image = crate::DerivedDecoder::from_graph(map.image, true)?.run(threads, None)?;
            let out = grid::planar::render(image, Target::Gain(Luma::Mono))?;
            return Ok(GainMap {
                width: out.width,
                height: out.height,
                headroom: map.headroom,
                samples: out.bytes,
            });
        }
    }
    let map = index
        .apple_gain_map()
        .map_err(Container)?
        .ok_or(Unsupported("missing Apple HDR gain map"))?;
    render_gain(
        map.image,
        &map.orientation,
        map.crop_index,
        map.headroom,
        threads,
        Luma::Mono,
    )
}

fn render_gain(
    image: PrimaryImage<'_>,
    orientation: &[Orientation],
    crop_index: usize,
    headroom: Option<f32>,
    threads: u32,
    luma: Luma,
) -> Result<GainMap> {
    let image = gain_pixels::<1>(image, orientation, crop_index, threads, luma)?;
    Ok(GainMap {
        width: image.width,
        height: image.height,
        headroom,
        samples: image.bytes,
    })
}

// N is the output channel count. Both formats orient the gain
// raster independently from the base before sampling in display space.
fn gain_pixels<const N: usize>(
    image: PrimaryImage<'_>,
    orientation: &[Orientation],
    crop_index: usize,
    threads: u32,
    luma: Luma,
) -> Result<heif_pixels::Output> {
    let target = if N == 1 {
        Target::Gain(luma)
    } else {
        Target::RgbGain
    };
    match image {
        PrimaryImage::Grid(grid) => grid::render(grid, threads, None, target),
        PrimaryImage::Coded(item) => {
            #[cfg(not(heif_av1))]
            if N == 1
                && matches!(luma, Luma::Vivid(VividLayout::MetadataOnly))
                && !item.has_orientation
                && !item.has_auxiliary
                && item.clean_aperture.is_none()
                && item.pixel_depths == Some(&[8, 8, 8])
            {
                return huawei::luma_image(item);
            }
            if item.has_auxiliary || item.pixel_depths.is_some_and(|d| N == 1 && d != [8]) {
                return Err(Unsupported("gain map layout"));
            }
            // A crop or a quarter turn may change chroma phase. Operate on
            // native planes before converting a three-channel map to RGB.
            if item.has_transform {
                let image =
                    crate::transform::decode_ordered(item, orientation, crop_index, 1, None)?;
                return grid::planar::render(image, target);
            }
            with_coded(item, 1, None, |picture| {
                if picture.view().format().bit_depth() != 8 {
                    return Err(Unsupported("gain map depth"));
                }
                if N == 1 && picture.view().format() != Format::I400 {
                    return Err(Unsupported("gain map must be monochrome 8-bit"));
                }
                picture.render(N == 1)
            })?
        }
    }
}

/// Apply the Apple gain map at full file headroom, in the base primaries.
/// Supports an opaque HEVC base, grid or identity with 8-bit sRGB transfer (including
/// Display P3) and a half-width, half-height Apple Y8 auxiliary with
/// explicit XMP headroom. ISO-only maps are not interpreted as Apple maps.
#[cfg(not(heif_av1))]
pub fn decode_hdr(data: &[u8]) -> Result<HdrImage> {
    decode_hdr_with_threads(data, 1)
}

/// Like [`decode_hdr`] with a 1–64 thread budget. The two grids are
/// decoded in sequence. SDR strips are composed into the final buffer,
/// so a second full-size RGB image is not retained. Cropping, child transforms
/// and orientation requiring chroma upsampling use a planar canvas.
#[cfg(not(heif_av1))]
pub fn decode_hdr_with_threads(data: &[u8], threads: u32) -> Result<HdrImage> {
    let index = index(data, threads)?;
    if index
        .alpha_image_id(index.primary_id())
        .map_err(Container)?
        .is_some()
    {
        return Err(Unsupported("auxiliary alpha image"));
    }
    let base = if let Some(nested) = crate::alpha_grid::Nested::decode(&index, None, threads, None)?
    {
        Base::planar(nested.color, nested.icc_profile, threads)
    } else {
        Base::new(crate::iso_base(&index)?, threads)
    };
    render_apple(&index, base)
}

#[cfg(not(heif_av1))]
fn render_apple(index: &ImageIndex<'_>, base: Base<'_>) -> Result<HdrImage> {
    let map = gain(index, base.threads)?;
    let headroom = map
        .headroom
        .ok_or(Unsupported("missing Apple HDR headroom"))?;
    let compositor = Compositor::new(&map, headroom);
    base.srgb(headroom, &compositor)
}

/// Decode the Y8 input selected by the primary image's ISO
/// 21496-1 `tmap`. Reads neither Apple auxiliary labels nor Apple XMP.
/// HEIC additionally supports Samsung HDR auxiliary grids with one
/// parameter set, reading only the Y plane of 8-bit 4:2:0. HEIC HDR Vivid
/// profiles use full-range matrix 5 (matching extension) or 6 (metadata
/// only) and check every visible chroma sample.
/// For the original parameters use [`ImageIndex::iso_gain_map`].
pub fn decode_iso_gain_map(data: &[u8]) -> Result<GainMap> {
    decode_iso_gain_map_with_threads(data, 1)
}

/// As [`decode_iso_gain_map`] with a grid worker budget of 1–64.
/// The returned headroom is the alternate rendition's linear ratio.
pub fn decode_iso_gain_map_with_threads(data: &[u8], threads: u32) -> Result<GainMap> {
    let index = index(data, threads)?;
    Rendition::resolve(&index)?
        .mono(&index, threads)
        .map(|(map, _)| map)
}

fn iso_item<'a>(index: &ImageIndex<'a>) -> Result<heif_core::IsoGainMap<'a>> {
    let item = index
        .iso_gain_map()
        .map_err(Container)?
        .ok_or(Unsupported("missing ISO tmap"))?;
    let m = item.metadata;
    if m.alternate_hdr_headroom > 7.0 {
        return Err(Unsupported("ISO alternate headroom"));
    }
    Ok(item)
}

fn iso_gain(
    index: &ImageIndex<'_>,
    item: heif_core::IsoGainMap<'_>,
    threads: u32,
) -> Result<(GainMap, Luma)> {
    let m = item.metadata;
    let headroom = m.alternate_hdr_headroom.exp2() as f32;
    // Some Samsung encoders store a scalar gain in the Y plane of
    // an I420 grid. A single metadata set alone does not imply that
    // chroma can be ignored on an arbitrary colour gain map.
    let samsung_luma = !cfg!(heif_av1)
        && m.channels == 1
        && index
            .auxiliary_images(index.primary_id())
            .any(|id| id == item.id)
        && index.auxiliary_type(item.id).ok() == Some(b"urn:com:samsung:photo:2024:aux:hdrgainmap");
    let color = match &item.image {
        PrimaryImage::Grid(g) => g.color,
        PrimaryImage::Coded(i) => i.color,
    };
    let luma = if samsung_luma {
        Luma::Samsung
    } else if !cfg!(heif_av1)
        && m.channels == 1
        && color.is_some_and(|c| {
            c.full_range && c.primaries == 2 && c.transfer == 2 && matches!(c.matrix, 5 | 6)
        })
    {
        match (
            index.vivid_layout().map_err(Container)?,
            color.map(|c| c.matrix),
        ) {
            (Some(VividLayout::MatchingCurve), Some(5))
                if matches!(item.image, PrimaryImage::Grid(_)) =>
            {
                Luma::Vivid(VividLayout::MatchingCurve)
            }
            (Some(VividLayout::MetadataOnly), Some(6))
                if m.gain_map_min[0] == 0.
                    && m.gain_map_max[0] == 2.
                    && m.gamma[0] == 1.
                    && m.base_offset[0] == 0.
                    && m.alternate_offset[0] == 0. =>
            {
                Luma::Vivid(VividLayout::MetadataOnly)
            }
            _ => Luma::Mono,
        }
    } else {
        Luma::Mono
    };
    Ok((
        render_gain(
            item.image,
            &item.orientation,
            item.crop_index,
            Some(headroom),
            threads,
            luma,
        )?,
        luma,
    ))
}

/// Reconstruct linear RGB16 at the full alternate headroom of a version-0
/// ISO 21496-1 tone map. Supports 8-bit sRGB grids and coded bases,
/// reverse mapping from 8/10-bit PQ and 10-bit BT.2020 HLG. PQ and HLG
/// use 203 cd/m² reference white. HLG uses a 1000 cd/m² reference display.
/// AVIF also supports 10-bit sRGB-transfer bases and full-resolution
/// 10-bit coded colour gain maps with three parameter sets.
/// Three-parameter 8-bit HEIC maps support proportional scaling from 1:4
/// through 1:1. AVIF accepts independent horizontal and vertical scales
/// from 1:8 through 2:1. One parameter set uses Y8. Three sets on an 8-bit map use RGB8, repeating Y for a monochrome map.
/// The output stays in the base primaries.
/// Coded and grid apertures and child transforms are resolved before sampling the
/// gain in display coordinates. These layouts and orientations requiring
/// chroma upsampling use a planar canvas. Scalar gain grids with an aperture
/// or child transform must be 8-bit monochrome.
/// This explicit entry point never substitutes an Apple HDR map.
pub fn decode_iso_hdr(data: &[u8]) -> Result<HdrImage> {
    decode_iso_hdr_with_threads(data, 1)
}

/// As [`decode_iso_hdr`] with a 1–64 worker budget. Distinct headrooms
/// must be in [0, 7] stops and log2 gains in [-32, 32]. Each channel
/// saturates to the linear RGB16 output range after applying both offsets.
pub fn decode_iso_hdr_with_threads(data: &[u8], threads: u32) -> Result<HdrImage> {
    decode_iso_hdr_with_options(
        data,
        IsoHdrOptions {
            threads,
            ..Default::default()
        },
    )
}

/// Render an ISO gain map to linear RGB16 for a display budget. Gain
/// applies in base or explicitly signalled alternate primaries. Conversion
/// to the requested D65 output precedes clipping. The display budget is
/// clamped to the interval between the base and alternate headrooms.
/// The returned [`HdrImage::headroom`] is a ratio, not a stop count.
pub fn decode_iso_hdr_with_options(data: &[u8], options: IsoHdrOptions) -> Result<HdrImage> {
    let threads = options.threads;
    let index = index(data, threads)?;
    if let Some((image, item)) = nested_iso(&index, threads, false)? {
        let base = Base::planar(image.color, image.icc_profile, threads);
        return render_iso(&index, base, item, options);
    }
    let base = Base::new(crate::iso_base(&index)?, threads);
    render_iso(&index, base, Rendition::resolve(&index)?, options)
}

// The recursive path eagerly assembles both rasters. Select a usable
// tone map first, leaving the single-level error order unchanged.
fn nested_iso<'a>(
    index: &ImageIndex<'a>,
    threads: u32,
    allow_alpha: bool,
) -> Result<Option<(crate::alpha_grid::Nested<'a>, Rendition<'a>)>> {
    let id = index.primary_id();
    if !index.is_nested_derived(id) && !index.has_derived_alpha() {
        return Ok(None);
    }
    let item = Rendition::resolve(index)?;
    if !allow_alpha && index.alpha_image_id(id).map_err(Container)?.is_some() {
        return Err(Unsupported("auxiliary alpha image"));
    }
    Ok(crate::alpha_grid::Nested::decode(index, None, threads, None)?.map(|image| (image, item)))
}

// An ISO rendition is sampled in its own display space. A clean aperture
// can precede or follow a quarter turn, both on the base and on the map.
fn display_size(grid: &heif_core::Grid<'_>) -> Result<(usize, usize)> {
    let (width, height) = grid.display_dimensions().map_err(Container)?;
    Ok((width as usize, height as usize))
}

fn render_iso(
    index: &ImageIndex<'_>,
    base: Base<'_>,
    item: Rendition<'_>,
    options: IsoHdrOptions,
) -> Result<HdrImage> {
    let threads = base.threads;
    let mut m = item.metadata();
    if base.icc_profile.is_some()
        && base
            .color
            .is_some_and(|c| c.transfer != 2 && c.transfer != base.transfer())
    {
        return Err(Invalid("conflicting ICC and NCLX transfer"));
    }
    #[cfg(heif_av1)]
    let item = match item {
        Rendition::Direct(map) if rgb10::matches(&map) => {
            let plan = applied::Plan::new(&base, &map, options)?;
            return plan.rgb10(base, rgb10::decode(map, threads)?);
        }
        other => other,
    };
    if m.base_hdr_headroom != 0.
        || !m.use_base_colour_space
        || (cfg!(heif_av1) && base.depth()? == 10)
        || (base.icc_profile.is_some() && (base.transfer() != 13 || base.depth()? != 8))
    {
        let plan = item.plan(&base, options)?;
        return if m.channels == 3 {
            plan.rgb(base, item.rgb(threads)?)
        } else {
            plan.mono(base, item.mono(index, threads)?.0)
        };
    }
    if m.channels == 3 {
        let size = base.size()?;
        let (w, h) = item.size()?;
        let (w, h) = (w as usize, h as usize);
        if ![1, 2, 4].into_iter().any(|s| (w * s, h * s) == size) {
            let plan = item.plan(&base, options)?;
            return plan.rgb(base, item.rgb(threads)?);
        }
    }
    let display = Display::prepare(&base, &mut m, options)?;
    if m.channels == 3 {
        let map = item.rgb(threads)?;
        return rgb::compose(base, map, &m, display);
    }
    let (map, luma) = item.mono(index, threads)?;
    let size = base.size()?;
    let scaled = matches!(luma, Luma::Vivid(VividLayout::MetadataOnly));
    compose_mono(base, &map, &m, size, scaled, display)
}

fn compose_mono(
    base: Base<'_>,
    map: &GainMap,
    m: &IsoGainMapMetadata,
    size: (usize, usize),
    scaled: bool,
    display: Display,
) -> Result<HdrImage> {
    if precise::needed(m) {
        Compositor::iso_shape(map, m, size, scaled)?;
        let compositor =
            precise::Precise::new(&map.samples, (map.width, map.height), size, m, display);
        return base.srgb(display.stops.exp2() as f32, &compositor);
    }
    let compositor = Compositor::iso_display(map, m, size, scaled, display)?;
    base.srgb(display.stops.exp2() as f32, &compositor)
}

// All gain paths consume the same display-oriented RGB strips. For an
// associated base, undo premultiplication before looking up its transfer
// function, whether composition uses the sRGB tables or the general plan.
enum Raster<'a> {
    Grid(heif_core::Grid<'a>),
    // The full derived graph has already been oriented and cropped.
    Planar(crate::PlanarImage),
}

struct Base<'a> {
    raster: Raster<'a>,
    color: Option<heif_core::Nclx>,
    icc_profile: Option<&'a [u8]>,
    threads: u32,
    premultiplied: Option<&'a heif_pixels::Output>,
}

impl<'a> Base<'a> {
    fn new(grid: heif_core::Grid<'a>, threads: u32) -> Self {
        Self {
            color: grid.color,
            icc_profile: grid.icc_profile,
            raster: Raster::Grid(grid),
            threads,
            premultiplied: None,
        }
    }

    fn planar(image: crate::PlanarImage, icc_profile: Option<&'a [u8]>, threads: u32) -> Self {
        Self {
            color: Some(image.source_color),
            icc_profile,
            raster: Raster::Planar(image),
            threads,
            premultiplied: None,
        }
    }

    fn size(&self) -> Result<(usize, usize)> {
        match &self.raster {
            Raster::Grid(grid) => display_size(grid),
            Raster::Planar(image) => Ok((image.width as usize, image.height as usize)),
        }
    }

    fn depth(&self) -> Result<u8> {
        match &self.raster {
            Raster::Grid(grid) => Ok(crate::grid_format(grid)?.bit_depth()),
            Raster::Planar(image) => Ok(image.format.bit_depth()),
        }
    }

    fn transfer(&self) -> u16 {
        icc::transfer(self.color, self.icc_profile)
    }

    fn srgb(self, headroom: f32, compositor: &dyn Compose) -> Result<HdrImage> {
        if !match self.icc_profile {
            Some(icc) => srgb_curves(icc),
            None => self.color.is_some_and(|c| c.transfer == 13),
        } {
            return Err(Unsupported("HDR base transfer function"));
        }
        self.render(headroom, compositor)
    }

    fn render(self, headroom: f32, compositor: &dyn Compose) -> Result<HdrImage> {
        let adapter;
        let compositor = if let Some(alpha) = self.premultiplied {
            adapter = alpha::Unassociate { alpha, compositor };
            &adapter as &dyn Compose
        } else {
            compositor
        };
        let target = Target::Hdr(compositor);
        let out = match self.raster {
            Raster::Grid(grid) => grid::render(grid, self.threads, None, target)?,
            Raster::Planar(image) => grid::planar::render(image, target)?,
        };
        Ok(HdrImage {
            width: out.width,
            height: out.height,
            headroom,
            rgb16_le: out.bytes,
        })
    }
}

/// A compositor consumes RGB8 or little-endian RGB10 strips in display coordinates. The grid
/// checks the geometry before allocating or dispatching any work.
pub(super) trait Compose: Sync {
    fn base_depth(&self) -> u8 {
        8
    }
    /// Prefer completing neighbouring bands before touching more output.
    fn progressive(&self) -> bool {
        false
    }
    fn size(&self) -> (usize, usize);
    fn row(&self, x: usize, y: usize, src: &[u8], dst: &mut [u8], flip: bool);
    fn check_dimensions(&self, w: usize, h: usize) -> Result<()> {
        if (w, h) != self.size() {
            return Err(Unsupported("HDR gain map scale"));
        }
        Ok(())
    }
}

impl Compose for Compositor<'_> {
    fn size(&self) -> (usize, usize) {
        self.size
    }
    fn row(&self, x: usize, y: usize, src: &[u8], dst: &mut [u8], flip: bool) {
        self.compose(x, y, src, dst, flip)
    }
}

pub(super) struct Compositor<'a> {
    map: &'a GainMap,
    rgb: [f32; 256],
    gain: Vec<f32>,
    bias: f32,
    size: (usize, usize),
    bounded: bool,
    matrix: Option<display::Matrix>,
}
fn linear(i: usize) -> f64 {
    linear_srgb(i as f64 / 255.)
}

fn linear_srgb(x: f64) -> f64 {
    if x <= 0.04045 {
        x / 12.92
    } else {
        ((x + 0.055) / 1.055).powf(2.4)
    }
}
impl<'a> Compositor<'a> {
    #[cfg(any(test, not(heif_av1)))]
    fn new(map: &'a GainMap, headroom: f32) -> Self {
        assert!((1.0..=128.0).contains(&headroom));
        let h = f64::from(headroom);
        let rgb = Self::linear_table(0.0);
        // Center-aligned bilinear weights at 2x have denominator 16.
        // Keep all four fractional bits until after inverse Rec.709.
        let gain = (0..=4080)
            .map(|i| {
                let x = i as f64 / 4080.0;
                let linear = if x < 0.081 {
                    x / 4.5
                } else {
                    ((x + 0.099) / 1.099).powf(1.0 / 0.45)
                };
                ((65535.0 / h) * (1.0 + (h - 1.0) * linear)) as f32
            })
            .collect();
        Self {
            map,
            rgb,
            gain,
            bias: 0.5,
            bounded: true,
            matrix: None,
            size: (2 * map.width as usize, 2 * map.height as usize),
        }
    }
    fn linear_table(offset: f64) -> [f32; 256] {
        std::array::from_fn(|i| (linear(i) + offset) as f32)
    }
    #[cfg(all(test, not(heif_av1)))]
    fn iso(
        map: &'a GainMap,
        m: &IsoGainMapMetadata,
        size: (usize, usize),
        scaled: bool,
    ) -> Result<Self> {
        Self::iso_display(
            map,
            m,
            size,
            scaled,
            Display::native(m.alternate_hdr_headroom),
        )
    }

    fn iso_shape(
        map: &GainMap,
        m: &IsoGainMapMetadata,
        size: (usize, usize),
        scaled: bool,
    ) -> Result<usize> {
        if m.channels != 1
            || !m.use_base_colour_space
            || m.base_hdr_headroom != 0.0
            || m.alternate_hdr_headroom <= 0.0
            || m.alternate_hdr_headroom > 7.0
            || m.gain_map_min[0] < -32.0
            || m.gain_map_max[0] > 32.0
        {
            return Err(Unsupported("ISO tone map parameters"));
        }
        let (w, h) = (map.width as usize, map.height as usize);
        // Pixel-centre interpolation has a denominator of 16 for 2x
        // and 64 for 4x. Some HEVC maps round a quarter height up
        // to an even number. Permit that case only for a linear exponent.
        let last = if size == (w, h) || size == (2 * w, 2 * h) {
            4080
        } else if size == (4 * w, 4 * h)
            || (scaled
                && m.gamma[0] == 1.0
                && (2 * w..=4 * w).contains(&size.0)
                && (2 * h..=4 * h).contains(&size.1)
                && 2 * (size.0 as u64 * h as u64).abs_diff(size.1 as u64 * w as u64)
                    <= 3 * size.0.max(size.1) as u64)
            || (h % 2 == 0 && size == (4 * w, 4 * h - 4) && m.gamma[0] == 1.0)
        {
            16320
        } else {
            return Err(Unsupported("HDR gain map scale"));
        };
        Ok(last)
    }

    fn iso_display(
        map: &'a GainMap,
        m: &IsoGainMapMetadata,
        size: (usize, usize),
        scaled: bool,
        display: Display,
    ) -> Result<Self> {
        let last = Self::iso_shape(map, m, size, scaled)?;
        // Gain limits already include the requested display weight.
        // Apply gamma after bilinear interpolation of encoded samples.
        // Bake offsets into the input table and final quantization bias.
        let scale = 65535.0 / display.stops.exp2();
        let rgb = Self::linear_table(m.base_offset[0]);
        let gain: Vec<_> = (0..=last)
            .map(|i| {
                let x = i as f64 / last as f64;
                let stops = m.gain_map_min[0]
                    + (m.gain_map_max[0] - m.gain_map_min[0]) * x.powf(1.0 / m.gamma[0]);
                (stops.exp2() * scale) as f32
            })
            .collect();
        let bias = (0.5 - m.alternate_offset[0] * scale) as f32;
        // Nonnegative multipliers and the monotone inverse transfer curve
        // make these two endpoints sufficient for every input code.
        let bounded = gain.iter().all(|&factor| {
            factor >= 0.0 && rgb[0] * factor + bias >= 0.0 && rgb[255] * factor + bias < 65536.0
        });
        Ok(Self {
            map,
            rgb,
            gain,
            bias,
            bounded,
            matrix: display.matrix,
            size,
        })
    }
    #[inline(always)]
    fn pixel<const BOUNDED: bool>(&self, out: &mut [u8], rgb: &[u8], index: usize) {
        self.write_pixel::<BOUNDED>(out, rgb, self.gain[index]);
    }
    #[inline(always)]
    fn write_pixel<const BOUNDED: bool>(&self, out: &mut [u8], rgb: &[u8], scale: f32) {
        if let Some(matrix) = self.matrix {
            let codes =
                std::array::from_fn(|c| self.rgb[rgb[c] as usize] * scale + (self.bias - 0.5));
            matrix.write(out, codes);
            return;
        }
        for c in 0..3 {
            let value = self.rgb[rgb[c] as usize] * scale + self.bias;
            let code = if BOUNDED {
                // SAFETY: row selects this path only for bounded tables.
                // Apple outputs lie in [0.5, 65535.5]. ISO checks the two
                // extreme codes at every gain, with the same f32 arithmetic.
                unsafe { value.to_int_unchecked::<u16>() }
            } else {
                // Offsets or high gains may require saturation at either end.
                value as u16
            };
            out[2 * c..2 * c + 2].copy_from_slice(&code.to_le_bytes());
        }
    }
    #[inline]
    fn compose(&self, x: usize, y: usize, src: &[u8], dst: &mut [u8], flip: bool) {
        #[cfg(any(target_arch = "x86_64", target_arch = "aarch64"))]
        if let Some(matrix) = &self.matrix {
            if src.len() >= 24 && self.matrix_row(matrix, x, y, src, dst, flip) {
                return;
            }
        }
        if self.bounded {
            self.compose_row::<true>(x, y, src, dst, flip)
        } else {
            self.compose_row::<false>(x, y, src, dst, flip)
        }
    }
    fn quarter_row<const BOUNDED: bool>(
        &self,
        x: usize,
        y: usize,
        src: &[u8],
        dst: &mut [u8],
        flip: bool,
    ) {
        let w = self.map.width as usize;
        let h = self.map.height as usize;
        let height = self.size.1;
        // Source sample centre for pixel p is (p+0.5)*src/dst - 0.5.
        // Calculate the row once per strip using the actual image height.
        let den = 2 * height as u64;
        let q = ((2 * y + 1) as u64 * h as u64)
            .saturating_sub(height as u64)
            .min((h - 1) as u64 * den);
        let j = (q / den) as usize;
        let a = &self.map.samples[j * w..(j + 1) * w];
        let k = (j + 1).min(h - 1);
        let b = &self.map.samples[k * w..(k + 1) * w];
        if height == 4 * h {
            let t = (8 * (q % den) / den) as usize;
            self.four_columns(
                x,
                src,
                dst,
                flip,
                |i| usize::from(a[i]) * (8 - t) + usize::from(b[i]) * t,
                |out, rgb, index| self.pixel::<BOUNDED>(out, rgb, index),
            );
        } else {
            // Interpolate neighbouring gain factors for an aligned map
            // with a fractional row coordinate. gamma == 1 here.
            let r = q % den;
            self.four_columns(
                x,
                src,
                dst,
                flip,
                |i| u64::from(a[i]) * (den - r) + u64::from(b[i]) * r,
                |out, rgb, index| {
                    let pos = (8 * index) as f64 / den as f64;
                    let n = pos as usize;
                    let lo = self.gain[n];
                    let hi = self.gain[(n + 1).min(16320)];
                    let scale = lo + (hi - lo) * (pos - n as f64) as f32;
                    // Preserve the proven endpoint bound even after rounding.
                    self.write_pixel::<BOUNDED>(out, rgb, scale.min(hi));
                },
            );
        }
    }

    // Four consecutive pixels share the centre and two adjacent map
    // samples. Reuse vertical interpolation across the entire strip.
    #[inline]
    fn four_columns<T>(
        &self,
        x: usize,
        src: &[u8],
        dst: &mut [u8],
        flip: bool,
        vertical: impl Fn(usize) -> T,
        pixel: impl Fn(&mut [u8], &[u8], T),
    ) where
        T: Copy + From<u8> + std::ops::Mul<Output = T> + std::ops::Add<Output = T>,
    {
        let last = self.map.width as usize - 1;
        let mix = |a: T, b: T, t: u8| a * T::from(8 - t) + b * T::from(t);
        if !flip && x % 4 == 0 && src.len() % 12 == 0 {
            let first = x / 4;
            let mut mid = vertical(first);
            let mut left = vertical(first.saturating_sub(1));
            for (i, (d, s)) in dst
                .chunks_exact_mut(24)
                .zip(src.chunks_exact(12))
                .enumerate()
            {
                let right = vertical((first + i + 1).min(last));
                pixel(&mut d[..6], &s[..3], mix(mid, left, 3));
                pixel(&mut d[6..12], &s[3..6], mix(mid, left, 1));
                pixel(&mut d[12..18], &s[6..9], mix(mid, right, 1));
                pixel(&mut d[18..], &s[9..], mix(mid, right, 3));
                left = mid;
                mid = right;
            }
        } else {
            for (i, out) in dst.chunks_exact_mut(6).enumerate() {
                let pos = (2 * (x + i)).saturating_sub(3).min(last * 8);
                let left = pos / 8;
                let at = if flip { src.len() - 3 * (i + 1) } else { 3 * i };
                pixel(
                    out,
                    &src[at..at + 3],
                    mix(
                        vertical(left),
                        vertical((left + 1).min(last)),
                        (pos % 8) as u8,
                    ),
                );
            }
        }
    }
    fn compose_row<const BOUNDED: bool>(
        &self,
        x: usize,
        y: usize,
        src: &[u8],
        dst: &mut [u8],
        flip: bool,
    ) {
        let w = self.map.width as usize;
        let h = self.map.height as usize;
        if self.size.0 != w * 4 && self.size.0 != w && self.size != (w * 2, h * 2) {
            return self.fractional_row::<BOUNDED>(x, y, src, dst, flip);
        }
        if self.size.0 == w * 4 {
            self.quarter_row::<BOUNDED>(x, y, src, dst, flip);
            return;
        }
        if self.size.0 == w {
            let start = y * w + x;
            let gain = &self.map.samples[start..start + src.len() / 3];
            for (i, (out, &code)) in dst.chunks_exact_mut(6).zip(gain).enumerate() {
                let at = if flip { src.len() - 3 * (i + 1) } else { 3 * i };
                self.pixel::<BOUNDED>(out, &src[at..at + 3], usize::from(code) * 16);
            }
            return;
        }
        let j = y / 2;
        let k = if y % 2 == 0 {
            j.saturating_sub(1)
        } else {
            (j + 1).min(h - 1)
        };
        let a = &self.map.samples[j * w..(j + 1) * w];
        let b = &self.map.samples[k * w..(k + 1) * w];
        let vertical = |i: usize| usize::from(a[i]) * 3 + usize::from(b[i]);
        if !flip && x % 2 == 0 && src.len() % 6 == 0 {
            let start = x / 2;
            let mut mid = vertical(start);
            let mut left = vertical(start.saturating_sub(1));
            for (pos, (d, s)) in dst
                .chunks_exact_mut(12)
                .zip(src.chunks_exact(6))
                .enumerate()
            {
                let right = vertical((start + pos + 1).min(w - 1));
                self.pixel::<BOUNDED>(&mut d[..6], &s[..3], 3 * mid + left);
                self.pixel::<BOUNDED>(&mut d[6..], &s[3..], 3 * mid + right);
                left = mid;
                mid = right;
            }
        } else {
            for (i, out) in dst.chunks_exact_mut(6).enumerate() {
                let p = x + i;
                let at = if flip { src.len() - 3 * (i + 1) } else { 3 * i };
                let adj = if p % 2 == 0 {
                    (p / 2).saturating_sub(1)
                } else {
                    (p / 2 + 1).min(w - 1)
                };
                self.pixel::<BOUNDED>(out, &src[at..at + 3], 3 * vertical(p / 2) + vertical(adj));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_tmap_precedes_nested_color_and_alpha_decode() {
        use heif_core::{DerivedItem, SingleImage, mux_derived_with_auxiliaries};

        // Both packets are invalid. Neither decoder should see them.
        let single = |chroma| {
            let packet = &[0x28, 1, 0x80 | chroma];
            #[cfg(heif_av1)]
            let image = SingleImage::Avif {
                config: [0x81, 0, if chroma == 0 { 0x1c } else { 0x0c }, 0],
                packet,
            };
            #[cfg(not(heif_av1))]
            let image = SingleImage::Heic {
                config: {
                    let mut config = [0; 23];
                    config[0] = 1;
                    config[16..19].copy_from_slice(&[0xfc | chroma, 0xf8, 0xf8]);
                    config[21..23].copy_from_slice(&[15, 3]);
                    config
                },
                parameters: [&[0x40, 1, 2], &[0x42, 1, 3], &[0x44, 1, 4]],
                nals: &[packet],
                padded_size: (64, 64),
            };
            image.mux_planar(64, 64, 8, chroma).unwrap()
        };
        let color = single(1);
        let alpha = single(0);
        let items = [
            DerivedItem::Identity {
                input: 2,
                transforms: &[],
            },
            DerivedItem::Coded(&color),
        ];
        for mask in [None, Some((alpha.as_slice(), true))] {
            let file = mux_derived_with_auxiliaries(&items, mask, None).unwrap();
            let missing = Unsupported("missing ISO tmap");
            assert_eq!(decode_iso_hdr(&file).unwrap_err(), missing);
            assert_eq!(decode_iso_hdr_rgba(&file).unwrap_err(), missing);
        }
    }

    #[test]
    fn curves_must_cover_all_three_channels() {
        // The three tags may point to the same curve data.
        let mut p = vec![0; 200];
        p[..4].copy_from_slice(&200u32.to_be_bytes());
        p[16..20].copy_from_slice(b"RGB ");
        p[36..40].copy_from_slice(b"acsp");
        p[131] = 3;
        for (tag, name) in p[132..168]
            .chunks_exact_mut(12)
            .zip([b"rTRC", b"gTRC", b"bTRC"])
        {
            tag[..4].copy_from_slice(name);
            tag[7] = 168;
            tag[11] = 32;
        }
        p[168..172].copy_from_slice(b"para");
        p[177] = 3;
        for (slot, value) in p[180..]
            .chunks_exact_mut(4)
            .zip([0x26666u32, 0xf2a7, 0xd59, 0x13d0, 0xa5b])
        {
            slot.copy_from_slice(&value.to_be_bytes());
        }
        assert!(srgb_curves(&p));
        let mut four = p.clone();
        four.resize(208, 0);
        four[3] = 208;
        for n in [143, 155, 167] {
            four[n] = 40;
        }
        four[177] = 4;
        assert!(srgb_curves(&four));
        for i in 200..208 {
            four[i] = 1;
            assert!(!srgb_curves(&four));
            four[i] = 0;
        }
        for n in 0..p.len() {
            let mut truncated = p[..n].to_vec();
            if n >= 4 {
                truncated[..4].copy_from_slice(&(n as u32).to_be_bytes());
            }
            assert!(!srgb_curves(&truncated));
        }
        for (i, b) in [
            (131, 2),
            (132, b'g'),
            (136, 255),
            (143, 0),
            (177, 4),
            (185, 1),
        ] {
            let mut invalid = p.clone();
            invalid[i] = b;
            assert!(!srgb_curves(&invalid), "byte {i}");
        }
    }

    #[test]
    fn full_scale_and_odd_slices_match_pair_kernel() {
        let map = GainMap {
            width: 3,
            height: 2,
            samples: vec![0, 36, 55, 100, 240, 255],
            headroom: None,
        };
        let rgb = [
            0, 10, 255, 255, 0, 1, 11, 12, 255, 128, 23, 254, 124, 170, 240, 255, 255, 255,
        ];
        for h in [1., 1.01, 4., 6.315589, 128.] {
            let lut = Compositor::new(&map, h);
            assert!(lut.rgb.iter().all(|v| (0.0..=1.0).contains(v)));
            assert!(lut.gain.iter().all(|v| (0.0..=65535.0).contains(v)));
            for y in 0..4 {
                let mut full = [0; 36];
                lut.row(0, y, &rgb, &mut full, false);
                if y == 0 {
                    assert_eq!(&full[..2], &[0, 0]);
                    let white = u16::from_le_bytes([full[4], full[5]]);
                    assert_eq!(white, (65535.0 / h).round() as u16);
                }
                if y == 3 {
                    assert_eq!(&full[30..], &[255; 6]);
                }
                for x in 0..6 {
                    for end in x + 1..=6 {
                        let mut part = vec![0; (end - x) * 6];
                        let src = &rgb[3 * x..3 * end];
                        lut.row(x, y, src, &mut part, false);
                        assert_eq!(part, &full[x * 6..end * 6]);
                        let reversed: Vec<_> = src.rchunks_exact(3).flatten().copied().collect();
                        lut.row(x, y, &reversed, &mut part, true);
                        assert_eq!(part, &full[x * 6..end * 6]);
                    }
                }
            }
        }
    }
    #[test]
    fn unaligned_strips_match_scalar_across_tile_edges() {
        const W: usize = 257;
        const H: usize = 3;
        let map = GainMap {
            width: W as u32,
            height: H as u32,
            samples: (0..W * H).map(|i| (i * 197 + i / 7) as u8).collect(),
            headroom: None,
        };
        let rgb: Vec<_> = (0..6 * W).map(|i| (i * 73) as u8).collect();
        // Center-aligned coordinates in quarter pixels, clamped at image edges.
        let taps = |p: usize, limit: usize| {
            let q = (2 * p).saturating_sub(1).min(4 * (limit - 1));
            [(q / 4, 4 - q % 4), ((q / 4 + 1).min(limit - 1), q % 4)]
        };
        for h in [1., 6.315589, 128.] {
            let lut = Compositor::new(&map, h);
            for y in 0..2 * H {
                let mut expected = Vec::with_capacity(12 * W);
                for (x, pixel) in rgb.chunks_exact(3).enumerate() {
                    let mut index = 0;
                    for (j, wy) in taps(y, H) {
                        for (i, wx) in taps(x, W) {
                            index += usize::from(map.samples[j * W + i]) * wx * wy;
                        }
                    }
                    for &v in pixel {
                        let code = (lut.rgb[v as usize] * lut.gain[index] + 0.5) as u16;
                        expected.extend_from_slice(&code.to_le_bytes());
                    }
                }
                for n in [
                    1, 2, 7, 8, 9, 15, 16, 17, 31, 32, 33, 63, 64, 65, 511, 512, 513, 514,
                ] {
                    for x in [0, 1, 2, 2 * W - n] {
                        let end = x + n;
                        if end > 2 * W {
                            continue;
                        }
                        let strip = &rgb[3 * x..3 * end];
                        let mut src = vec![0];
                        src.extend_from_slice(strip);
                        for flip in [false, true] {
                            if flip {
                                src.truncate(1);
                                src.extend(strip.rchunks_exact(3).flatten().copied());
                            }
                            let mut dst = vec![0xa5; 3 + 6 * n + 32];
                            let out = &mut dst[3..3 + 6 * n];
                            lut.row(x, y, &src[1..], out, flip);
                            assert_eq!(out, &expected[6 * x..6 * end], "{h} {x} {y} {n} {flip}");
                            assert_eq!(dst[..3], [0xa5; 3]);
                            assert_eq!(dst[3 + 6 * n..], [0xa5; 32]);
                        }
                    }
                }
            }
        }
    }
}
