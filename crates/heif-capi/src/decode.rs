// SPDX-License-Identifier: LGPL-3.0-or-later
//! Keep native codecs behind the Rust image APIs. No C pointers cross this layer.
use super::Failure;
use heif_core::{
    Boxes, FileType, ImageIndex, ItemError, Orientation, OverlayImage, ParseError, PrimaryItem,
    grid_crop,
};
use heif_pixels::{AlphaPrecision, PixelError};

pub(crate) mod output;
pub(super) use output::{Output, Plane, planes};

#[derive(Clone, Debug)]
pub(super) struct Info {
    pub id: u32,
    // Copied from the validated input directory. Previews and movie-only
    // documents have no corresponding entry.
    pub entry: Option<heif_core::ItemInfo>,
    pub width: u32,
    pub height: u32,
    pub inherited_size: bool,
    pub ispe_width: u32,
    pub ispe_height: u32,
    pub alpha: bool,
    pub premultiplied: bool,
    pub luma: i32,
    pub chroma: i32,
    pub preferred: (i32, i32),
    pub coded: bool,
    pub unci: bool,
    pub tiled: bool,
    pub mask: bool,
    pub composite: bool,
    pub profile: Option<heif_core::Nclx>,
    overlay: bool,
    pub primary: bool,
    codec: Codec,
    avif_matrix: bool,
    mixed_grid: bool,
    pub tile_alpha: bool,
    pub irregular_grid: bool,
    pub grid_signal: Option<heif_core::Nclx>,
    pub grid_profiles_differ: bool,
    pub plugin_grid: bool,
    pub invalid_derivation: bool,
}

#[derive(Clone, Copy, Debug)]
enum Codec {
    Av1,
    Hevc,
    Plugin(i32),
}

impl Info {
    // Dimensions and ID can be queried before any codec is selected.
    pub(super) fn unfinished_grid(id: u32, (width, height): (u32, u32), primary: bool) -> Self {
        Self {
            id,
            entry: None,
            width,
            height,
            primary,
            ispe_width: width,
            ispe_height: height,
            alpha: false,
            premultiplied: false,
            inherited_size: false,
            luma: -1,
            chroma: -1,
            coded: false,
            unci: false,
            tiled: false,
            composite: false,
            mask: false,
            overlay: false,
            preferred: (99, 99),
            profile: None,
            codec: Codec::Hevc,
            avif_matrix: false,
            mixed_grid: false,
            tile_alpha: false,
            irregular_grid: false,
            grid_signal: None,
            grid_profiles_differ: false,
            plugin_grid: false,
            invalid_derivation: false,
        }
    }

    pub fn plugin_format(&self) -> Option<i32> {
        if let Codec::Plugin(format) = self.codec {
            Some(format)
        } else {
            None
        }
    }

    pub fn decoder(&self) -> &'static str {
        if self.mask {
            return "mask";
        }
        if self.unci {
            return "uncompressed";
        }
        match self.codec {
            Codec::Av1 => "dav1d",
            Codec::Hevc => "libde265",
            Codec::Plugin(2) => "openh264",
            Codec::Plugin(3) => "jpeg",
            Codec::Plugin(5) => "vvdec",
            Codec::Plugin(_) => "openjpeg",
        }
    }
}

impl From<ItemError> for Failure {
    fn from(err: ItemError) -> Self {
        match err {
            ItemError::Limit => Self::Limit,
            ItemError::Invalid("thumbnail of thumbnail") => Self::MissingReference,
            ItemError::Truncated => Self::Truncated,
            ItemError::Unsupported("nested auxiliary image" | "dependent auxiliary image") => {
                Self::Invalid
            }
            ItemError::Unsupported("essential property") => Self::EssentialProperty,
            ItemError::Unsupported("partial tile alpha") => Self::GridComponents,
            ItemError::Unsupported(_) => Self::UnsupportedFeature,
            ItemError::Missing("primary item entry") => Self::NoPrimary,
            ItemError::Missing(_) | ItemError::Invalid(_) => Self::Invalid,
        }
    }
}

