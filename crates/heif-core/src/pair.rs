// SPDX-License-Identifier: LGPL-3.0-or-later
//! Combine canonical single-image files without re-encoding their payloads.
use crate::ItemError::{Invalid, Limit, Unsupported};
use crate::boxes::{Reader, Result};
use crate::{BoxView, Boxes};

mod collection;
mod gain;
mod grid;
pub(crate) use grid::aligned as avif_grid_aligned;
#[cfg(test)]
pub(crate) use grid::overlay::descriptor as write_overlay;
mod items;
mod presentation;
pub use collection::{
    ImageCollection, mux_calibrated_image, mux_image_with_transforms, mux_images, mux_tiled,
    mux_tiled_alpha_with_properties, mux_tiled_volume, mux_tiled_with_alpha,
    mux_tiled_with_properties,
};
pub use gain::{
    mux_iso_gain_map, mux_iso_gain_map_grid, mux_iso_gain_map_grid_with_alpha,
    mux_iso_gain_map_grid_with_transforms, mux_iso_gain_map_with_alpha,
    mux_iso_gain_map_with_presentation,
};
pub use grid::{
    DerivedItem, GridTransform, GridView, OverlayInput, OverlayItem, mux_derived,
    mux_derived_with_apple_gain_map, mux_derived_with_auxiliaries, mux_derived_with_graphs,
    mux_derived_with_presentation, mux_derived_with_scaled_alpha, mux_grid, mux_grid_with_alpha,
    mux_grid_with_transforms, mux_overlay, mux_overlay_graph, mux_overlay_graph_with_alpha,
    mux_overlay_graph_with_icc,
};
pub use items::StillEdits;
pub use presentation::{IsoPresentation, IsoRenditionProperties};

const MAX_BYTES: usize = 256 << 20;
const HANDLER: &[u8] = b"\0\0\0\0\0\0\0\0pict\0\0\0\0\0\0\0\0\0\0\0\0\0";
const AV1_ALPHA: &[u8] = b"\0\0\0\0urn:mpeg:mpegB:cicp:systems:auxiliary:alpha\0";
const HEVC_ALPHA: &[u8] = b"\0\0\0\0urn:mpeg:hevc:2015:auxid:1\0";

// Accept only the layout emitted by SingleImage. In particular, skipping an
// unrecognised box or silently dropping a property could change the result.
fn expect(r: &mut Reader<'_>, bytes: &[u8]) -> Result<()> {
    if r.take(bytes.len())? != bytes {
        return Err(Unsupported("single image layout"));
    }
    Ok(())
}

fn child<'a>(r: &mut Reader<'a>, kind: &[u8; 4]) -> Result<&'a [u8]> {
    let size = r.uint(4)?.checked_sub(8).ok_or(Invalid("box size"))?;
    expect(r, kind)?;
    r.take(size)
}

// Return chroma format id and bit depth from the codec record, independently
// of the colour profile. Full-range 1/13/6 can describe all four layouts.
pub(super) fn config_layout(config: &[u8], av1: bool) -> Result<(u8, u8)> {
    if av1 {
        let [0x81, level, flags, 0] = *config else {
            return Err(Invalid("av1C format"));
        };
        let (chroma, base_profile) = match flags & !0x60 {
            0x1c => (0, 0),
            0x0c => (1, 0),
            // libaom's existing mux path uses 2 for the unsignalled
            // chroma position. The parsed rav1e header reports 0.
            0x08 | 0x0a => (2, 2),
            0x00 | 0x02 => (3, 1),
            _ => return Err(Invalid("av1C sampling")),
        };
        let (depth, profile) = match flags & 0x60 {
            0 => (8, base_profile),
            0x40 => (10, base_profile),
            0x60 => (12, 2),
            _ => return Err(Invalid("av1C depth")),
        };
        if level >> 5 != profile {
            return Err(Invalid("av1C profile"));
        }
        Ok((chroma, depth))
    } else {
        let mut r = Reader(config);
        let header = r.take(23)?;
        if header[0] != 1
            || header[16] & 0xfc != 0xfc
            || !matches!(header[17], 0xf8 | 0xfa | 0xfc)
            || header[18] != header[17]
            || header[21] & 3 != 3
            || header[22] != 3
        {
            return Err(Invalid("hvcC format"));
        }
        for kind in 32..=34 {
            expect(&mut r, &[0x40 | kind, 0, 1])?;
            let len = r.uint(2)?;
            if !r.take(len)?.starts_with(&[kind << 1, 1]) {
                return Err(Invalid("HEVC parameter set"));
            }
        }
        r.end()?;
        Ok((header[16] & 3, (header[17] & 7) + 8))
    }
}

