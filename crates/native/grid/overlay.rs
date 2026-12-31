// SPDX-License-Identifier: LGPL-3.0-or-later
//! Ordered image overlays. Retain only the active path of up to three canvases.
use super::progress::Observed;
use super::{
    DecodeError::Container, DerivedDecoder, Invalid, Result, Target, Unsupported, chroma::Native,
    planar,
};
use crate::{
    AlphaImage, CompositeMode, Image, PlanarImage, RgbaImage, WideFormat, WideImage, check_brand,
    native::Timing,
};
use heif_core::{ImageIndex, OverlayImage, OverlayLayer};
use heif_pixels::{Output, OverlayCanvas};
use std::collections::BTreeMap;

mod linear;

/// Decode an HEIF image overlay (`iovl`). The regular RGB and planar
/// operations match libheif 1.23.7, which creates an opaque RGB canvas
/// and blends every input as straight alpha. For a transparent canvas
/// and association-aware blending, use [Self::compose] or pass
/// [CompositeMode::SourceOver] to [Self::decode_rgba]. Use
/// [Self::compose_linear] for inputs in different colour spaces.
pub struct OverlayDecoder<'a> {
    image: OverlayImage<'a>,
    derived: BTreeMap<u32, DerivedDecoder<'a>>,
    nested: BTreeMap<u32, Self>,
    process: bool,
    backend: crate::DecoderBackend,
}

impl<'a> OverlayDecoder<'a> {
    /// Open the primary overlay. With transformations disabled, placements
    /// refer to the untransformed inputs and the stored canvas.
    pub fn new(file: &'a [u8], process_transformations: bool) -> Result<Self> {
        check_brand(file)?;
        Self::from_image(
            OverlayImage::parse(file).map_err(Container)?,
            process_transformations,
        )
    }

    /// Select an overlay by its visible item ID.
    pub fn for_item(file: &'a [u8], id: u32, process_transformations: bool) -> Result<Self> {
        check_brand(file)?;
        let index = ImageIndex::parse(file).map_err(Container)?;
        Self::from_image(
            index.overlay_image(id).map_err(Container)?,
            process_transformations,
        )
    }

    pub(crate) fn selected(index: &ImageIndex<'a>, id: u32) -> Result<Option<Self>> {
        if !index.item(id).is_some_and(|n| &n.kind == b"iovl") {
            return Ok(None);
        }
        Self::from_image(index.overlay_image(id).map_err(Container)?, true).map(Some)
    }

    pub(crate) fn from_image(mut image: OverlayImage<'a>, process: bool) -> Result<Self> {
        let codec = if cfg!(heif_av1) { b"av01" } else { b"hvc1" };
        if &image.codec() != codec {
            return Err(Unsupported("overlay codec"));
        }
        let mut derived = BTreeMap::new();
        let mut nested = BTreeMap::new();
        for i in 0..image.layers.len() {
            let id = image.layers[i].id;
            if let Some(child) = image.take_nested(id) {
                nested.insert(id, Self::from_image(child, process)?);
            } else if let Some(graph) = image.take_derived(id) {
                derived.insert(id, DerivedDecoder::from_graph(graph, process)?);
                if let Some(mask) = image.alpha_id(id) {
                    if let Some(graph) = image.take_derived(mask) {
                        derived.insert(mask, DerivedDecoder::from_graph(graph, process)?);
                    }
                }
            }
        }
        Ok(Self {
            image,
            derived,
            nested,
            process,
            backend: crate::backend::DEFAULT,
        })
    }

    /// Canvas size after the selected transformation policy.
    pub fn dimensions(&self) -> (u32, u32) {
        if self.process {
            self.image.display_size
        } else {
            (self.image.item.width, self.image.item.height)
        }
    }

    /// Ordered placements, including duplicate input IDs.
    pub fn layers(&self) -> &[OverlayLayer] {
        &self.image.layers
    }