impl From<PixelError> for Failure {
    fn from(err: PixelError) -> Self {
        match err {
            PixelError::Limit => Self::Limit,
            PixelError::UnsupportedMatrix => Self::UnsupportedFeature,
            PixelError::Layout | PixelError::OutputTooSmall { .. } => Self::Invalid,
        }
    }
}

macro_rules! codec_error {
    ($module:ident) => {
        impl From<$module::DecodeError> for Failure {
            fn from(err: $module::DecodeError) -> Self {
                use $module::DecodeError::*;
                match err {
                    Container(e) => e.into(),
                    Unsupported(
                        "mixed grid formats" | "mixed grid formats after tile transform",
                    ) => Self::MixedGrid,
                    Unsupported("mixed grid color signals") => Self::GridSignals,
                    Unsupported(_) | BackendUnavailable(_) => Self::UnsupportedFeature,
                    Invalid("unknown primaries") => Self::Signal(133),
                    Invalid("unknown transfer") => Self::Signal(134),
                    Invalid("unknown matrix") => Self::Signal(135),
                    Invalid("SPS and ispe dimensions") => Self::ImageSize,
                    Invalid("grid cancelled") => Self::Cancelled,
                    Invalid("grid plugin failed") => Self::GridPlugin,
                    Invalid(_) => Self::Invalid,
                    Limit => Self::Limit,
                    _ => Self::Decode,
                }
            }
        }
    };
}
codec_error!(heif_avif);
codec_error!(heif_heic);

pub(super) fn inspect(data: &[u8]) -> Result<(Info, Vec<u32>, Vec<u32>), Failure> {
    let ty = FileType::parse(data).map_err(|e| match e {
        ParseError::Truncated => Failure::Truncated,
        ParseError::ExpectedFileType => Failure::NoFileType,
        ParseError::InvalidSize => Failure::Invalid,
        ParseError::TooManyBrands => Failure::Limit,
    })?;
    if !std::iter::once(ty.major_brand)
        .chain(ty.compatible_brands())
        .any(|b| matches!(&b, b"avif" | b"avis" | b"mif1" | b"heic" | b"heix"))
        && !ty.hevc_movie(data)
    {
        return Err(Failure::Unsupported);
    }
    let index = parse_index(data)?;
    if index.primary_id() == 0 {
        return Ok((
            Info::unfinished_grid(0, (0, 0), false),
            Vec::new(),
            Vec::new(),
        ));
    }
    let primary = resolve(&index, index.primary_id())?;
    index.check_libheif_mask_counts()?;
    let ids = index.top_level_images().map(|item| item.id).collect();
    let images = index.images().map(|item| item.id).collect();
    Ok((primary, ids, images))
}

pub(super) fn parse_index(data: &[u8]) -> Result<ImageIndex<'_>, Failure> {
    match ImageIndex::parse_for_libheif(data) {
        Err(ItemError::Missing("required box")) if missing_primary_box(data)? => {
            Err(Failure::NoPrimaryBox)
        }
        result => result.map_err(Failure::from),
    }
}

// The shared parser deliberately reports a single error for missing boxes.
// Distinguish a missing primary selector in an image meta box for the C API.
fn missing_primary_box(data: &[u8]) -> Result<bool, Failure> {
    for entry in Boxes::new(data) {
        let meta = entry?;
        if &meta.kind != b"meta" {
            continue;
        }
        let mut pict = false;
        let mut items = false;
        let children = meta.payload.get(4..).ok_or(Failure::Truncated)?;
        for child in Boxes::new(children) {
            let child = child?;
            match &child.kind {
                b"hdlr" => pict = child.payload.get(8..12) == Some(b"pict"),
                b"iinf" => items = true,
                b"pitm" => return Ok(false),
                _ => {}
            }
        }
        if pict && items {
            return Ok(true);
        }
    }
    Ok(false)
}

pub(super) fn inspect_id(data: &[u8], id: u32) -> Result<Info, Failure> {
    let index = parse_index(data)?;
    if !index.item(id).is_some_and(|i| i.is_image && !i.protected) {
        return Err(Failure::NoItem);
    }
    resolve(&index, id)
}

