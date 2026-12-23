// SPDX-License-Identifier: LGPL-3.0-or-later
//! Read-only diagnostics for HEIF tone maps. No payloads, decodable index
//! or guessed calibration values escape this path.
use super::{
    Error, HdrMetadata, ImageIndex, IsoGainMapMetadata, Reader, Result, children,
    iso::{MAX_TMAP_BYTES, tmap_flags},
    item_data,
};

/// Structural observations about an HEIF tone map. These do not establish
/// that the image data is complete, decodable, or calibrated.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IsoGainMapDiagnostics {
    pub base_id: u32,
    pub tmap_id: u32,
    pub gain_id: u32,
    /// Bytes after the last complete top-level `mdat` that could not
    /// be parsed as a box. No extents here are used to read metadata.
    pub trailing_bytes: usize,
    /// Non-image MIME items attached by `auxl` to the primary.
    pub mime_auxiliary_references: usize,
    /// Number of invalid denominators, including both headroom fields.
    pub zero_denominators: usize,
    /// Result of the strict ISO parameter check, independent of the
    /// container observations and of any other HDR metadata.
    pub metadata_error: Option<Error>,
    /// Extension framing from a linked HDR Vivid ITU-T T.35 item.
    pub vivid: Option<VividGainMapDiagnostics>,
}

/// Raw bounds of the HDR Vivid enhancement block. No coefficients are
/// decoded or applied. A component count other than 1 or 3 is unsupported.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VividGainMapDiagnostics {
    pub item_id: u32,
    pub declared_bytes: usize,
    pub available_bytes: usize,
    pub components: Option<u8>,
}

impl IsoGainMapDiagnostics {
    /// Inspect the unique primary `tmap` v0, if present, including when
    /// non-image MIME auxiliaries or an unframed suffix after `mdat`
    /// prevent strict indexing. Only metadata extents are read. A suffix
    /// is reported only if it starts with an incomplete box with a non-ASCII
    /// type and spans at most 16 MiB. Truncated ASCII boxes, dangling item
    /// links and malformed ISO field layouts still fail. Use
    /// [`ImageIndex::iso_gain_map`] for actual decoding.
    pub fn inspect(file: &[u8]) -> Result<Option<Self>> {
        Ok(Self::inspect_index(file)?.map(|(d, _)| d))
    }

    /// Include static HDR metadata for the base image, the tone-map item,
    /// and the gain image, in that order. All three records use the same
    /// validated item graph. Missing properties remain absent and malformed
    /// properties fail this query independently of basic diagnostics.
    /// These observations cannot replace a missing gain curve.
    pub fn inspect_with_hdr_metadata(file: &[u8]) -> Result<Option<(Self, [HdrMetadata; 3])>> {
        let Some((d, index)) = Self::inspect_index(file)? else {
            return Ok(None);
        };
        let metadata = [
            index.hdr_metadata(d.base_id)?,
            index.hdr_metadata(d.tmap_id)?,
            index.hdr_metadata(d.gain_id)?,
        ];
        Ok(Some((d, metadata)))
    }

    fn inspect_index(file: &[u8]) -> Result<Option<(Self, ImageIndex<'_>)>> {
        let prefix = metadata_prefix(file)?;
        let (index, mime_auxiliary_references) = ImageIndex::diagnostic_index(prefix)?;
        let Some((tmap_id, gain_id)) = index.tmap_pair()? else {
            return Ok(None);
        };
        let base = index
            .item(index.primary_id())
            .ok_or(Error::Missing("tmap base"))?;
        let gain = index.item(gain_id).ok_or(Error::Missing("tmap gain map"))?;
        if !base.is_top_level()
            || base.protected
            || !gain.is_image
            || gain.protected
            || gain.is_thumbnail
        {
            return Err(Error::Unsupported("tmap image role"));
        }
        let data = item_data(prefix, index.meta, tmap_id as usize, MAX_TMAP_BYTES)?;
        let mut fields = Reader(&data);
        let flags = tmap_flags(&mut fields)?;
        let count = if flags & 0x80 == 0 { 7 } else { 17 };
        let mut zero_denominators = 0;
        for _ in 0..count {
            fields.take(4)?;
            zero_denominators += usize::from(fields.uint(4)? == 0);
        }
        fields.end()?;
        let observation = Self {
            base_id: index.primary_id(),
            gain_id,
            tmap_id,
            trailing_bytes: file.len() - prefix.len(),
            mime_auxiliary_references,
            zero_denominators,
            metadata_error: IsoGainMapMetadata::parse_tmap(&data).err(),
            vivid: vivid_extension(&index, tmap_id)?,
        };
        Ok(Some((observation, index)))
    }
}

pub(super) fn metadata_prefix(file: &[u8]) -> Result<&[u8]> {
    let mut end = 0;
    let mut after_data = false;
    for entry in children(file) {
        match entry {
            Ok(b) => {
                end = b.payload_offset + b.payload.len();
                after_data = &b.kind == b"mdat";
            }
            Err(Error::Truncated) if after_data => {
                // Diagnose only a short, non-box suffix. Never walk past
                // an error to find another item or silently accept a
                // truncated mdat, meta, uuid or other printable box type.
                let suffix = &file[end..];
                if suffix.len() <= 16 * 1024 * 1024
                    && suffix.get(4..8).is_some_and(|kind| !kind.is_ascii())
                {
                    return Ok(&file[..end]);
                }
                return Err(Error::Truncated);
            }
            Err(e) => return Err(e),
        }
    }
    Ok(file)
}

