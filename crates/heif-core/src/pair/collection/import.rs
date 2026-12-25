// SPDX-License-Identifier: LGPL-3.0-or-later
use super::{
    Entry, Fields, ImageCollection, Invalid, Limit, MAX_ITEMS, MAX_PROPERTIES, Properties, Result,
    Role,
};
use crate::pair::{BoxView, Boxes, MAX_BYTES, PLANAR, Reader, Tables, Unsupported};

#[derive(Default, Clone, Copy)]
struct Links {
    parent: Option<([u8; 4], u16)>,
    prem: Option<u16>,
}

impl Links {
    fn read(data: &[u8], count: usize) -> Result<Vec<Self>> {
        let mut links = Vec::new();
        links.try_reserve_exact(count).map_err(|_| Limit)?;
        links.resize(count, Self::default());
        for (i, reference) in Boxes::new(data).enumerate() {
            if i >= MAX_ITEMS {
                return Err(Limit);
            }
            let reference = reference?;
            let mut r = Reader(reference.payload);
            let from = r.uint(2)?;
            if r.uint(2)? != 1 {
                return Err(Unsupported("multi-target reference"));
            }
            let to = r.uint(2)?;
            r.end()?;
            if !(1..=count).contains(&from) || !(1..=count).contains(&to) || from == to {
                return Err(Invalid("reference endpoint"));
            }
            let duplicate = match &reference.kind {
                b"thmb" | b"auxl" => links[from - 1]
                    .parent
                    .replace((reference.kind, to as u16))
                    .is_some(),
                b"prem" => links[to - 1].prem.replace(from as u16).is_some(),
                _ => return Err(Unsupported("collection reference")),
            };
            if duplicate {
                return Err(Invalid("duplicate image relationship"));
            }
        }
        Ok(links)
    }

    fn role(self, aux: Option<&[u8]>, av1: bool) -> Result<Role> {
        match self.parent {
            Some((kind, id)) if kind == *b"auxl" => {
                let alpha = Role::Alpha(id, self.prem.is_some());
                if aux == alpha.auxiliary(av1) && self.prem.is_none_or(|from| from == id) {
                    return Ok(alpha);
                }
                let depth = Role::Depth(id);
                if aux.is_some_and(|p| p.starts_with(depth.auxiliary(av1).unwrap()))
                    && self.prem.is_none()
                {
                    return Ok(depth);
                }
                Err(Unsupported("auxiliary role"))
            }
            _ if self.prem.is_some() || aux.is_some() => {
                Err(Invalid("orphan auxiliary property or prem"))
            }
            Some((_, id)) => Ok(Role::Thumbnail(id)),
            None => Ok(Role::Independent),
        }
    }
}

// Accept the writer's association order only. An extension between pixi
// and auxC/clap may be retained verbatim if it isn't essential or a known
// layout property. Do not treat transforms as opaque metadata.
fn extension(property: BoxView<'_>, has_pasp: &mut bool) -> Result<()> {
    match &property.kind {
        b"av1C" | b"hvcC" | b"pixi" | b"ispe" | b"clap" | b"colr" | b"auxC" | b"irot" | b"imir" => {
            Err(Unsupported("unexpected layout property"))
        }
        b"pasp" => {
            // SingleImage preserves both unsigned spacings, including zero.
            if *has_pasp || property.payload.len() != 8 {
                return Err(Invalid("pixel aspect ratio"));
            }
            *has_pasp = true;
            Ok(())
        }
        b"uuid" if property.payload.len() < 16 => Err(Invalid("uuid property")),
        _ => Ok(()),
    }
}

struct PropertyTable<'a> {
    ordered: Vec<BoxView<'a>>,
    used: [bool; MAX_PROPERTIES],
    extra_budget: usize,
}

impl<'a> PropertyTable<'a> {
    fn read(data: &'a [u8]) -> Result<Self> {
        let mut props = Properties::default();
        for (i, p) in Boxes::new(data).enumerate() {
            if props.intern(p?)? as usize != i + 1 {
                return Err(Unsupported("duplicate property record"));
            }
        }
        Ok(Self {
            ordered: props.ordered,
            used: [false; MAX_PROPERTIES],
            extra_budget: MAX_BYTES,
        })
    }