// libheif queries the decoder configuration, not the optional pixi. Grids,
// identity and overlay images inherit the first input's depth.
fn coded_format(item: &PrimaryItem<'_>) -> Result<(Codec, i32, i32, i32), Failure> {
    // Accessing the item must not allocate a decoder or expose unchecked
    // bitstream sizes to a plugin. Diagnostics for a malformed elementary
    // stream belong to the decode call, even when its depth is unavailable.
    match &item.kind {
        b"vvc1" => {
            let cfg = item.vvc_config.ok_or(Failure::Invalid)?;
            let (bits, chroma) = heif_core::VvcEntry::parse(cfg)
                .map(|v| (i32::from(v.bit_depth()), i32::from(v.chroma())))
                .unwrap_or((-1, 99));
            Ok((
                Codec::Plugin(5),
                bits,
                if chroma == 0 { -1 } else { bits },
                chroma,
            ))
        }
        b"avc1" => {
            let cfg = item.avc_config.ok_or(Failure::Invalid)?;
            let (bits, chroma) = heif_core::AvcEntry::parse(cfg)
                .map(|v| (i32::from(v.bit_depth()), i32::from(v.chroma())))
                .unwrap_or((-1, 99));
            Ok((Codec::Plugin(2), bits, bits, chroma))
        }
        b"jpeg" => {
            let (bits, chroma) = crate::plugins::jpeg_format(item).unwrap_or((-1, 99));
            Ok((
                Codec::Plugin(3),
                bits,
                if chroma == 0 { -1 } else { bits },
                chroma,
            ))
        }
        b"j2k1" => {
            item.jpeg_config.ok_or(Failure::Invalid)?;
            let header = heif_core::jpeg2000::MainHeader::parse(&item.data).ok();
            let depth = |i| {
                header
                    .as_ref()
                    .and_then(|h| h.components.get(i))
                    .map_or(-1, |c: &heif_core::jpeg2000::Component| {
                        i32::from(c.precision)
                    })
            };
            let chroma = header
                .as_ref()
                .and_then(|h| h.chroma())
                .map_or(99, i32::from);
            Ok((Codec::Plugin(7), depth(0), depth(1), chroma))
        }
        b"av01" => {
            let config = item.av1_config.ok_or(Failure::Invalid)?;
            let flags = *config.get(2).ok_or(Failure::Truncated)?;
            let bits = match flags & 0x60 {
                0x60 => 12,
                0x40 => 10,
                _ => 8,
            };
            let chroma = if flags & 0x10 != 0 {
                0
            } else {
                match flags & 0x0c {
                    0x0c => 1,
                    0x08 => 2,
                    0 => 3,
                    _ => 99,
                }
            };
            Ok((Codec::Av1, bits, bits, chroma))
        }
        b"hvc1" => {
            let config = item.hevc_config.ok_or(Failure::Invalid)?;
            let bits = config.get(17..19).ok_or(Failure::Truncated)?;
            Ok((
                Codec::Hevc,
                i32::from(bits[0] & 7) + 8,
                i32::from(bits[1] & 7) + 8,
                i32::from(config[16] & 3),
            ))
        }
        _ => Err(Failure::UnsupportedFeature),
    }
}

fn overlay_format(canvas: &OverlayImage<'_>) -> Result<(Codec, i32, i32, i32), Failure> {
    let id = canvas.layers.first().ok_or(Failure::Invalid)?.id;
    if let Some(child) = canvas.nested(id) {
        return overlay_format(child);
    }
    let node = match canvas.derived(id) {
        Some(graph) => graph.nodes().first(),
        None => canvas.node(id),
    };
    let (codec, luma, _, _) = coded_format(&node.ok_or(Failure::Invalid)?.item)?;
    Ok((codec, luma, luma, 3))
}