/// Framing of an HDR Vivid record accompanying a valid scalar ISO curve.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VividLayout {
    /// Static and dynamic display metadata without a gain extension.
    MetadataOnly,
    /// A one-component extension repeats the five encoded ISO fractions.
    MatchingCurve,
}

impl ImageIndex<'_> {
    /// Inspect the linked HDR Vivid record. Neither supported layout on
    /// its own authorizes discarding non-neutral gain chroma.
    pub fn vivid_layout(&self) -> Result<Option<VividLayout>> {
        let Some((id, _)) = self.tmap_pair()? else {
            return Ok(None);
        };
        let Some((item_id, bytes)) = vivid_item(self, id)? else {
            return Ok(None);
        };
        require_single_target(self, item_id)?;
        let data = item_data(self.file, self.meta, id as usize, MAX_TMAP_BYTES)?;
        let m = IsoGainMapMetadata::parse_tmap(&data)?;
        if m.channels != 1 || !m.use_base_colour_space {
            return Ok(None);
        }
        if let Some(rest) = bytes.strip_prefix(&[0x26, 0, 4, 0, 7, 2, 2, 1, 0, 0]) {
            let mut r = Reader(rest);
            read_blocks(&mut r, true)?;
            r.end()?;
            return Ok(Some(VividLayout::MetadataOnly));
        }
        let Some(v) = extension(item_id, &bytes, true)? else {
            return Ok(None);
        };
        if (v.declared_bytes, v.available_bytes, v.components) == (61, 61, Some(1))
            && matches_curve(&bytes, v, &data)
        {
            return Ok(Some(VividLayout::MatchingCurve));
        }
        Ok(None)
    }
}

fn require_single_target(index: &ImageIndex<'_>, id: u32) -> Result<()> {
    if index
        .references()
        .filter(|e| e.from == id && &e.kind == b"cdsc")
        .count()
        != 1
    {
        return Err(Error::Invalid("shared Vivid record"));
    }
    Ok(())
}

// Require the same record framing as the valid profiles. Only the
// observed extension mismatch and missing fractions are tolerated.
pub(super) fn uncalibrated_vivid(index: &ImageIndex<'_>, id: u32, data: &[u8]) -> Result<bool> {
    let Some((item_id, bytes)) = vivid_item(index, id)? else {
        return Ok(false);
    };
    require_single_target(index, item_id)?;
    let Some(v) = extension(item_id, &bytes, true)? else {
        return Ok(false);
    };
    Ok(
        (v.declared_bytes, v.available_bytes, v.components) == (63, 61, Some(0))
            && matches_curve(&bytes, v, data),
    )
}

fn matches_curve(raw: &[u8], v: VividGainMapDiagnostics, tmap: &[u8]) -> bool {
    let Some(start) = raw.len().checked_sub(61) else {
        return false;
    };
    let tail = &raw[start..];
    tmap.get(22..) == Some(&tail[1..41]) && (v.components != Some(0) || tail[41..] == [0; 20])
}

fn vivid_extension(index: &ImageIndex<'_>, id: u32) -> Result<Option<VividGainMapDiagnostics>> {
    match vivid_item(index, id)? {
        Some((item_id, bytes)) => extension(item_id, &bytes, false),
        None => Ok(None),
    }
}

type VividItem<'a> = (u32, std::borrow::Cow<'a, [u8]>);
fn vivid_item<'a>(index: &ImageIndex<'a>, id: u32) -> Result<Option<VividItem<'a>>> {
    let mut selected = None;
    for edge in index
        .references()
        .filter(|r| &r.kind == b"cdsc" && r.to == id)
    {
        let item = index
            .item(edge.from)
            .ok_or(Error::Missing("metadata item"))?;
        if &item.kind != b"it35" {
            continue;
        }
        if item.protected {
            return Err(Error::Unsupported("protected it35"));
        }
        if selected.replace(item.id).is_some() {
            return Err(Error::Invalid("ambiguous it35"));
        }
    }
    let Some(item_id) = selected else {
        return Ok(None);
    };
    // Two 16-bit block lengths plus the ten-byte T.35 preamble.
    let bytes = item_data(
        index.file,
        index.meta,
        item_id as usize,
        14 + 2 * u16::MAX as usize,
    )?;
    Ok(Some((item_id, bytes)))
}

fn read_blocks(r: &mut Reader<'_>, fixed_static: bool) -> Result<()> {
    let metadata_len = r.uint(2)?;
    let mut metadata = Reader(r.take(metadata_len)?);
    for i in 0..2 {
        let len = metadata.uint(2)?;
        if fixed_static && ((i == 0 && len != 28) || len == 0) {
            return Err(Error::Invalid("Vivid static metadata"));
        }
        metadata.take(len)?;
    }
    metadata.end()
}

fn extension(item_id: u32, bytes: &[u8], strict: bool) -> Result<Option<VividGainMapDiagnostics>> {
    // Dual-image HDR Vivid gain item with both metadata and extension.
    // Other ITU providers and variants are not interchangeable.
    let Some(rest) = bytes.strip_prefix(&[0x26, 0, 4, 0, 7, 2, 2, 1, 1, 0]) else {
        return Ok(None);
    };
    let mut r = Reader(rest);
    read_blocks(&mut r, strict)?;
    let declared_bytes = r.uint(2)?;
    Ok(Some(VividGainMapDiagnostics {
        item_id,
        declared_bytes,
        available_bytes: r.0.len(),
        components: r.0.first().copied(),
    }))
}