// SingleImage pads to the right and bottom and places the clean aperture
// at the upper-left. No other transforms are accepted.
fn dimensions(ispe: &[u8], clap: Option<&[u8]>) -> Result<(u32, u32)> {
    let mut r = Reader(ispe);
    expect(&mut r, &[0; 4])?;
    let w = r.uint(4)? as u32;
    let h = r.uint(4)? as u32;
    r.end()?;
    if w == 0 || h == 0 || w.max(h) > i32::MAX as u32 {
        return Err(Invalid("image dimensions"));
    }
    let Some(clap) = clap else {
        return Ok((w, h));
    };
    let mut r = Reader(clap);
    let width = r.uint(4)? as u32;
    expect(&mut r, &1u32.to_be_bytes())?;
    let height = r.uint(4)? as u32;
    for field in [1, width.wrapping_sub(w), 2, height.wrapping_sub(h), 2] {
        expect(&mut r, &field.to_be_bytes())?;
    }
    r.end()?;
    if width == 0 || height == 0 || width > w || height > h || (width, height) == (w, h) {
        return Err(Invalid("image aperture"));
    }
    Ok((width, height))
}

const PLANAR: &[u8] = b"nclx\0\x01\0\x0d\0\x06\x80";

struct Fields<'a> {
    config: &'a [u8],
    colr: Option<&'a [u8]>,
    ispe: &'a [u8],
    clap: Option<&'a [u8]>,
    pixi: &'a [u8],
}

struct Layout {
    av1: bool,
    ftyp: &'static [u8],
    chroma: u8,
    depth: u8,
    planar: bool,
    visible: (u32, u32),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Profiles {
    Standard,
    Hdr10,
    Overlay { icc: bool },
}

impl Fields<'_> {
    fn layout(&self, av1: bool) -> Result<Layout> {
        self.layout_for(av1, Profiles::Standard)
    }

    fn cinema(&self) -> bool {
        matches!(
            self.colr,
            Some([
                b'n',
                b'c',
                b'l',
                b'x',
                0,
                11,
                0,
                17,
                0,
                1 | 5 | 6 | 9,
                0 | 128
            ])
        )
    }

    fn layout_for(&self, av1: bool, profiles: Profiles) -> Result<Layout> {
        let (chroma, depth) = config_layout(self.config, av1)?;
        let planar = match self.colr {
            Some(PLANAR) => true,
            Some(_)
                if profiles != Profiles::Standard
                    && self.cinema()
                    && chroma == 1
                    && matches!(depth, 8 | 10) =>
            {
                false
            }
            Some(b"nclx\0\x09\0\x10\0\x09\0" | b"nclx\0\x09\0\x12\0\x09\0")
                if profiles != Profiles::Standard && (chroma, depth) == (1, 10) =>
            {
                false
            }
            Some(b"nclx\0\x01\0\x0d\0\0\x80") if chroma == 3 && matches!(depth, 8 | 10) => false,
            // Overlay layers carry their own NCLX. Keep the restricted
            // collection, grid and gain-map writers on their existing lists.
            Some(
                [
                    b'n',
                    b'c',
                    b'l',
                    b'x',
                    0,
                    primary @ (1 | 2 | 9 | 11 | 12),
                    0,
                    trc @ (1 | 2 | 8 | 13 | 14 | 15 | 16 | 17 | 18),
                    0,
                    matrix @ (0 | 1 | 5 | 6 | 9),
                    0 | 128,
                ],
            ) if matches!(profiles, Profiles::Overlay { .. })
                && ((*primary != 2 && *trc != 2)
                    || matches!(profiles, Profiles::Overlay { icc: true }))
                && (*matrix != 0 || chroma == 3)
                && (*trc != 17 || *primary == 11)
                && (*trc != 18 || *primary == 9) =>
            {
                false
            }
            Some(_) => return Err(Unsupported("image pair colour profile")),
            None if (chroma, depth) == (1, 8) => false,
            None => return Err(Invalid("missing image pair colour profile")),
        };
        let (w, h) = dimensions(self.ispe, self.clap)?;
        let ftyp: &[u8] = if av1 {
            b"avif\0\0\0\0mif1avifmiaf"
        } else {
            let aligned = match chroma {
                1 => (w | h) & 1 == 0,
                2 => w & 1 == 0,
                _ => true,
            };
            crate::hevc_brand::Profile::for_image(self.config).ftyp(depth <= 10 && aligned)
        };
        let depths: &[u8] = if chroma == 0 {
            &[0, 0, 0, 0, 1, depth]
        } else {
            &[0, 0, 0, 0, 3, depth, depth, depth]
        };
        if self.pixi != depths {
            return Err(Invalid("image pair pixel depths"));
        }

        Ok(Layout {
            av1,
            ftyp,
            chroma,
            depth,
            planar,
            visible: (w, h),
        })
    }
}

struct Source<'a> {
    kind: [u8; 4],
    ipco: &'a [u8],
    associations: &'a [u8],
    fields: Fields<'a>,
    layout: Layout,
    packet: &'a [u8],
}

// Read the canonical container in lockstep. This ensures that the editor
// never loses an item, a data extent or an unrecognized metadata box.
struct Tables<'a> {
    ftyp: &'a [u8],
    count: usize,
    primary: u16,
    ipco: &'a [u8],
    refs: &'a [u8],
    loc: Reader<'a>,
    info: Reader<'a>,
    ipma: Reader<'a>,
    mdat: Reader<'a>,
    size: usize,
}

