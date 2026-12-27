// SPDX-License-Identifier: LGPL-3.0-or-later
//! AV1 layer boundaries describe byte prefixes, independently of the
//! operating-point index in the sequence header.
use super::{Error, Headers, Result, scan};
use crate::{ImageIndex, boxes::Reader};

/// An AV1 layer indexing property (`a1lx`). The three stored sizes omit
/// the final layer. Sizes include associated headers, delimiters and padding.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LayerIndex {
    lengths: [u32; 4],
    count: u8,
}

impl LayerIndex {
    /// Explicit lengths include the final layer, unlike the wire format.
    pub fn new(lengths: &[u32]) -> Result<Self> {
        if !(1..=4).contains(&lengths.len()) || lengths.contains(&0) {
            return Err(Error::Invalid("AV1 layer count or size"));
        }
        if lengths.iter().map(|&n| u64::from(n)).sum::<u64>() > super::PACKET_LIMIT as u64 {
            return Err(Error::Limit);
        }
        let mut out = Self {
            lengths: [0; 4],
            count: lengths.len() as u8,
        };
        out.lengths[..lengths.len()].copy_from_slice(lengths);
        Ok(out)
    }

    /// Parse the property payload using the combined size of the item's extents.
    pub fn parse(data: &[u8], size: usize) -> Result<Self> {
        let mut r = Reader(data);
        let width = match r.uint(1)? {
            0 => 2,
            1 => 4,
            _ => return Err(Error::Invalid("AV1 layer index flags")),
        };
        let mut lengths = [0; 4];
        let mut count = 0;
        let mut remaining = size;
        for i in 0..3 {
            let len = r.uint(width)?;
            if len != 0 {
                if count != i || len >= remaining {
                    return Err(Error::Invalid("AV1 layer length"));
                }
                lengths[count] = len as u32;
                remaining -= len;
                count += 1;
            }
        }
        r.end()?;
        lengths[count] = remaining.try_into().map_err(|_| Error::Limit)?;
        Self::new(&lengths[..=count])
    }

    /// Verify byte boundaries against the complete item. Some early
    /// three-layer files (Xiph Tiger) stored cumulative end positions.
    /// Accept those only if the ordinary interpretation fails and every
    /// corrected slice contains exactly the spatial frame it advertises.
    pub fn checked(self, packet: &[u8]) -> Result<Self> {
        let Err(error) = self.validate(packet) else {
            return Ok(self);
        };
        let count = self.count as usize;
        if count < 3 || self.prefix_len(self.count - 1)? != packet.len() {
            return Err(error);
        }
        let mut sizes = [0; 4];
        let mut previous = 0;
        for (slot, &end) in sizes.iter_mut().zip(&self.lengths()[..count - 1]) {
            if end <= previous {
                return Err(error);
            }
            *slot = end - previous;
            previous = end;
        }
        sizes[count - 1] = packet.len() as u32 - previous;
        let corrected = Self::new(&sizes[..count])?;
        corrected.validate(packet)?;
        Ok(corrected)
    }

    /// Encode using the smallest legal size representation.
    pub fn to_payload(self) -> Vec<u8> {
        let mut stored = [0; 3];
        let n = self.count as usize - 1;
        stored[..n].copy_from_slice(&self.lengths[..n]);
        let large = stored.iter().any(|&v| v > u16::MAX as u32);
        let mut data = vec![u8::from(large)];
        for n in stored {
            data.extend_from_slice(&n.to_be_bytes()[if large { 0 } else { 2 }..]);
        }
        data
    }

    pub fn lengths(&self) -> &[u32] {
        &self.lengths[..self.count as usize]
    }

    /// Byte length of the prefix containing layers 0 through `layer`.
    pub fn prefix_len(&self, layer: u8) -> Result<usize> {
        let spans = self
            .lengths()
            .get(..=usize::from(layer))
            .ok_or(Error::Invalid("AV1 layer number"))?;
        Ok(spans.iter().map(|&n| n as usize).sum())
    }

    /// Verify OBU boundaries and spatial IDs before using any partial prefix.
    /// A final unsized OBU can only occur in the final layer.
    pub fn validate(&self, packet: &[u8]) -> Result<()> {
        let mut r = Reader(packet);
        for (i, &len) in self.lengths().iter().enumerate() {
            let mut headers = Headers::default();
            let last = scan(r.take(len as usize)?, false, 0, &mut headers)?;
            if last.is_some() && !r.0.is_empty()
                || headers.frame_layers != (1 << i)
                || headers.pictures != 1
            {
                return Err(Error::Invalid("AV1 layer boundary"));
            }
        }
        r.end()
    }
}

impl ImageIndex<'_> {
    /// Read the optional `a1lx` of a coded AV1 image or grid child.
    /// This only checks the lengths. Use [LayerIndex::checked] on the
    /// complete packet before decoding a partial prefix.
    pub fn av1_layers(&self, id: u32) -> Result<Option<LayerIndex>> {
        if !self
            .item(id)
            .is_some_and(|i| !i.protected && &i.kind == b"av01")
        {
            return Err(Error::Unsupported("AV1 layer item"));
        }
        let props = self.associated_properties(id)?;
        let mut found = props.iter().filter(|p| &p.kind == b"a1lx");
        let Some(index) = found.next() else {
            return Ok(None);
        };
        if found.next().is_some() {
            return Err(Error::Invalid("duplicate AV1 layer index"));
        }
        let packet = self.raw_item_data(id, super::PACKET_LIMIT)?;
        Ok(Some(LayerIndex::parse(index.payload, packet.len())?))
    }
}

/// Add indexing to an existing independently encoded AV1 item. Preserve
/// the payload and any existing selection properties verbatim.
pub fn index_layers(file: &[u8], id: u32, layers: LayerIndex) -> Result<Vec<u8>> {
    let index = ImageIndex::parse(file)?;
    if index.av1_layers(id)?.is_some() {
        return Err(Error::Invalid("duplicate AV1 layer index"));
    }
    layers.validate(&index.resolve(id)?.data)?;
    crate::AnnotationWriter::new(file)?.write_with_property(
        id,
        *b"a1lx",
        &layers.to_payload(),
        false,
    )
}