// Read sequence signalling without decoding pixels. Neither Grid checks
// nor mini rewriting may guess which of several SPSs is selected.
pub(crate) fn coded_signal(item: &heif_core::PrimaryItem<'_>) -> Option<heif_core::Nclx> {
    if &item.kind == b"av01" {
        return heif_avif::sequence_signal(item);
    }
    let config = item.hevc_config?;
    let entry = heif_core::HevcEntry::parse(config).ok()?;
    let mut sets = entry.config_nals().iter().filter(|u| u[0] >> 1 == 33);
    let sps = sets.next()?;
    if sets.next().is_some() {
        return None;
    }
    heif_core::HevcSps::video_signal(&sps[2..], config[16] & 3, config[17] & 7).ok()?
}

fn resolve(index: &ImageIndex<'_>, id: u32) -> Result<Info, Failure> {
    let mut info = match describe(index, id) {
        Ok(info) => info,
        Err(e) => crate::composite::directory(index, id, e)?,
    };
    // Like the reference, allow metadata access to individual images.
    // Enforce derivation order at decode, independently of plugin choice.
    info.invalid_derivation |= index.validate_miaf_derivations(id).is_err();
    info.entry = index.item(id).copied();
    Ok(info)
}

pub(super) fn describe(index: &ImageIndex<'_>, id: u32) -> Result<Info, Failure> {
    let primary = id == index.primary_id();
    let kind = index.item(id).ok_or(Failure::NoItem)?.kind;
    if &kind == b"mski" {
        return crate::composite::directory(index, id, Failure::Invalid);
    }
    if index.uses_mask_codec(id) {
        let (stored, display, bits) = index.mask_geometry(id)?;
        let mut info = Info::unfinished_grid(id, display, primary);
        info.mask = true;
        info.composite = true;
        info.coded = &kind == b"mski";
        info.alpha = index.alpha_image_id(id)?.is_some();
        (info.ispe_width, info.ispe_height) = stored;
        info.preferred = (2, 0);
        info.luma = bits.into();
        return Ok(info);
    }
    let raw_grid = primary
        && &kind == b"grid"
        && index.references().any(|r| {
            r.from == id
                && &r.kind == b"dimg"
                && index.item(r.to).is_some_and(|t| &t.kind == b"unci")
        });
    if &kind == b"unci" || raw_grid {
        let (item, size) = if raw_grid {
            let grid = index.uncompressed_grid()?;
            (
                grid.tiles.into_iter().next().ok_or(Failure::Invalid)?,
                (grid.width, grid.height),
            )
        } else {
            let item = index.resolve(id)?;
            let size = (item.width, item.height);
            (item, size)
        };
        // Storage layout describes the ispe raster. A clean aperture or
        // orientation changes only its presentation, not the uncC packet.
        let (components, sampling) = item.uncompressed_raster().uncompressed_channels()?;
        let mut info = Info::unfinished_grid(id, size, primary);
        if !raw_grid && item.has_transform {
            (info.width, info.height) = index.region_transform(id, size)?.display_size();
        }
        info.unci = true;
        info.coded = !raw_grid;
        info.profile = item.color;
        let separate = if raw_grid {
            index.references().any(|r| {
                r.from == id && &r.kind == b"dimg" && index.auxiliary_images(r.to).next().is_some()
            })
        } else {
            index.alpha_image_id(id)?.is_some()
        };
        info.alpha = components.iter().any(|v| v.kind == 7) || separate;
        if separate && !raw_grid {
            let mask = index.alpha_image_id(id)?;
            info.premultiplied = index
                .references()
                .any(|r| r.from == id && r.kind == *b"prem" && Some(r.to) == mask);
        }
        info.composite = separate;
        info.preferred = crate::image::unci::format(&components, sampling);
        info.luma = components.first().map_or(-1, |c| c.depth.into());
        info.chroma = components.get(1).map_or(-1, |c| c.depth.into());
        return Ok(info);
    }
    let alpha_id = index.alpha_image_id(id)?;
    let premultiplied = alpha_id.is_some_and(|mask| {
        index
            .references()
            .any(|r| r.from == id && &r.kind == b"prem" && r.to == mask)
    });
    let mut avif_matrix = false;
    let mut profile = None;
    let mut identity = false;
    let mut mixed_grid = false;
    let mut irregular_grid = false;
    let mut grid_signal = None;
    let mut grid_profiles_differ = false;
    let mut plugin_grid = false;
    let (stored, display, format, alpha) = match &kind {
        b"tili" => {
            let layout = index.tiled_layout(id)?;
            profile = layout.template.color;
            identity = profile.is_some_and(|c| c.matrix == 0);
            (
                (layout.width, layout.height),
                layout.display_size,
                coded_format(&layout.template)?,
                alpha_id.is_some(),
            )
        }
        b"av01" | b"hvc1" | b"avc1" | b"vvc1" | b"jpeg" | b"j2k1" => {
            let item = index.resolve(id)?;
            profile = item.color;
            identity = item.color.is_some_and(|c| c.matrix == 0);
            avif_matrix = item
                .color
                .is_some_and(|c| matches!((c.matrix, c.primaries), (10, 9) | (12, 12)));
            let stored = (item.width, item.height);
            let (ops, at) = index.coded_transforms(id)?;
            let (pre, post) = ops.split_at_checked(at).ok_or(Failure::Invalid)?;
            let rotate = |(w, h), op: &Orientation| match op {
                Orientation::Rotate(1 | 3) => (h, w),
                _ => (w, h),
            };
            let mut size = pre.iter().fold(stored, rotate);
            // Preserve the raw directory so callers can inspect an oversized
            // ispe. Tiling checks the pixel budget before evaluating clap.
            if let Some(clap) = item
                .clean_aperture
                .filter(|_| size.0.max(size.1) <= 1 << 31)
            {
                let (_, _, width, height) = grid_crop(size.0, size.1, clap)?;
                size = (width, height);
            }
            (
                stored,
                post.iter().fold(size, rotate),
                coded_format(&item)?,
                alpha_id.is_some(),
            )
        }
        b"grid" if !index.is_nested_derived(id) => {
            // Probe the container before applying the codec's stricter
            // checks. Mixed layouts are reported by decode, not by open.
            let grid = if primary {
                let grid = index.primary_grid_directory()?;
                if let Err(e) = grid.tile_dimensions() {
                    let kind = grid.tiles.first().ok_or(Failure::Invalid)?.kind;
                    if !matches!(e, ItemError::Invalid("inconsistent grid tiles"))
                        || grid.tiles.iter().any(|t| t.kind != kind)
                    {
                        return Err(e.into());
                    }
                    // Short edge items from the upstream batch writer still
                    // have useful dimensions, references and readable tiles.
                    // Keep full-image and tile error stages distinct.
                    irregular_grid = true;
                }
                grid
            } else {
                index.selected_grid(id)?
            };
            identity = grid.color.is_some_and(|c| c.matrix == 0);
            let first = grid.tiles.first().ok_or(Failure::Invalid)?;
            profile = grid.color;
            // A single external decoder can service all packets of a
            // homogeneous flat grid. Never redirect a mixed graph to it.
            plugin_grid = matches!(&first.kind, b"hvc1" | b"av01")
                && grid.tiles.iter().all(|t| t.kind == first.kind)
                && (!grid.has_alpha
                    || alpha_id.is_some_and(|a| {
                        index.grid_inputs(a).is_ok_and(|(_, _, children)| {
                            children
                                .into_iter()
                                .all(|id| index.item(id).is_some_and(|i| i.kind == first.kind))
                        })
                    }));
            grid_profiles_differ = grid.tiles.iter().any(|t| t.color != first.color);
            if grid.color.is_some() {
                grid_signal = first.color.or_else(|| coded_signal(first));
            }
            // Alpha grid validation can fail before the color decoder obtains
            // the tile layout. Preserve libheif's more specific diagnostic.
            if grid.has_alpha && &first.kind == b"av01" {
                mixed_grid = matches!(
                    heif_avif::grid_format(&grid),
                    Err(heif_avif::DecodeError::Unsupported("mixed grid formats"))
                );
            }
            (
                (grid.width, grid.height),
                grid.display_dimensions()?,
                coded_format(first)?,
                grid.has_alpha,
            )
        }
        b"iovl" => {
            let canvas = index.selected_overlay_image(id)?;
            (
                (canvas.item.width, canvas.item.height),
                canvas.display_size,
                overlay_format(&canvas)?,
                alpha_id.is_some(),
            )
        }
        b"grid" | b"iden" => {
            let (graph, mask, _) = if primary {
                index.derived_primary_graphs()?
            } else {
                index.selected_derived_graphs(id)?
            };
            let root = graph.root();
            identity = root.item.color.is_some_and(|c| c.matrix == 0);
            let first = graph.nodes().first().ok_or(Failure::Invalid)?;
            (
                (root.item.width, root.item.height),
                root.display_size,
                coded_format(&first.item)?,
                mask.is_some(),
            )
        }
        _ => return Err(Failure::UnsupportedFeature),
    };
    let (codec, luma, chroma, sampling) = format;
    let overlay = &kind == b"iovl";
    // The preferred output for identity-matrix YCbCr is RGB. An
    // undefined request still exposes the decoder's actual plane order.
    let preferred = if sampling == 0 {
        (2, 0)
    } else if overlay || identity {
        (1, 3)
    } else {
        (0, sampling)
    };
    Ok(Info {
        id,
        entry: None,
        tiled: &kind == b"tili",
        unci: false,
        composite: false,
        mask: false,
        coded: matches!(
            &kind,
            b"av01" | b"hvc1" | b"avc1" | b"vvc1" | b"jpeg" | b"j2k1"
        ),
        profile,
        primary,
        codec,
        avif_matrix,
        mixed_grid,
        tile_alpha: &kind == b"grid" && alpha && alpha_id.is_none(),
        irregular_grid,
        grid_signal,
        grid_profiles_differ,
        plugin_grid,
        invalid_derivation: false,
        preferred,
        overlay,
        luma,
        chroma,
        alpha,
        premultiplied,
        width: display.0,
        height: display.1,
        // The AV1 decoder validates legacy alpha against the master, but
        // libheif reports no dimensions on a handle without an ispe box.
        inherited_size: !primary
            && &kind == b"av01"
            && index.item(id).is_some_and(|i| i.is_auxiliary)
            && !index
                .associated_properties(id)?
                .iter()
                .any(|p| &p.kind == b"ispe"),
        ispe_width: stored.0,
        ispe_height: stored.1,
    })
}