    /// Background RGBA as stored, before reduction from 16 bits.
    pub fn background(&self) -> [u16; 4] {
        self.image.background
    }

    fn input(
        &self,
        id: u32,
        threads: u32,
        timing: Option<&mut Timing>,
        observed: Option<Observed<'_>>,
    ) -> Result<PlanarImage> {
        if let Some(d) = self.derived.get(&id) {
            return d.run_observed(threads, timing, observed);
        }
        let n = self.image.node(id).ok_or(Invalid("overlay layer"))?;
        let image = planar::coded(
            n,
            self.process,
            threads,
            timing,
            self.backend,
            observed.is_some_and(|o| o.options.strict),
        )?;
        if !self.process {
            let mut image = image;
            image.source_color = heif_pixels::source_color(n.item.color, image.source_color);
            return Ok(image);
        }
        planar::transform(
            image,
            &n.orientation,
            n.item.clean_aperture,
            n.crop_index,
            n.item.color,
        )
    }

    fn display(&self, image: PlanarImage) -> Result<PlanarImage> {
        let meta = &self.image;
        let image = if self.process {
            // Preserve the identity matrix of the RGB canvas, regardless
            // of the original YCbCr matrix of the first coded item.
            planar::transform(
                image,
                &meta.orientation,
                meta.item.clean_aperture,
                meta.crop_index,
                None,
            )?
        } else {
            image
        };
        if (image.width, image.height) != self.dimensions() {
            return Err(Invalid("overlay dimensions"));
        }
        Ok(image)
    }

    fn render(
        &self,
        mode: CompositeMode,
        threads: u32,
        mut timing: Option<&mut Timing>,
        observed: Option<Observed<'_>>,
    ) -> Result<(PlanarImage, Option<PlanarImage>)> {
        if !(1..=64).contains(&threads) {
            return Err(Invalid("thread count"));
        }
        let meta = &self.image;
        let mut canvas = None;
        for layer in &meta.layers {
            // The first input determines the depth even when it is off
            // canvas. Decode in order and propagate invalid off-screen inputs.
            // A child canvas applies its own transforms before placement.
            // It returns opaque RGB in compatibility mode, or straight
            // colour and an independent coverage plane in SourceOver.
            let (src, mask) = if let Some(child) = self.nested.get(&layer.id) {
                child.render(mode, threads, timing.as_deref_mut(), observed)?
            } else {
                let src = self.input(layer.id, threads, timing.as_deref_mut(), observed)?;
                let mask = meta
                    .alpha_id(layer.id)
                    .map(|id| self.input(id, threads, timing.as_deref_mut(), observed))
                    .transpose()?;
                (src, mask)
            };
            if canvas.is_none() {
                let size = (meta.item.width, meta.item.height);
                let profile = meta.item.color.unwrap_or(src.source_color);
                canvas = Some(OverlayCanvas::new(
                    size,
                    meta.background,
                    src.format.bit_depth(),
                    profile,
                    mode,
                )?);
            }
            let dst = canvas.as_mut().ok_or(Invalid("overlay canvas"))?;
            dst.place(
                &src,
                mask.as_ref(),
                meta.premultiplied(layer.id),
                (layer.x, layer.y),
            )?;
        }
        let (color, mask) = canvas.ok_or(Invalid("empty overlay"))?.finish();
        Ok((
            self.display(color)?,
            mask.map(|m| self.display(m)).transpose()?,
        ))
    }

    #[cfg(heif_alt)]
    pub(crate) fn set_backend(&mut self, backend: crate::DecoderBackend) {
        self.backend = backend;
        for d in self.derived.values_mut() {
            d.set_backend(backend);
        }
        for d in self.nested.values_mut() {
            d.set_backend(backend);
        }
    }

    pub(crate) fn run(&self, threads: u32, timing: Option<&mut Timing>) -> Result<PlanarImage> {
        self.run_observed(threads, timing, None)
    }