impl<'a> Tables<'a> {
    fn parse(file: &'a [u8]) -> Result<Self> {
        if file.len() > MAX_BYTES {
            return Err(Limit);
        }
        let mut root = Reader(file);
        let ftyp = child(&mut root, b"ftyp")?;
        let mut meta = Reader(child(&mut root, b"meta")?);
        let mdat = Reader(child(&mut root, b"mdat")?);
        root.end()?;
        expect(&mut meta, &[0; 4])?;
        if child(&mut meta, b"hdlr")? != HANDLER {
            return Err(Unsupported("image handler"));
        }
        let mut loc = Reader(child(&mut meta, b"iloc")?);
        expect(&mut loc, &[0, 0, 0, 0, 0x44, 0x40])?;
        let count = loc.uint(2)?;
        if count > crate::item::MAX_ITEMS {
            return Err(Limit);
        }
        let mut info = Reader(child(&mut meta, b"iinf")?);
        expect(&mut info, &[0; 4])?;
        expect(&mut info, &(count as u16).to_be_bytes())?;
        let mut pitm = Reader(child(&mut meta, b"pitm")?);
        expect(&mut pitm, &[0; 4])?;
        let primary = pitm.uint(2)? as u16;
        pitm.end()?;
        if primary == 0 || primary as usize > count {
            return Err(Invalid("primary image id"));
        }
        let mut iprp = Reader(child(&mut meta, b"iprp")?);
        let ipco = child(&mut iprp, b"ipco")?;
        let mut ipma = Reader(child(&mut iprp, b"ipma")?);
        iprp.end()?;
        expect(&mut ipma, &[0; 4])?;
        expect(&mut ipma, &(count as u32).to_be_bytes())?;
        let refs = if meta.0.is_empty() {
            &[][..]
        } else {
            let mut refs = Reader(child(&mut meta, b"iref")?);
            expect(&mut refs, &[0; 4])?;
            if refs.0.is_empty() {
                return Err(Invalid("empty reference table"));
            }
            refs.0
        };
        meta.end()?;
        Ok(Self {
            ftyp,
            count,
            primary,
            ipco,
            refs,
            loc,
            info,
            ipma,
            mdat,
            size: file.len(),
        })
    }

    fn take_item(&mut self, id: u16) -> Result<([u8; 4], &'a [u8], &'a [u8])> {
        let id = id.to_be_bytes();
        expect(&mut self.loc, &id)?;
        expect(&mut self.loc, &[0, 0])?;
        expect(
            &mut self.loc,
            &((self.size - self.mdat.0.len()) as u32).to_be_bytes(),
        )?;
        expect(&mut self.loc, &[0, 1, 0, 0, 0, 0])?;
        let packet = self.mdat.take(self.loc.uint(4)?)?;
        if packet.is_empty() {
            return Err(Invalid("empty image packet"));
        }
        let mut entry = Reader(child(&mut self.info, b"infe")?);
        expect(&mut entry, &[2, 0, 0, 0])?;
        expect(&mut entry, &id)?;
        expect(&mut entry, &[0, 0])?;
        let kind = entry.fourcc()?;
        if entry.0 != [0] || !matches!(&kind, b"av01" | b"hvc1") {
            return Err(Unsupported("image entry"));
        }
        expect(&mut self.ipma, &id)?;
        let fields = self.ipma.0;
        let n = self.ipma.uint(1)?;
        self.ipma.take(n)?;
        Ok((kind, packet, &fields[..=n]))
    }

    fn end(self) -> Result<()> {
        self.loc.end()?;
        self.info.end()?;
        self.ipma.end()?;
        self.mdat.end()
    }
}

impl<'a> Source<'a> {
    fn parse(file: &'a [u8]) -> Result<Self> {
        Self::parse_for(file, false)
    }

    fn parse_for(file: &'a [u8], allow_hdr10: bool) -> Result<Self> {
        Self::parse_profiles(
            file,
            if allow_hdr10 {
                Profiles::Hdr10
            } else {
                Profiles::Standard
            },
        )
    }

    fn parse_overlay(file: &'a [u8]) -> Result<Self> {
        Self::parse_overlay_with_icc(file, false)
    }

    fn parse_overlay_with_icc(file: &'a [u8], icc: bool) -> Result<Self> {
        Self::parse_profiles(file, Profiles::Overlay { icc })
    }

    fn parse_profiles(file: &'a [u8], profiles: Profiles) -> Result<Self> {
        let mut tables = Tables::parse(file)?;
        if tables.count != 1 || !tables.refs.is_empty() {
            return Err(Unsupported("single image layout"));
        }
        let (kind, packet, associations) = tables.take_item(1)?;
        let ipco = tables.ipco;
        let ftyp = tables.ftyp;
        tables.end()?;
        let av1 = &kind == b"av01";
        let mut props = Reader(ipco);
        let config = child(&mut props, if av1 { b"av1C" } else { b"hvcC" })?;

        let colr = if props.0.get(4..8) == Some(b"colr") {
            Some(child(&mut props, b"colr")?)
        } else {
            None
        };
        let ispe = child(&mut props, b"ispe")?;
        let clap = if props.0.get(4..8) == Some(b"clap") {
            Some(child(&mut props, b"clap")?)
        } else {
            None
        };
        let pixi = child(&mut props, b"pixi")?;
        let fields = Fields {
            config,
            colr,
            ispe,
            clap,
            pixi,
        };
        let layout = fields.layout_for(av1, profiles)?;
        if ftyp != layout.ftyp {
            return Err(Unsupported("single image brand"));
        }
        let has_profile = colr.is_some();
        props.end()?;

        let mut ipma = Reader(associations);
        let ispe_index = 2 + u8::from(has_profile);
        let count = ispe_index + 1 + u8::from(clap.is_some());
        expect(&mut ipma, &[count, 0x81])?;
        if has_profile {
            expect(&mut ipma, &[2])?;
        }
        expect(&mut ipma, &[ispe_index, count])?;
        if clap.is_some() {
            expect(&mut ipma, &[0x80 | (ispe_index + 1)])?;
        }
        ipma.end()?;
        Ok(Self {
            kind,
            ipco,
            associations,
            fields,
            layout,
            packet,
        })
    }
}