/// Try strict tile-to-RGB output only for a primary without coverage. The
/// grid worker limit is independent of the per-codec thread setting.
pub(super) fn strict_grid(
    data: &[u8],
    info: &Info,
    grid_threads: u32,
) -> Result<Option<Vec<u8>>, Failure> {
    if info.alpha || info.overlay || info.mixed_grid || info.luma != 8 {
        return Ok(None);
    }
    let workers = grid_threads.max(1);
    let image = match info.codec {
        Codec::Plugin(_) => return Ok(None),
        Codec::Av1 => heif_avif::decode_strict_grid_rgb8(data, info.id, workers)?,
        Codec::Hevc => heif_heic::decode_strict_grid_rgb8(data, info.id, workers)?,
    };
    let Some(image) = image else {
        return Ok(None);
    };
    if (image.width, image.height) != (info.width, info.height) {
        return Err(Failure::Invalid);
    }
    Ok(Some(image.rgb))
}

pub(super) fn rgb(data: &[u8], info: &Info, alpha: bool, threads: u32) -> Result<Vec<u8>, Failure> {
    use Codec::*;
    if info.mixed_grid {
        return Err(Failure::MixedGrid);
    }
    let precision = AlphaPrecision::Libheif;
    let (width, height, pixels) = if info.alpha {
        let image = match (info.codec, info.primary) {
            (Plugin(_), _) => return Err(Failure::UnsupportedFeature),
            (Av1, false) => heif_avif::decode_item_rgba_with_precision(data, info.id, precision)?,
            (Hevc, false) => heif_heic::decode_item_rgba_with_precision(data, info.id, precision)?,
            // AVIF's packed helper accepts 8-bit bases. For 10/12-bit bases
            // convert in the decoder callback before releasing either frame.
            // Libheif truncates high-depth coverage instead of rounding it.
            (Av1, true) if info.luma > 8 => heif_avif::with_decoded_alpha_planes_with_threads(
                data,
                threads,
                |color, mask, prem| color.to_rgba8_with_precision(Some(&mask), prem, precision),
            )??,
            (Av1, true) => {
                heif_avif::decode_rgba_with_threads_and_precision(data, threads, precision)?
            }
            (Hevc, true) => {
                heif_heic::decode_rgba_with_threads_and_precision(data, threads, precision)?
            }
        };
        (image.width, image.height, image.rgba)
    } else {
        let image = match (info.codec, info.primary) {
            (Plugin(_), _) => return Err(Failure::UnsupportedFeature),
            (Av1, true) if info.avif_matrix => {
                heif_avif::with_decoded_planes_with_threads(data, threads, |view| {
                    view.to_avif_rgb8()
                })??
            }
            (Av1, true) => heif_avif::decode_with_threads(data, threads)?,
            (Hevc, true) => heif_heic::decode_with_threads(data, threads)?,
            (Av1, false) => heif_avif::decode_item(data, info.id)?,
            (Hevc, false) => heif_heic::decode_item(data, info.id)?,
        };
        (image.width, image.height, image.rgb)
    };
    if (width, height) != (info.width, info.height) {
        return Err(Failure::Invalid);
    }
    let count = (width as usize)
        .checked_mul(height as usize)
        .ok_or(Failure::Limit)?;
    pack(pixels, count, info.alpha, alpha)
}