    pub(crate) fn run_observed(
        &self,
        threads: u32,
        timing: Option<&mut Timing>,
        observed: Option<Observed<'_>>,
    ) -> Result<PlanarImage> {
        Ok(self
            .render(CompositeMode::Libheif, threads, timing, observed)?
            .0)
    }

    /// Opaque planar RGB in G, B, R order, full range, matrix 0.
    pub fn decode_planar(&self) -> Result<PlanarImage> {
        self.run(1, None)
    }
    /// Like [Self::decode_planar] with a codec thread budget in 1..=64.
    pub fn decode_planar_with_threads(&self, threads: u32) -> Result<PlanarImage> {
        self.run(threads, None)
    }
    pub(crate) fn rgb(&self, threads: u32, timing: Option<&mut Timing>) -> Result<Output> {
        planar::render(self.run(threads, timing)?, Target::Rgb)
    }
    /// Decode to opaque RGB8 with the libheif overlay arithmetic.
    pub fn decode_rgb(&self) -> Result<Image> {
        self.decode_rgb_with_threads(1)
    }
    /// Like [Self::decode_rgb] with a codec thread budget in 1..=64.
    pub fn decode_rgb_with_threads(&self, threads: u32) -> Result<Image> {
        Ok(self.rgb(threads, None)?.into_rgb())
    }
    /// Decode to wide RGB(A), with opaque coverage.
    pub fn decode_wide(&self, format: WideFormat) -> Result<WideImage> {
        self.decode_wide_with_threads(format, 1)
    }
    /// Like [Self::decode_wide] with a codec thread budget in 1..=64.
    pub fn decode_wide_with_threads(&self, format: WideFormat, threads: u32) -> Result<WideImage> {
        Ok(Native::new(self.run(threads, None)?)
            .view()
            .to_wide_rgb(format)?)
    }

    /// Compose a straight-alpha image with source-over arithmetic on
    /// stored codes, at the first input's native depth. The colour planes
    /// are G, B, R. This preserves the canvas alpha and honours prem.
    pub fn compose(&self, threads: u32) -> Result<AlphaImage> {
        let (color, mask) = self.render(CompositeMode::SourceOver, threads, None, None)?;
        Ok(AlphaImage {
            alpha_bit_depth: color.format.bit_depth(),
            color,
            alpha: mask.ok_or(Invalid("overlay coverage"))?.bytes,
            premultiplied: false,
        })
    }

    /// Decode an 8-bit overlay to RGBA. Libheif mode returns opaque alpha.
    pub fn decode_rgba(&self, mode: CompositeMode) -> Result<RgbaImage> {
        self.rgba(mode, 1, None)
    }

    pub(crate) fn rgba(
        &self,
        mode: CompositeMode,
        threads: u32,
        timing: Option<&mut Timing>,
    ) -> Result<RgbaImage> {
        let (color, mask) = self.render(mode, threads, timing, None)?;
        if color.format.bit_depth() != 8 {
            return Err(Unsupported("RGBA8 source depth"));
        }
        let color = Native::new(color);
        let mask = mask.map(Native::new);
        Ok(color
            .view()
            .to_rgba8(mask.as_ref().map(Native::view).as_ref(), false)?)
    }

    /// Decode wide RGBA. SourceOver returns straight samples and keeps
    /// the canvas alpha. Libheif mode returns opaque alpha.
    pub fn decode_wide_rgba(&self, format: WideFormat, mode: CompositeMode) -> Result<WideImage> {
        if !matches!(format, WideFormat::RgbaLe | WideFormat::RgbaBe) {
            return Err(Invalid("wide RGBA format"));
        }
        let (color, mask) = self.render(mode, 1, None, None)?;
        let color = Native::new(color);
        Ok(if let Some(mask) = mask {
            color
                .view()
                .to_wide_rgba(format, &Native::new(mask).view())?
        } else {
            color.view().to_wide_rgb(format)?
        })
    }
}

#[cfg(all(test, feature = "encode"))]
mod tests;

#[cfg(all(test, feature = "encode"))]
mod linear_tests;
