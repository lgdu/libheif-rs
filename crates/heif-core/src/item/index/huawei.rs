// SPDX-License-Identifier: LGPL-3.0-or-later
//! Narrow recovery of the two image inputs of an uncalibrated Huawei
//! tone map. The provisional index never escapes this module.
use super::super::{
    Error, Grid, ImageIndex, MAX_ITEM_BYTES, Nclx, PrimaryItem, Reader, Result,
    diagnostics::{metadata_prefix, uncalibrated_vivid},
    item_data, required, visit_associations, visit_items,
};

/// Inputs of the Huawei dual-layer layout with five missing denominators.
/// Both images have been resolved and bounds-checked. The headroom is
/// readable independently of the missing gain curve. No curve is inferred.
#[derive(Debug)]
pub struct HuaweiGainMap<'a> {
    pub base: Grid<'a>,
    pub image: PrimaryItem<'a>,
    pub tmap_id: u32,
    /// Log2 of the alternate-to-base reference white ratio.
    pub alternate_hdr_headroom: f64,
}

const BAD: Error = Error::Unsupported("Huawei gain map layout");
const AUX: [&[u8]; 4] = [b"linearhmap", b"depthmap", b"unrefocusmap", b"fragmentmap"];

// Match the complete affected profile, including both opaque MIME items.
// An essential rloc positions the fragment within the main image. It is
// irrelevant to reading the main image itself, never to decoding the fragment.
fn auxiliaries(index: &mut ImageIndex<'_>, tmap: u32, gain: u32) -> Result<(u32, u32)> {
    let mut ids = [0u32; 4];
    let mut used = 0;
    visit_associations(required(index.meta, b"iprp")?, |id, a| {
        let Some(item) = index.item(id) else {
            return Err(BAD);
        };
        if !item.is_auxiliary {
            return Ok(());
        }
        let mut role = None;
        let mut located = false;
        let mut fields = Reader(a.fields);
        let mask = 1 << (a.bytes * 8 - 1);
        while !fields.0.is_empty() {
            let n = fields.uint(a.bytes)? & (mask - 1);
            let p = a
                .props
                .get(n.checked_sub(1).ok_or(BAD)?)
                .and_then(|p| *p)
                .ok_or(BAD)?;
            match &p.kind {
                b"auxC" if role.is_none() => {
                    let label = p
                        .payload
                        .strip_prefix(b"\0\0\0\0urn:com:huawei:photo:5:0:0:aux:")
                        .and_then(|s| s.strip_suffix(b"\0"))
                        .ok_or(BAD)?;
                    role = Some(AUX.iter().position(|&k| k == label).ok_or(BAD)?);
                }
                b"rloc" if !located && p.payload.len() == 12 && p.payload.starts_with(&[0; 4]) => {
                    located = true
                }
                b"ispe" | b"hvcC" | b"pixi" => (),
                _ => return Err(BAD),
            }
        }
        let k = role.ok_or(BAD)?;
        if ids[k] != 0
            || (k == 3) != located
            || item.protected
            || !item.hidden
            || item.kind != if k < 2 { *b"mime" } else { *b"hvc1" }
        {
            return Err(BAD);
        }
        ids[k] = id;
        Ok(())
    })?;
    if ids.contains(&0) {
        return Err(BAD);
    }
    visit_items(required(index.meta, b"iinf")?, |_, _, id, mut r| {
        if let Some(k) = ids[..2].iter().position(|v| *v as usize == id) {
            r.take(6)?;
            if r.0
                != [
                    b"HighBit\0image/vnd.huawei\0\0".as_slice(),
                    b"DepthP\0image/vnd.huawei\0\0",
                ][k]
            {
                return Err(BAD);
            }
        }
        Ok(())
    })?;
    for e in index.references() {
        if &e.kind == b"auxl" {
            let k = ids.iter().position(|&v| v == e.from).ok_or(BAD)?;
            if e.to != index.primary_id() || used & (1 << k) != 0 {
                return Err(BAD);
            }
            used |= 1 << k;
        } else if ids.contains(&e.from)
            || ids.contains(&e.to)
            || e.from == gain
            || (e.to == gain && (e.from != tmap || &e.kind != b"dimg"))
            || (e.from == tmap && &e.kind != b"dimg")
            || (e.to == tmap && &e.kind != b"cdsc")
            || matches!(&e.kind, b"prem" | b"base")
        {
            return Err(BAD);
        }
    }
    if used != 15 {
        return Err(BAD);
    }
    // All four edges refer exclusively to unused vendor sidecars.
    index.groups.retain(|g| &g.kind != b"auxl");
    let alt = PrimaryItem::from_properties(index.meta, tmap, *b"tmap", None)?;
    if alt.has_transform
        || alt.pixel_depths != Some(&[10, 10, 10])
        || alt.color
            != Some(Nclx {
                primaries: 9,
                transfer: 18,
                matrix: 9,
                full_range: false,
            })
    {
        return Err(BAD);
    }
    Ok((alt.width, alt.height))
}

impl<'a> HuaweiGainMap<'a> {
    /// Opt in to the observed Mate 70 Pro layout. The final unframed
    /// bytes, if any, can never supply an item extent. Valid ISO tone
    /// maps and other malformed variants do not enter this path.
    pub fn parse(file: &'a [u8]) -> Result<Self> {
        let prefix = metadata_prefix(file)?;
        let (mut index, mime) = ImageIndex::diagnostic_index(prefix)?;
        let (tmap_id, gain) = index.tmap_pair()?.ok_or(BAD)?;
        let info = index.item(gain).ok_or(BAD)?;
        if mime != 2
            || &info.kind != b"hvc1"
            || info.protected
            || !info.hidden
            || info.is_auxiliary
            || info.is_thumbnail
        {
            return Err(BAD);
        }
        let data = item_data(prefix, index.meta, tmap_id as usize, 62)?;
        let mut r = Reader(&data);
        if r.take(6)? != [0, 0, 0, 0, 0, 0x40] || r.uint(4)? != 0 || r.uint(4)? == 0 {
            return Err(BAD);
        }
        let n = r.uint(4)? as u64;
        let d = r.uint(4)? as u64;
        if n == 0 || n > 7 * d {
            return Err(BAD);
        }
        // These are fingerprints of damaged fields, not coefficients.
        for observed in [0, 2, 1, 0, 0] {
            if r.uint(4)? != observed || r.uint(4)? != 0 {
                return Err(BAD);
            }
        }
        r.end()?;
        if !uncalibrated_vivid(&index, tmap_id, &data)? {
            return Err(BAD);
        }
        let size = auxiliaries(&mut index, tmap_id, gain)?;
        let mut base = index.grid()?;
        base.has_auxiliary = true;
        let mut image = PrimaryItem::from_properties(index.meta, gain, *b"hvc1", None)?;
        let signal = Nclx {
            primaries: 2,
            transfer: 2,
            matrix: 5,
            full_range: true,
        };
        if size != (base.width, base.height)
            || !base.orientation.is_empty()
            || base.clean_aperture.is_some()
            || image.has_transform
            || image.auxiliary_type.is_some()
            || image.color != Some(signal)
            || image.pixel_depths != Some(&[8, 8, 8])
            || image.width.checked_mul(2) != Some(base.width)
            || image.height.checked_mul(2) != Some(base.height)
            || base.tiles[0].kind != *b"hvc1"
        {
            return Err(BAD);
        }
        image.data = item_data(prefix, index.meta, gain as usize, MAX_ITEM_BYTES)?;
        Ok(Self {
            base,
            image,
            tmap_id,
            alternate_hdr_headroom: n as f64 / d as f64,
        })
    }
}