    fn entry(
        &mut self,
        av1: bool,
        packet: &'a [u8],
        associations: &[u8],
        links: Links,
    ) -> Result<Entry<'a>> {
        let mut seen = [false; MAX_PROPERTIES];
        let mut props = Vec::new();
        props
            .try_reserve_exact(associations.len() - 1)
            .map_err(|_| Limit)?;
        for &value in &associations[1..] {
            let i = usize::from(value & 0x7f)
                .checked_sub(1)
                .ok_or(Invalid("property index"))?;
            let p = *self.ordered.get(i).ok_or(Invalid("property index"))?;
            if seen[i] {
                return Err(Invalid("duplicate association"));
            }
            seen[i] = true;
            self.used[i] = true;
            let essential = matches!(&p.kind, b"av1C" | b"hvcC" | b"clap" | b"auxC");
            if (value & 0x80 != 0) != essential {
                return Err(Unsupported("property essential flag"));
            }
            props.push(p);
        }
        let mut iter = props.iter().peekable();
        let mut next = |kind: &[u8; 4]| -> Result<&'a [u8]> {
            iter.next_if(|p| p.kind == *kind)
                .map(|p| p.payload)
                .ok_or(Invalid("image property order"))
        };
        let config = next(if av1 { b"av1C" } else { b"hvcC" })?;
        let mut colr = next(b"colr").ok();
        let ispe = next(b"ispe")?;
        let pixi = next(b"pixi")?;
        let mut extras = Vec::new();
        let mut has_pasp = false;
        while let Some(&p) = iter.next_if(|p| !matches!(&p.kind, b"auxC" | b"clap")) {
            extension(p, &mut has_pasp)?;
            // Bound repeated visits to large shared opaque payloads.
            self.extra_budget = self
                .extra_budget
                .checked_sub(p.payload.len())
                .ok_or(Limit)?;
            extras.try_reserve(1).map_err(|_| Limit)?;
            extras.push(p);
        }
        let aux = iter.next_if(|p| p.kind == *b"auxC").map(|p| p.payload);
        let clap = iter.next_if(|p| p.kind == *b"clap").map(|p| p.payload);
        if iter.next().is_some() || (av1 && clap.is_some()) {
            return Err(Unsupported("collection property order"));
        }
        let role = links.role(aux, av1)?;
        if aux.is_some() && colr.replace(PLANAR).is_some() {
            return Err(Unsupported("auxiliary colour profile"));
        }
        let fields = Fields {
            config,
            colr,
            ispe,
            clap,
            pixi,
        };
        let layout = fields.layout(av1)?;
        let depth_aux = if matches!(role, Role::Depth(_)) {
            let payload = aux.unwrap();
            let subtype = &payload[role.auxiliary(av1).unwrap().len()..];
            self.extra_budget = self.extra_budget.checked_sub(subtype.len()).ok_or(Limit)?;
            crate::DepthRepresentation::from_aux_subtype(subtype)?;
            Some(payload.into())
        } else {
            None
        };
        Ok(Entry {
            depth_aux,
            camera: None,
            pose: None,
            packet,
            fields,
            layout,
            role,
            extras,
        })
    }
}

impl<'a> ImageCollection<'a> {
    /// Reopen a canonical single image or collection, borrowing the packets.
    /// The editor supports one contiguous extent per sequential ID, standard
    /// property order and one target per reference. Nonessential extensions
    /// following pixi are retained, with a 256 MiB cumulative payload limit
    /// across associations. Other item types, transforms, unknown essential
    /// properties and unsupported references are rejected. Rewriting normalizes
    /// property indices and reference order. A brand left behind by
    /// [`crate::ImageIndex::file_with_primary`] must match a top-level image.
    /// Writing selects the brands of the current primary.
    pub fn from_file(file: &'a [u8]) -> Result<Self> {
        let mut tables = Tables::parse(file)?;
        let links = Links::read(tables.refs, tables.count)?;
        let mut props = PropertyTable::read(tables.ipco)?;
        let mut entries = Vec::new();
        entries.try_reserve_exact(tables.count).map_err(|_| Limit)?;
        let mut kind = None;
        for (id, link) in (1u16..).zip(links) {
            let (codec, packet, associations) = tables.take_item(id)?;
            if *kind.get_or_insert(codec) != codec {
                return Err(Unsupported("mixed codecs"));
            }
            entries.push(props.entry(codec == *b"av01", packet, associations, link)?);
        }
        if props.used[..props.ordered.len()].contains(&false) {
            return Err(Unsupported("unused image property"));
        }
        let primary = tables.primary;
        let kind = kind.ok_or(Invalid("empty collection"))?;
        // A pitm-only switch keeps the previous primary's brands. Require
        // an exact match to a possible previous primary, never an auxiliary.
        if !entries
            .iter()
            .any(|entry| entry.role == Role::Independent && entry.layout.ftyp == tables.ftyp)
        {
            return Err(Unsupported("collection brand"));
        }
        tables.end()?;
        let mut collection = Self {
            kind,
            primary,
            entries,
        };
        // Apply the same shape, uniqueness and graph checks as for live edits.
        for id in 1..=collection.entries.len() {
            let role = collection.entries[id - 1].role;
            if let Some(master) = role.master() {
                collection.assign(id as u32, u32::from(master), |_| role)?;
            }
        }
        Ok(collection)
    }
}