fn atom(out: &mut Vec<u8>, kind: &[u8; 4], body: impl FnOnce(&mut Vec<u8>)) {
    let pos = out.len();
    out.extend_from_slice(&[0; 4]);
    out.extend_from_slice(kind);
    body(out);
    let size = (out.len() - pos) as u32;
    out[pos..pos + 4].copy_from_slice(&size.to_be_bytes());
}

/// Combine a colour image with a full-range monochrome opacity plane.
/// Inputs must use the exact single-image layout of this crate's RGB8,
/// lossless GBR or full-range 1/13/6 planar encoders. Colour may be
/// monochrome, 4:2:0, 4:2:2 or 4:4:4. Both files must have the same
/// codec and visible dimensions. Padding, bit depth (8, 10 or 12) and compression
/// settings are independent. Only the auxiliary plane's 1/13/6 profile is removed.
/// This checks the container and configuration records without decoding.
/// Set `premultiplied` only if the colour samples were already multiplied
/// by opacity. No samples are changed. The output is limited to 256 MiB.
pub fn mux_alpha(color_file: &[u8], alpha_file: &[u8], premultiplied: bool) -> Result<Vec<u8>> {
    mux_pair(
        Source::parse(color_file)?,
        Source::parse(alpha_file)?,
        Relation::Alpha(premultiplied),
    )
}

/// Combine two independently encoded RGB8 images. The first file becomes
/// item 1, the second item 2. Select one of these IDs as the primary image.
/// Both files must use this crate's single-image layout, the same codec,
/// and the same sampling (lossy 4:2:0 or lossless GBR). Encoded dimensions,
/// apertures and payloads are preserved. Output is limited to 256 MiB.
pub fn mux_collection(first_file: &[u8], second_file: &[u8], primary_id: u32) -> Result<Vec<u8>> {
    if !matches!(primary_id, 1 | 2) {
        return Err(Invalid("primary image id"));
    }
    mux_pair(
        Source::parse(first_file)?,
        Source::parse(second_file)?,
        Relation::Collection(primary_id as u16),
    )
}

/// Attach an already encoded thumbnail (item 2) to a primary image (item 1).
/// Both visible dimensions must be strictly smaller. The caller supplies the
/// thumbnail pixels. Input layouts and limits are as for [`mux_collection`].
pub fn mux_thumbnail(color_file: &[u8], thumb_file: &[u8]) -> Result<Vec<u8>> {
    mux_pair(
        Source::parse(color_file)?,
        Source::parse(thumb_file)?,
        Relation::Thumbnail,
    )
}

#[derive(Clone, Copy)]
enum Relation {
    Alpha(bool),
    Collection(u16),
    Thumbnail,
}

// The first property table is retained verbatim. Each canonical input has
// at most five properties (config, optional colr, ispe, optional clap, pixi).
// New properties are appended in box order. Associations have their own
// order and carry essential flags, so remap those indices separately.
struct Extra<'a> {
    properties: [Option<BoxView<'a>>; 5],
    associations: [u8; 6],
}

impl<'a> Extra<'a> {
    fn merge(first: &Source<'_>, second: &Source<'a>, alpha: bool) -> Result<Self> {
        let mut properties = [None; 5];
        let mut indices = [0u8; 6];
        let mut last = first.associations[0];
        for (pos, prop) in Boxes::new(second.ipco).enumerate() {
            let prop = prop?;
            if alpha && &prop.kind == b"colr" {
                continue;
            }
            let mut shared = None;
            for (index, other) in Boxes::new(first.ipco).enumerate() {
                let other = other?;
                if prop.kind == other.kind && prop.payload == other.payload {
                    shared = Some(index as u8 + 1);
                    break;
                }
            }
            indices[pos + 1] = shared.unwrap_or_else(|| {
                properties[pos] = Some(prop);
                last += 1;
                last
            });
        }
        let mut associations = [0u8; 6];
        let mut n = 0;
        for &entry in &second.associations[1..] {
            let old = entry & 0x7f;
            if alpha && old == 2 {
                continue; // temporary monochrome colr
            }
            n += 1;
            associations[n] = (entry & 0x80) | indices[old as usize];
            if alpha && old == second.associations[0] {
                // Essential auxC follows pixi in association order, before clap.
                n += 1;
                associations[n] = 0x80 | (last + 1);
            }
        }
        associations[0] = n as u8;
        Ok(Self {
            properties,
            associations,
        })
    }
}

