// SPDX-License-Identifier: LGPL-3.0-or-later
//! Select the texture graph before decoding, and sample its final display
//! raster. Do not reapply the root orientation to an assembled graph.
use super::{
    Base, Container, GainMap, IsoGainMapMetadata, IsoHdrOptions, Luma, Result, RgbGainMap, Target,
    Unsupported, applied, iso_gain, iso_item, rgb,
};
use crate::{DerivedDecoder, grid::planar};
use heif_core::{DerivedImage, ImageIndex, IsoGainMap};

// One selection per image. Keep the common direct rendition on the stack
// even as PrimaryItem gains borrowed codec properties.
#[allow(clippy::large_enum_variant)]
pub(super) enum Rendition<'a> {
    Direct(IsoGainMap<'a>),
    Graph(IsoGainMap<'a, DerivedImage<'a>>),
}

impl<'a> Rendition<'a> {
    pub(super) fn resolve(index: &ImageIndex<'a>) -> Result<Self> {
        if !index.has_derived_gain() {
            return iso_item(index).map(Self::Direct);
        }
        let item = index
            .derived_iso_gain_map()
            .map_err(Container)?
            .ok_or(Unsupported("missing ISO tmap"))?;
        if item.metadata.alternate_hdr_headroom > 7. {
            return Err(Unsupported("ISO alternate headroom"));
        }
        Ok(Self::Graph(item))
    }

    pub(super) fn metadata(&self) -> IsoGainMapMetadata {
        match self {
            Self::Direct(map) => map.metadata,
            Self::Graph(map) => map.metadata,
        }
    }

    pub(super) fn size(&self) -> Result<(u32, u32)> {
        match self {
            Self::Direct(map) => map.display_dimensions(),
            Self::Graph(map) => map.display_dimensions(),
        }
        .map_err(Container)
    }

    pub(super) fn plan(&self, base: &Base<'_>, options: IsoHdrOptions) -> Result<applied::Plan> {
        match self {
            Self::Direct(map) => applied::Plan::new(base, map, options),
            Self::Graph(map) => applied::Plan::new(base, map, options),
        }
    }

    pub(super) fn mono(self, index: &ImageIndex<'_>, threads: u32) -> Result<(GainMap, Luma)> {
        let map = match self {
            Self::Direct(map) => return iso_gain(index, map, threads),
            Self::Graph(map) => map,
        };
        let image = DerivedDecoder::from_graph(map.image, true)?.run(threads, None)?;
        let pixels = planar::render(image, Target::Gain(Luma::Mono))?;
        Ok((
            GainMap {
                width: pixels.width,
                height: pixels.height,
                headroom: Some(map.metadata.alternate_hdr_headroom.exp2() as f32),
                samples: pixels.bytes,
            },
            Luma::Mono,
        ))
    }

    pub(super) fn rgb(self, threads: u32) -> Result<RgbGainMap> {
        let map = match self {
            Self::Direct(map) => return rgb::decode(map, threads),
            Self::Graph(map) => map,
        };
        if map.metadata.channels != 3 {
            return Err(Unsupported("expected three ISO gain parameter sets"));
        }
        let image = DerivedDecoder::from_graph(map.image, true)?.run(threads, None)?;
        let pixels = planar::render(image, Target::RgbGain)?;
        Ok(RgbGainMap {
            width: pixels.width,
            height: pixels.height,
            headroom: map.metadata.alternate_hdr_headroom.exp2() as f32,
            rgb: pixels.bytes,
        })
    }
}
