// SPDX-License-Identifier: LGPL-3.0-or-later
use super::{Error, Headers, PACKET_LIMIT, Result, dimensions, length};

/// One selected presentation in a scalable AV1 item. Byte offsets refer to
/// the normalized packet, including lower layers needed for prediction.
/// The first range may also contain the configuration sequence header.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TemporalUnit {
    pub bytes: std::ops::Range<usize>,
    pub temporal_id: u8,
    /// Bit i is set for a coded spatial layer admitted by this point.
    pub spatial_mask: u8,
}

#[derive(Default)]
struct Unit {
    start: usize,
    tid: u8,
    layers: u8,
    pending_tiles: Option<(u8, bool)>,
}

impl Unit {
    fn complete(&self) -> Result<()> {
        if self.pending_tiles.is_some_and(|(_, tiles)| !tiles) {
            return Err(Error::Invalid("AV1 frame without tiles"));
        }
        Ok(())
    }

    fn finish(&self, end: usize, point: u16, selected: &mut Vec<TemporalUnit>) -> Result<()> {
        self.complete()?;
        if self.layers == 0 {
            return Err(Error::Invalid("incomplete AV1 temporal unit"));
        }
        let spatial = (point >> 8) as u8;
        let admitted = spatial & self.layers;
        if point & (1 << self.tid) != 0 && admitted != 0 {
            if admitted.leading_zeros() != spatial.leading_zeros() {
                return Err(Error::Invalid("missing AV1 spatial layer"));
            }
            selected.try_reserve(1).map_err(|_| Error::Limit)?;
            selected.push(TemporalUnit {
                bytes: self.start..end,
                temporal_id: self.tid,
                spatial_mask: admitted,
            });
        }
        Ok(())
    }
}

fn operating_points(body: &[u8], point: u8) -> Result<(u16, u16)> {
    let mut seq = Headers::default();
    dimensions(body, point, &mut seq)?;
    let idc = seq
        .selected_idc
        .ok_or(Error::Unsupported("AV1 operating point"))?;
    let mut all = Headers::default();
    dimensions(body, 0, &mut all)?;
    let full = all.selected_idc.unwrap_or_default();
    // Point zero spans every spatial and temporal layer. A normal still
    // picture or spatial stack is not a temporal sequence.
    if idc >> 8 == 0 || idc & 1 == 0 || full & 0xfe == 0 || idc & !full != 0 {
        return Err(Error::Unsupported("AV1 temporal layer mask"));
    }
    Ok((full, idc))
}

/// Index one operating point of an AV1 packet normalized with
/// [super::still_packet]. The sequence header may precede the initial
/// delimiter (configuration OBUs) or follow it (item data). Each temporal
/// unit contains one frame per present spatial layer in increasing order.
/// Every coded frame, including filtered layers, counts against max_frames.
/// Visibility, dimensions and references are checked at decode time.
pub fn temporal_units(
    mut packet: &[u8],
    point: u8,
    max_frames: usize,
) -> Result<Vec<TemporalUnit>> {
    if packet.len() > PACKET_LIMIT {
        return Err(Error::Limit);
    }
    let len = packet.len();
    let mut selected = Vec::new();
    let mut mask = 0u16;
    let mut available = 0u16;
    let mut total = 0;
    let mut delimited = false;
    let mut unit = Unit::default();
    while let Some((&header, tail)) = packet.split_first() {
        let start = len - packet.len();
        if header & 0x83 != 2 {
            return Err(Error::Invalid("temporal OBU header"));
        }
        packet = tail;
        let ext = if header & 4 != 0 {
            let (&ext, rest) = packet.split_first().ok_or(Error::Truncated)?;
            packet = rest;
            if ext & 7 != 0 {
                return Err(Error::Invalid("temporal OBU reserved bits"));
            }
            ext
        } else {
            0
        };
        let tid = ext >> 5;
        let sid = (ext >> 3) & 3;
        let n = length(&mut packet)?;
        let (body, rest) = packet.split_at_checked(n).ok_or(Error::Truncated)?;
        packet = rest;
        match (header >> 3) & 15 {
            1 => {
                if mask != 0 || total != 0 || ext != 0 {
                    return Err(Error::Invalid("temporal sequence change"));
                }
                (available, mask) = operating_points(body, point)?;
            }
            2 => {
                if !body.is_empty() || ext != 0 {
                    return Err(Error::Invalid("AV1 temporal delimiter"));
                }
                if delimited || unit.layers != 0 {
                    unit.finish(start, mask, &mut selected)?;
                    unit = Unit {
                        start,
                        ..Unit::default()
                    };
                }
                delimited = true;
            }
            kind @ (3 | 6) => {
                unit.complete()?;
                let bits = (1 << tid) | (1 << (8 + sid));
                if body.is_empty()
                    || available & bits != bits
                    || (total == 0 && (tid != 0 || sid != 0))
                    || (unit.layers != 0 && (unit.tid != tid || unit.layers >= 1 << sid))
                {
                    return Err(Error::Invalid("AV1 temporal frame order"));
                }
                if total >= max_frames {
                    return Err(Error::Limit);
                }
                total += 1;
                unit.layers |= 1 << sid;
                unit.tid = tid;
                unit.pending_tiles = (kind == 3).then_some((ext, false));
            }
            4 => match &mut unit.pending_tiles {
                Some((id, tiles)) if *id == ext && !body.is_empty() => *tiles = true,
                _ => return Err(Error::Invalid("AV1 tile layer")),
            },
            5 | 15 => (),
            _ => return Err(Error::Unsupported("AV1 temporal OBU layout")),
        }
    }
    unit.finish(len, mask, &mut selected)?;
    if selected.is_empty() {
        return Err(Error::Invalid("empty AV1 operating point"));
    }
    Ok(selected)
}