// A validated input has at most five associations. The alpha path replaces
// the temporary colr with auxC, so the same storage works for every output.
struct Image<'a, const N: usize = 6> {
    kind: [u8; 4],
    packet: &'a [u8],
    associations: [u16; N],
}

fn expand_association(id: u8) -> u16 {
    u16::from(id & 127) | (u16::from(id & 128) << 8)
}

impl<'a> Image<'a> {
    fn new(source: &Source<'a>) -> Self {
        let mut associations = [0; 6];
        for (to, &value) in associations.iter_mut().zip(source.associations) {
            *to = expand_association(value);
        }
        Self {
            kind: source.kind,
            packet: source.packet,
            associations,
        }
    }
}

impl<const N: usize> Image<'_, N> {
    fn associations(&self) -> &[u16] {
        &self.associations[1..=self.associations[0] as usize]
    }
}

fn mux_pair(first: Source<'_>, second: Source<'_>, pair: Relation) -> Result<Vec<u8>> {
    let alpha = matches!(pair, Relation::Alpha(_));
    if first.kind != second.kind
        || (!alpha
            && (first.layout.depth != second.layout.depth
                || first.layout.planar
                || second.layout.planar
                || first.layout.chroma != second.layout.chroma))
    {
        return Err(Invalid("image pair layout"));
    }
    let primary = match pair {
        Relation::Alpha(_) => {
            // dimensions() validates a top-left integral aperture on each
            // item. The two encoders may pad different right/bottom margins.
            if second.layout.chroma != 0 || first.layout.visible != second.layout.visible {
                return Err(Invalid("alpha pair layout"));
            }
            1
        }
        Relation::Thumbnail => {
            if second.layout.visible.0 >= first.layout.visible.0
                || second.layout.visible.1 >= first.layout.visible.1
            {
                return Err(Invalid("thumbnail dimensions"));
            }
            1
        }
        Relation::Collection(id) => id,
    };
    // libheif derives compatible brands from the selected primary. In
    // particular, odd 4:2:0 HEIC dimensions affect the miaf brand.
    let ftyp = if primary == 1 {
        first.layout.ftyp
    } else {
        second.layout.ftyp
    };
    let extra = Extra::merge(&first, &second, alpha)?;
    let aux = if &first.kind == b"av01" {
        AV1_ALPHA
    } else {
        HEVC_ALPHA
    };
    let properties_size = first.ipco.len()
        + extra
            .properties
            .iter()
            .flatten()
            .map(|p| 8 + p.payload.len())
            .sum::<usize>()
        + if alpha { 8 + aux.len() } else { 0 };
    let images = [
        Image::new(&first),
        Image {
            kind: second.kind,
            packet: second.packet,
            associations: extra.associations.map(expand_association),
        },
    ];
    let refs: &[Reference] = match pair {
        Relation::Collection(_) => &[],
        Relation::Thumbnail => &[(*b"thmb", 2, 1)],
        Relation::Alpha(false) => &[(*b"auxl", 2, 1)],
        Relation::Alpha(true) => &[(*b"auxl", 2, 1), (*b"prem", 1, 2)],
    };
    write_images(
        ftyp,
        ItemTable {
            kind: &first.kind,
            primary,
            refs,
            edits: &StillEdits::default(),
        },
        &images,
        properties_size,
        |out| {
            out.extend_from_slice(first.ipco);
            for property in extra.properties.iter().flatten() {
                atom(out, &property.kind, |out| {
                    out.extend_from_slice(property.payload)
                });
            }
            if alpha {
                atom(out, b"auxC", |out| {
                    out.extend_from_slice(aux);
                });
            }
        },
    )
}

/// A validated still prefix with item offsets relocated for the movie brands.
/// The movie writer appends its track samples to the same media box.
pub struct SequenceCover {
    pub(crate) bytes: Vec<u8>,
    pub(crate) mdat: usize,
    pub(crate) av1: bool,
}

