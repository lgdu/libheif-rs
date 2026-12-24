// SPDX-License-Identifier: LGPL-3.0-or-later
//! HEIF direct-reference sample groups. Recognize the closed, single-anchor
//! layout used by bursts and cinemagraphs. A partial, conflicting or more
//! complex graph cannot authorize a non-IRAP restart.
use crate::{Boxes, boxes::Reader};

pub(super) fn starts(table: &[u8], count: usize) -> Option<Vec<bool>> {
    let (mut descriptions, mut mapping) = (None, None);
    for entry in Boxes::new(table) {
        let b = entry.ok()?;
        let slot = match &b.kind {
            b"sgpd" => &mut descriptions,
            b"sbgp" => &mut mapping,
            _ => continue,
        };
        if b.payload.get(4..8) == Some(b"refs") && slot.replace(b.payload).is_some() {
            return None;
        }
    }
    closed_groups(descriptions?, mapping?, count)
}

fn closed_groups(descriptions: &[u8], mapping: &[u8], count: usize) -> Option<Vec<bool>> {
    let mut desc = Reader(descriptions);
    if desc.full(1, 0).ok()?.0 != 1 || desc.fourcc().ok()? != *b"refs" {
        return None;
    }
    let fixed = desc.uint(4).ok()?;
    let entries = desc.uint(4).ok()?;
    if entries > count || entries > desc.0.len() / 5 {
        return None;
    }
    let mut ids = Vec::with_capacity(entries);
    for _ in 0..entries {
        let len = if fixed == 0 {
            desc.uint(4).ok()?
        } else {
            fixed
        };
        let mut group = Reader(desc.take(len).ok()?);
        let id = group.uint(4).ok()?;
        let reference = match (id, group.uint(1).ok()?) {
            (0, 1) => group.uint(4).ok()?,
            (1.., 0) => 0,
            _ => return None,
        };
        group.end().ok()?;
        ids.push((id, reference));
    }
    desc.end().ok()?;

    let mut runs = Reader(mapping);
    runs.full(0, 0).ok()?;
    if runs.fourcc().ok()? != *b"refs" {
        return None;
    }
    let n = runs.uint(4).ok()?;
    if n > count || runs.0.len() != n * 8 {
        return None;
    }
    let mut flags = Vec::with_capacity(count);
    let mut anchor = 0;
    for _ in 0..n {
        let samples = runs.uint(4).ok()?;
        if samples == 0 || samples > count - flags.len() {
            return None;
        }
        let &(id, reference) = ids.get(runs.uint(4).ok()?.checked_sub(1)?)?;
        if id != 0 {
            // Require unique one-based IDs equal to the anchor's sample number.
            if samples != 1 || id != flags.len() + 1 {
                return None;
            }
            anchor = id;
        } else if anchor == 0 || reference != anchor {
            return None;
        }
        flags.resize(flags.len() + samples, id != 0);
    }
    (flags.len() == count).then_some(flags)
}