// Expand backwards and compact forwards, so the C image owns only the
// requested output. Never expose decoder padding or partial pixel rows.
fn pack(
    mut bytes: Vec<u8>,
    count: usize,
    source_alpha: bool,
    alpha: bool,
) -> Result<Vec<u8>, Failure> {
    let length = |a| {
        count
            .checked_mul(if a { 4 } else { 3 })
            .ok_or(Failure::Limit)
    };
    if bytes.len() != length(source_alpha)? {
        return Err(Failure::Decode);
    }
    match (source_alpha, alpha) {
        (false, true) => {
            bytes
                .try_reserve_exact(count)
                .map_err(|_| Failure::Memory)?;
            bytes.resize(length(true)?, 255);
            for i in (0..count).rev() {
                bytes.copy_within(i * 3..i * 3 + 3, i * 4);
                bytes[i * 4 + 3] = 255;
            }
        }
        (true, false) => {
            for i in 0..count {
                bytes.copy_within(i * 4..i * 4 + 3, i * 3);
            }
            bytes.truncate(length(false)?);
        }
        _ => (),
    }
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repacks_overlapping_rows_and_checks_the_source_extent() {
        let pixels = vec![1, 2, 3, 11, 12, 13, 21, 22, 23, 31, 32, 33];
        let mut rgba = pack(pixels.clone(), 4, false, true).unwrap();
        assert_eq!(
            rgba,
            [
                1, 2, 3, 255, 11, 12, 13, 255, 21, 22, 23, 255, 31, 32, 33, 255
            ]
        );
        rgba[3] = 0;
        rgba[11] = 127;
        assert_eq!(pack(rgba, 4, true, false).unwrap(), pixels);
        assert!(matches!(pack(pixels, 4, true, false), Err(Failure::Decode)));
        assert!(matches!(
            pack(vec![], usize::MAX, false, true),
            Err(Failure::Limit)
        ));
    }

    #[test]
    fn distinguish_missing_selector_from_other_missing_boxes() {
        let mut meta =
            b"\0\0\0(meta\0\0\0\0\0\0\0\x14hdlr\0\0\0\0\0\0\0\0pict\0\0\0\x08iinf".to_vec();
        assert!(missing_primary_box(&meta).unwrap());
        meta[36..40].copy_from_slice(b"pitm");
        assert!(!missing_primary_box(&meta).unwrap());
        assert!(matches!(
            missing_primary_box(&meta[..39]),
            Err(Failure::Truncated)
        ));
    }
}