impl SequenceCover {
    /// Accept an independent still or a same-codec collection. Keep
    /// item IDs, properties, transforms, Alpha and derived inputs intact.
    /// The compressed streams themselves are not decoded.
    pub fn parse(file: &[u8]) -> Result<Self> {
        if file.len() > MAX_BYTES {
            return Err(Limit);
        }
        // Normalize mixed idat/mdat grids before calculating movie offsets.
        // The cover writer still validates every layer and base relation.
        let prepared;
        let initial = crate::ImageIndex::parse(file)?;
        let groups = initial.pyramids()?;
        let file = if groups.is_empty() {
            file
        } else {
            prepared = crate::RegionWriter::new(file)?.write()?;
            &prepared
        };
        let mut src = Reader(file);
        let brands = child(&mut src, b"ftyp")?;
        let major = brands.get(..4).ok_or(Invalid("still brand"))?;
        let av1 = match major {
            b"avif" => true,
            b"heic" | b"heix" => false,
            // A primary Grid can use a generic HEIF brand. Infer the
            // codec only for a validated pyramid and check every coded
            // member, including hidden tiles, against that choice below.
            b"mif1" if !groups.is_empty() => initial
                .items()
                .iter()
                .find(|i| matches!(&i.kind, b"av01" | b"hvc1"))
                .map(|i| &i.kind == b"av01")
                .ok_or(Invalid("pyramid codec"))?,
            _ => return Err(Unsupported("cover codec")),
        };
        let meta = child(&mut src, b"meta")?;
        let media = child(&mut src, b"mdat")?;
        src.end()?;
        let index = crate::ImageIndex::parse(file)?;
        let id = index.primary_id();
        let codec = if av1 { b"av01" } else { b"hvc1" };
        let visible = index.top_level_images().count();
        if visible == 0
            || !index.item(id).is_some_and(|i| i.is_top_level())
            || index.items().iter().any(|i| {
                i.protected || (&i.kind != codec && !matches!(&i.kind, b"grid" | b"iden" | b"iovl"))
            })
        {
            return Err(Unsupported("cover item layout"));
        }
        if !groups.is_empty() {
            Self::validate_pyramids(&index, codec, &groups)?;
        } else if visible > 1
            || (index.items().iter().all(|i| &i.kind == codec)
                && index.depth_image_id(id)?.is_some())
        {
            // Check every item and relationship, including non-primary pairs.
            ImageCollection::from_file(file)?;
        } else if index.item(id).is_some_and(|i| &i.kind == b"iovl") {
            index.overlay_image(id)?;
        } else {
            index.derived_primary_graphs()?;
        }

        // Canonical item writers use one local extent per data-bearing
        // item, with either a base offset or an absolute extent offset.
        let mut bytes = Vec::new();
        bytes
            .try_reserve_exact(36 + 8 + meta.len() + 8 + media.len())
            .map_err(|_| Limit)?;
        atom(&mut bytes, b"ftyp", |out| {
            out.extend_from_slice(b"    \0\0\0\0msf1isom    mif1");
            let still = if major == b"mif1"
                && brands
                    .get(8..)
                    .is_some_and(|tail| tail.chunks_exact(4).any(|b| b == b"miaf"))
            {
                b"miaf"
            } else {
                major
            };
            out.extend_from_slice(still);
        });
        let payload = bytes.len() + 8;
        atom(&mut bytes, b"meta", |out| out.extend_from_slice(meta));
        let mdat = bytes.len();
        let mut iloc = None;
        for b in Boxes::new(meta.get(4..).ok_or(Invalid("cover meta"))?) {
            let b = b?;
            if &b.kind == b"iloc" && iloc.replace(b).is_some() {
                return Err(Invalid("duplicate cover locations"));
            }
        }
        let b = iloc.ok_or(Invalid("missing cover locations"))?;
        let begin = payload + 4 + b.payload_offset;
        let mut r = Reader(b.payload);
        expect(&mut r, &[0; 4])?;
        let base = match r.uint(2)? {
            0x4440 => true,
            0x4400 => false,
            _ => return Err(Unsupported("cover offsets")),
        };
        let count = r.uint(2)?;
        let old_start = file.len() - media.len();
        let mut offset = old_start;
        for _ in 0..count {
            r.take(2)?;
            expect(&mut r, &[0, 0])?;
            if !base {
                expect(&mut r, &[0, 1])?;
            }
            let pos = begin + b.payload.len() - r.0.len();
            if r.uint(4)? != offset {
                return Err(Invalid("cover media offset"));
            }
            bytes[pos..pos + 4]
                .copy_from_slice(&((mdat + 8 + (offset - old_start)) as u32).to_be_bytes());
            if base {
                expect(&mut r, &[0, 1, 0, 0, 0, 0])?;
            }
            let len = r.uint(4)?;
            if len == 0 || len > file.len() - offset {
                return Err(Invalid("cover extent"));
            }
            offset += len;
        }
        r.end()?;
        if offset != file.len() {
            return Err(Invalid("unreferenced cover data"));
        }
        atom(&mut bytes, b"mdat", |out| out.extend_from_slice(media));
        Ok(Self { bytes, mdat, av1 })
    }

    fn validate_pyramids(
        index: &crate::ImageIndex<'_>,
        codec: &[u8; 4],
        groups: &[crate::Pyramid],
    ) -> Result<()> {
        use std::collections::BTreeSet;
        let mut seen = BTreeSet::new();
        let mut expected = BTreeSet::new();
        for group in groups {
            let base = group.layers.last().ok_or(Invalid("empty pyramid"))?.id;
            let (_, size, _) = index.directory_geometry(base)?;
            let mut previous = (0, 0);
            for layer in &group.layers {
                let id = layer.id;
                let item = index.item(id).ok_or(Invalid("pyramid layer"))?;
                if !seen.insert(id) || !item.is_top_level() {
                    return Err(Invalid("pyramid member"));
                }
                let (_, dimensions, _) = index.directory_geometry(id)?;
                if dimensions.0 == 0
                    || dimensions.1 == 0
                    || dimensions.0 < previous.0
                    || dimensions.1 < previous.1
                    || size.0 / dimensions.0 != u32::from(layer.binning)
                {
                    return Err(Invalid("pyramid scale"));
                }
                previous = dimensions;
                let (rows, columns) = if &item.kind == codec {
                    index.resolve(id)?;
                    (1, 1)
                } else if &item.kind == b"grid" {
                    let grid = index.selected_grid(id)?;
                    for tile in &grid.tiles {
                        if &tile.kind != codec || index.item(tile.id).is_none_or(|v| !v.hidden) {
                            return Err(Unsupported("pyramid tile"));
                        }
                        seen.insert(tile.id);
                        expected.insert((*b"dimg", id, tile.id));
                    }
                    (grid.rows, grid.columns)
                } else {
                    return Err(Unsupported("pyramid layer type"));
                };
                if (layer.rows, layer.columns) != (rows, columns) {
                    return Err(Invalid("pyramid tiling"));
                }
                if id != base {
                    expected.insert((*b"base", id, base));
                }
            }
        }
        for edge in index.references() {
            if !expected.remove(&(edge.kind, edge.from, edge.to)) {
                return Err(Unsupported("pyramid cover reference"));
            }
        }
        if !expected.is_empty() || seen.len() != index.items().len() {
            return Err(Invalid("pyramid cover"));
        }
        Ok(())
    }

