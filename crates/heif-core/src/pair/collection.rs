// SPDX-License-Identifier: LGPL-3.0-or-later
use std::collections::HashMap;

use super::{
    BoxView, Boxes, Image, Invalid, Limit, Relation, Result, Source, atom, mux_pair, write_images,
};
use crate::item::{MAX_ITEMS, MAX_PROPERTIES};

// Version 0 item IDs fit u16. The high bit of each narrow ipma entry is
// reserved for the essential flag, leaving seven bits for the property ID.
const _: () = assert!(MAX_ITEMS <= u16::MAX as usize && MAX_PROPERTIES <= 127);

/// Combine 1 to 1000 independently encoded opaque images into one
/// image collection without decoding or re-encoding the packets.
///
/// Item IDs start at 1 in input order. The selected primary image supplies
/// the file brands. Use this crate's canonical single-image files, either
/// RGB8 as in [`super::mux_collection`] or full-range 1/13/6 planar images with
/// monochrome, 4:2:0, 4:2:2 or 4:4:4 sampling at 8, 10 or 12 bits.
/// Every input must have the same codec, sampling, bit depth and colour
/// profile. Dimensions, clean apertures and compressed data may differ.
/// A single input is validated and returned byte-for-byte.
///
/// The output must fit in 256 MiB and contain at most 100 distinct image
/// properties, shared across all items by type and complete payload.
pub fn mux_images(files: &[&[u8]], primary_id: u32) -> Result<Vec<u8>> {
    if files.len() > MAX_ITEMS {
        return Err(Limit);
    }
    if primary_id == 0 || primary_id > files.len() as u32 {
        return Err(Invalid("primary image id"));
    }
    let first = Source::parse(files[0])?;
    if files.len() == 2 && !first.planar {
        return mux_pair(
            first,
            Source::parse(files[1])?,
            Relation::Collection(primary_id as u16),
        );
    }
    if files.len() == 1 {
        let mut out = Vec::new();
        out.try_reserve_exact(files[0].len()).map_err(|_| Limit)?;
        out.extend_from_slice(files[0]);
        return Ok(out);
    }

    let mut ftyp = first.ftyp;
    let mut properties = Properties::default();
    let mut images = Vec::new();
    images.try_reserve_exact(files.len()).map_err(|_| Limit)?;
    images.push(properties.add(&first)?);
    for (id, file) in (2..).zip(&files[1..]) {
        let source = Source::parse(file)?;
        // Source::parse accepts only 1/13/6 for planar inputs. For RGB8
        // the sampling distinguishes implicit 4:2:0 from 1/13/0 GBR.
        if source.kind != first.kind
            || source.chroma != first.chroma
            || source.depth != first.depth
            || source.planar != first.planar
        {
            return Err(Invalid("image collection layout"));
        }
        if id == primary_id {
            ftyp = source.ftyp;
        }
        images.push(properties.add(&source)?);
    }

    let size = properties.ordered.iter().map(|p| 8 + p.payload.len()).sum();
    write_images(
        ftyp,
        &first.kind,
        Relation::Collection(primary_id as u16),
        &images,
        size,
        |out| {
            for p in properties.ordered {
                atom(out, &p.kind, |out| out.extend_from_slice(p.payload));
            }
        },
    )
}

// A hash lookup avoids repeatedly comparing long HEVC parameter sets.
// Keep a separate list in first-seen order for deterministic ipco output.
#[derive(Default)]
struct Properties<'a> {
    ordered: Vec<BoxView<'a>>,
    indices: HashMap<([u8; 4], &'a [u8]), u8>,
}

impl<'a> Properties<'a> {
    fn intern(&mut self, property: BoxView<'a>) -> Result<u8> {
        let key = (property.kind, property.payload);
        if let Some(&id) = self.indices.get(&key) {
            return Ok(id);
        }
        if self.ordered.len() == MAX_PROPERTIES {
            return Err(Limit);
        }
        self.ordered.try_reserve(1).map_err(|_| Limit)?;
        self.indices.try_reserve(1).map_err(|_| Limit)?;
        self.ordered.push(property);
        let id = self.ordered.len() as u8;
        self.indices.insert(key, id);
        Ok(id)
    }

    fn add(&mut self, source: &Source<'a>) -> Result<Image<'a>> {
        // Source::parse checked the five-property bound and every local
        // association. A clap is stored before pixi but associated last.
        let mut indices = [0; 6];
        for (i, property) in Boxes::new(source.ipco).enumerate() {
            indices[i + 1] = self.intern(property?)?;
        }
        let mut image = Image::new(source);
        for field in &mut image.associations[1..source.associations.len()] {
            *field = (*field & 0x80) | indices[usize::from(*field & 0x7f)];
        }
        Ok(image)
    }
}