/// Temporal IDs in presentation order, one per admitted temporal unit.
pub fn temporal_layers(packet: &[u8], point: u8, max_frames: usize) -> Result<Vec<u8>> {
    Ok(temporal_units(packet, point, max_frames)?
        .into_iter()
        .map(|t| t.temporal_id)
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn joint_layers_have_independent_tiles_and_physical_budgets() {
        // Sequence header generated by temporal.c --joint (L2T2).
        let data = [
            18, 0, 10, 19, 0, 51, 3, 1, 128, 128, 64, 192, 32, 32, 85, 255, 243, 107, 228, 64, 67,
            65, 161,
        ];
        let frame = |id: u8| [0x36, id, 1, 0];
        let mut p = data.to_vec();
        p.extend(frame(0));
        p.extend([0x1e, 8, 1, 0]);
        assert!(temporal_units(&p, 0, 4).is_err());
        let mut bad = p.clone();
        bad.extend([0x26, 0, 1, 0]);
        assert!(temporal_units(&bad, 0, 4).is_err());
        p.extend([0x26, 8, 1, 0]);
        let boundary = p.len();
        p.extend([18, 0]);
        p.extend(frame(32));
        assert!(temporal_units(&p, 0, 4).is_err());
        p.extend(frame(40));
        assert_eq!(temporal_units(&p, 3, 3), Err(Error::Limit));
        assert_eq!(temporal_layers(&p, 0, 4).unwrap(), [0, 1]);
        assert_eq!(temporal_layers(&p, 1, 4).unwrap(), [0]);
        let units = temporal_units(&p, 2, 4).unwrap();
        assert_eq!(units[0].bytes, 0..boundary);
        assert_eq!(units[1].bytes, boundary..p.len());
        assert!(units.iter().all(|u| u.spatial_mask == 1));
        for id in [0, 8, 32, 41, 48] {
            p[boundary + 7] = id;
            assert!(temporal_units(&p, 0, 4).is_err());
        }
    }

    #[test]
    fn both_header_positions_and_all_coded_frames_count() {
        // Generated by the two-layer libaom fixture in p235/temporal.c.
        let seq = [
            10, 15, 0, 17, 3, 0, 128, 129, 87, 255, 205, 175, 145, 1, 13, 6, 132,
        ];
        let frame = |i: u8| [0x36, i << 5, 1, 0];
        for prefix in [[&[18, 0][..], &seq].concat(), [&seq[..], &[18, 0]].concat()] {
            let coded = [&prefix[..], &frame(0), &[18, 0], &frame(1)].concat();
            assert_eq!(temporal_layers(&coded, 0, 2).unwrap(), [0, 1]);
            assert_eq!(temporal_layers(&coded, 1, 2).unwrap(), [0]);
            assert_eq!(temporal_layers(&coded, 1, 1), Err(Error::Limit));
            assert!(temporal_layers(&coded, 2, 2).is_err());
            for n in [1, 2, 13, 15, 18, 19, 21, 24, coded.len() - 1] {
                assert!(temporal_layers(&coded[..n], 1, 2).is_err());
            }
            let mut unavailable = coded.clone();
            unavailable[prefix.len() + 7] = 2 << 5;
            assert!(temporal_layers(&unavailable, 1, 2).is_err());
            let mut illegal = coded;
            illegal[prefix.len() + 1] = 8;
            assert!(temporal_layers(&illegal, 0, 2).is_err());
        }
    }
}