    /// True for AVIF, false for HEIC.
    pub fn is_avif(&self) -> bool {
        self.av1
    }
}

// The pair fast path and the general collection share the container writer.
// All sizes, item IDs and absolute offsets are known before allocating mdat.
type Reference = ([u8; 4], u16, u16);

struct ItemTable<'a> {
    kind: &'a [u8; 4],
    primary: u16,
    refs: &'a [Reference],
    edits: &'a StillEdits,
}

fn write_images<const N: usize>(
    ftyp: &[u8],
    table: ItemTable<'_>,
    images: &[Image<'_, N>],
    properties_size: usize,
    write_properties: impl FnOnce(&mut Vec<u8>),
) -> Result<Vec<u8>> {
    let ItemTable {
        kind,
        primary,
        refs,
        edits,
    } = table;
    edits.check(images.len(), refs)?;
    let av1 = kind == b"av01";
    let tone = edits.tone.map(|(id, _, _)| id);
    let ftyp = if tone.is_some() {
        if av1 {
            &b"avif\0\0\0\0mif1aviftmap"[..]
        } else if ftyp.starts_with(b"heix") {
            b"heix\0\0\0\0mif1heixtmap"
        } else {
            b"heic\0\0\0\0mif1heictmap"
        }
    } else {
        edits.brands(ftyp)
    };
    let ftyp = edits.file_type.as_ref().map_or(ftyp, |b| &b[8..]);
    let alternative = tone.filter(|_| av1);
    let reference_size = if refs.is_empty() && edits.refs.is_empty() {
        0
    } else {
        12 + 14 * refs.len()
            + edits
                .refs
                .iter()
                .map(|g| 12 + 2 * g.to.len())
                .sum::<usize>()
    };
    let last = u16::try_from(images.len()).map_err(|_| Limit)?;
    let item_ids = || (1..=last).filter(|id| !edits.tracks.contains(id));
    let entries = || {
        (1..=last)
            .zip(images)
            .filter(|(id, _)| !edits.tracks.contains(id))
    };
    let count = last - edits.reserved_tracks() as u16;
    // At most 100 properties (each hvcC has three u16-length parameter
    // sets) and 1000 short item records. Only packet sums can exceed u32.
    // libheif stores Grid and overlay descriptors inside meta/idat. Their
    // extent offsets are relative to idat, while packets keep absolute offsets.
    let idat_size = edits
        .canvases
        .iter()
        .map(|id| edits.items[id].data.len())
        .sum::<usize>();
    let has_idat = idat_size != 0;
    let iloc = 16 + (18 + 2 * usize::from(has_idat)) * usize::from(count);
    let iinf = 14
        + 21 * usize::from(count)
        + edits.names.values().map(|n| n.len()).sum::<usize>()
        + edits.items.values().map(|i| i.fields.len()).sum::<usize>();
    let wide = images
        .iter()
        .flat_map(|i| i.associations())
        .any(|&v| v & 0x7fff > 127);
    let ipma = 16
        + images
            .iter()
            .filter(|i| i.associations[0] != 0)
            .map(|i| 3 + i.associations().len() * (1 + usize::from(wide)))
            .sum::<usize>();
    let iprp = 8 + 8 + properties_size + ipma;
    let group_bytes = 28 * usize::from(alternative.is_some())
        + edits
            .pyramids
            .iter()
            .map(|p| 24 + 10 * p.layers.len())
            .sum::<usize>();
    let meta = 12
        + 8
        + HANDLER.len()
        + iloc
        + iinf
        + 14
        + iprp
        + reference_size
        + group_bytes
        + 8 * usize::from(group_bytes > 0);
    let start = 8 + ftyp.len() + meta + 8 + if has_idat { 8 + idat_size } else { 0 };
    let mut size = start - idat_size;
    for image in images {
        size = size.checked_add(image.packet.len()).ok_or(Limit)?;
        if size > MAX_BYTES {
            return Err(Limit);
        }
    }
    let mut out = Vec::new();
    out.try_reserve_exact(size).map_err(|_| Limit)?;
    atom(&mut out, b"ftyp", |out| out.extend_from_slice(ftyp));
    atom(&mut out, b"meta", |out| {
        out.extend_from_slice(&[0; 4]);
        atom(out, b"hdlr", |out| out.extend_from_slice(HANDLER));
        if has_idat {
            atom(out, b"idat", |out| {
                for id in &edits.canvases {
                    out.extend_from_slice(&edits.items[id].data);
                }
            });
        }
        atom(out, b"iloc", |out| {
            out.extend_from_slice(&[u8::from(has_idat), 0, 0, 0, 0x44, 0x40]);
            out.extend_from_slice(&count.to_be_bytes());
            let mut offsets = [start, 0];
            for (id, image) in entries() {
                let packet = image.packet;
                let method = usize::from(edits.canvases.contains(&id));
                out.extend_from_slice(&id.to_be_bytes());
                if has_idat {
                    out.extend_from_slice(&[0, method as u8]);
                }
                out.extend_from_slice(&[0, 0]);
                out.extend_from_slice(&(offsets[method] as u32).to_be_bytes());
                out.extend_from_slice(&[0, 1, 0, 0, 0, 0]);
                out.extend_from_slice(&(packet.len() as u32).to_be_bytes());
                offsets[method] += packet.len();
            }
        });
        atom(out, b"iinf", |out| {
            out.extend_from_slice(&[0; 4]);
            out.extend_from_slice(&count.to_be_bytes());
            for id in item_ids() {
                atom(out, b"infe", |out| {
                    let extra = edits.items.get(&id);
                    let hidden = edits.hidden.contains(&id)
                        || (extra.is_some()
                            && id != primary
                            && !edits.canvases.contains(&id)
                            && Some(id) != alternative);
                    out.extend_from_slice(&[2, 0, 0, u8::from(hidden)]);
                    out.extend_from_slice(&id.to_be_bytes());
                    out.extend_from_slice(&[0, 0]);
                    out.extend_from_slice(&images[id as usize - 1].kind);
                    if let Some(name) = edits.names.get(&id) {
                        out.extend_from_slice(name);
                    }
                    out.push(0);
                    if let Some(item) = extra {
                        out.extend_from_slice(&item.fields);
                    }
                });
            }
        });
        atom(out, b"pitm", |out| {
            out.extend_from_slice(&[0; 4]);
            out.extend_from_slice(&primary.to_be_bytes());
        });
        atom(out, b"iprp", |out| {
            atom(out, b"ipco", write_properties);
            atom(out, b"ipma", |out| {
                out.extend_from_slice(&[0, 0, 0, u8::from(wide)]);
                let active = images.iter().filter(|i| i.associations[0] != 0).count() as u32;
                out.extend_from_slice(&active.to_be_bytes());
                for (id, image) in entries() {
                    if image.associations[0] == 0 {
                        continue;
                    }
                    out.extend_from_slice(&id.to_be_bytes());
                    out.push(image.associations[0] as u8);
                    for &field in image.associations() {
                        if wide {
                            out.extend_from_slice(&field.to_be_bytes());
                        } else {
                            out.push((field | ((field & 0x8000) >> 8)) as u8);
                        }
                    }
                }
            });
        });
        if reference_size != 0 {
            atom(out, b"iref", |out| {
                out.extend_from_slice(&[0; 4]);
                let mut pending = refs.iter().peekable();
                let mut write = |kind: &[u8; 4], from: u16, targets: &[u16]| {
                    atom(out, kind, |out| {
                        out.extend_from_slice(&from.to_be_bytes());
                        out.extend_from_slice(&(targets.len() as u16).to_be_bytes());
                        for t in targets {
                            out.extend_from_slice(&t.to_be_bytes());
                        }
                    })
                };
                for g in &edits.refs {
                    while let Some((kind, from, to)) =
                        pending.next_if(|(_, a, b)| *a <= g.through && *b <= g.through)
                    {
                        write(kind, *from, std::slice::from_ref(to));
                    }
                    write(&g.kind, g.from, &g.to);
                }
                for (kind, from, to) in pending {
                    write(kind, *from, std::slice::from_ref(to));
                }
            });
        }
        if group_bytes > 0 {
            atom(out, b"grpl", |out| {
                if let Some(id) = alternative {
                    atom(out, b"altr", |out| {
                        for value in [0, u32::from(last) + 1, 2, u32::from(id), u32::from(primary)]
                        {
                            out.extend_from_slice(&value.to_be_bytes());
                        }
                    });
                }
                for group in &edits.pyramids {
                    atom(out, b"pymd", |out| {
                        for value in [0, group.id, group.layers.len() as u32] {
                            out.extend(value.to_be_bytes());
                        }
                        for layer in &group.layers {
                            out.extend(layer.id.to_be_bytes());
                        }
                        out.extend(group.tile_width.to_be_bytes());
                        out.extend(group.tile_height.to_be_bytes());
                        for layer in &group.layers {
                            out.extend(layer.binning.to_be_bytes());
                            out.extend(((layer.rows - 1) as u16).to_be_bytes());
                            out.extend(((layer.columns - 1) as u16).to_be_bytes());
                        }
                    });
                }
            });
        }
    });
    atom(&mut out, b"mdat", |out| {
        for (id, image) in entries() {
            if !edits.canvases.contains(&id) {
                out.extend_from_slice(image.packet);
            }
        }
    });
    debug_assert_eq!(out.len(), size);
    Ok(out)
}
