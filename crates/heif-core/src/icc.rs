// SPDX-License-Identifier: LGPL-3.0-or-later
//! Shared, borrowed ICC directories for HEIF writers and renderers.

fn word(bytes: &[u8]) -> usize {
    u32::from_be_bytes(bytes[..4].try_into().unwrap()) as usize
}

/// A structurally checked RGB ICC tag directory. The original profile owns
/// all payloads. This view does not imply a specific rendering intent.
#[derive(Debug)]
pub struct RgbIccProfile<'a> {
    tags: std::collections::BTreeMap<[u8; 4], &'a [u8]>,
}
impl<'a> RgbIccProfile<'a> {
    /// Check the complete directory, including the declared length, duplicate
    /// tags and overlapping payloads. Two tags may share exactly one range.
    /// Tag interpretation and color-space support are checked by renderers.
    pub fn parse(data: &'a [u8]) -> Option<Self> {
        icc_tags(data, *b"RGB ").map(|tags| Self { tags })
    }

    /// The original tag payloads, indexed by their four-byte signature.
    pub fn tags(&self) -> &std::collections::BTreeMap<[u8; 4], &'a [u8]> {
        &self.tags
    }

    /// Matrix/TRC shapers in R, G and B order. A profile that also declares
    /// an A2B or D2B transform requires the caller to resolve rendering intent.
    pub fn curves(&self) -> Option<[&'a [u8]; 3]> {
        if self.tags.keys().any(|k| {
            matches!(
                k,
                b"A2B0" | b"A2B1" | b"A2B2" | b"D2B0" | b"D2B1" | b"D2B2" | b"D2B3"
            )
        }) {
            return None;
        }
        Some([
            self.tags.get(b"rTRC")?,
            self.tags.get(b"gTRC")?,
            self.tags.get(b"bTRC")?,
        ])
    }
}

/// Validate an ICC header and tag directory for a requested four-byte input
/// colour space. Exact aliasing is permitted. Tag types, device class and
/// rendering intent still require a transform-specific check.
pub fn icc_tags(
    data: &[u8],
    color_space: [u8; 4],
) -> Option<std::collections::BTreeMap<[u8; 4], &[u8]>> {
    if data.len() < 132
        || word(data) != data.len()
        || &data[36..40] != b"acsp"
        || data[16..20] != color_space
    {
        return None;
    }
    let count = word(&data[128..]);
    if count > 1024 || count > (data.len() - 132) / 12 {
        return None;
    }
    let mut tags = std::collections::BTreeMap::new();
    let mut ranges = Vec::with_capacity(count);
    for entry in data[132..].chunks_exact(12).take(count) {
        let start = word(&entry[4..]);
        let len = word(&entry[8..]);
        let end = start.checked_add(len)?;
        if start < 132 + count * 12 || start % 4 != 0 || len < 8 {
            return None;
        }
        let tag = data.get(start..end)?;
        if tags.insert(entry[..4].try_into().ok()?, tag).is_some() {
            return None;
        }
        ranges.push((start, end));
    }
    ranges.sort_unstable();
    if ranges.windows(2).any(|p| p[0] != p[1] && p[0].1 > p[1].0) {
        return None;
    }
    Some(tags)
}
