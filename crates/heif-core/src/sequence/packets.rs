// SPDX-License-Identifier: LGPL-3.0-or-later
use super::{AvifTrack, Error, MAX_PACKET, Reader, Result};

// Low-overhead AV1 OBUs with an explicit leb128 size. The decoder still
// validates the AV1 syntax and the tile coverage of every output picture.
pub(super) fn obu(r: &mut Reader<'_>) -> Result<(usize, usize)> {
    let header = r.uint(1)?;
    if header & 0x83 != 2 {
        return Err(Error::Invalid("OBU header"));
    }
    if header & 4 != 0 && r.uint(1)? & 7 != 0 {
        return Err(Error::Invalid("OBU extension"));
    }
    let mut len = 0u64;
    for shift in (0..56).step_by(7) {
        let byte = r.uint(1)? as u64;
        len |= (byte & 127) << shift;
        if byte < 128 {
            let payload = r.take(usize::try_from(len).map_err(|_| Error::Limit)?)?;
            return Ok((header >> 3, payload.len()));
        }
    }
    Err(Error::Invalid("OBU size"))
}

// Some writers put the next frame header and its first tile group at
// the end of the preceding sample. Only move a boundary when there are
// exactly two tiled frames, followed by continuation tiles and padding.
// Never remove bytes, relabel decoder timestamps or reuse a previous frame.
pub(super) fn boundary(left: &[u8], right: &[u8]) -> Result<usize> {
    if right.first() != Some(&0x22) {
        return Ok(left.len());
    }
    let split = tiled_pair(left)?;
    let mut r = Reader(right);
    while let Some(first) = r.0.first() {
        match obu(&mut r)? {
            (4, 1..) if *first == 0x22 => {}
            (15, _) => {}
            _ => return Err(Error::Unsupported("mixed frame continuation")),
        }
    }
    Ok(split)
}

fn tiled_pair(left: &[u8]) -> Result<usize> {
    let mut r = Reader(left);
    let mut headers = 0;
    let mut tiles = 0;
    let mut split = 0;
    while let Some(first) = r.0.first() {
        let offset = left.len() - r.0.len();
        let (kind, size) = obu(&mut r)?;
        match kind {
            1 | 2 if headers == 0 => {}
            3 if *first == 0x1a && size > 0 && (headers == 0 || (headers == 1 && tiles > 0)) => {
                split = offset;
                headers += 1;
                tiles = 0;
            }
            4 if *first == 0x22 && size > 0 && headers > 0 => tiles += 1,
            15 => {}
            _ => return Err(Error::Unsupported("ambiguous frame boundary")),
        }
    }
    if headers != 2 || tiles == 0 {
        return Err(Error::Unsupported("incomplete tiled frame pair"));
    }
    Ok(split)
}

impl<'a> AvifTrack<'a> {
    /// Keep callback-owned input alive only through the codec's copy.
    /// Ordinary low-overhead AV1 requires one read. Fetch an adjacent
    /// packet only for the two halves of a split tiled frame.
    #[doc(hidden)]
    pub fn with_decoder_input<T>(
        &self,
        index: usize,
        restart: bool,
        send: impl FnOnce(&[u8], &[u8]) -> T,
    ) -> Result<T> {
        if self.reader.is_none() {
            let (prefix, bytes) = if restart {
                self.sync_decoder_input(index)?
            } else {
                self.decoder_input(index)?
            };
            return Ok(send(prefix, bytes));
        }
        let range = self
            .description_range(index)
            .ok_or(Error::Invalid("sample index"))?;
        let bytes = self.packet_data(index)?;
        let prev;
        let prefix = if index != range.start && bytes.first() == Some(&0x22) {
            if restart {
                return Err(Error::Unsupported("dependent sync sample"));
            }
            prev = self.packet_data(index - 1)?;
            &prev[boundary(&prev, &bytes)?..]
        } else if restart || index == range.start {
            if index != range.start && !self.samples[index].is_sync {
                return Err(Error::Unsupported("dependent sync sample"));
            }
            self.sample_entry(index)
                .ok_or(Error::Missing("av1C"))?
                .av1_config
                .get(4..)
                .ok_or(Error::Invalid("track av1C"))?
        } else {
            &[][..]
        };
        let end = if index + 1 < range.end && tiled_pair(&bytes).is_ok() {
            let next = self.packet_data(index + 1)?;
            boundary(&bytes, &next)?
        } else {
            bytes.len()
        };
        if prefix.len() > MAX_PACKET - end {
            return Err(Error::Limit);
        }
        Ok(send(prefix, &bytes[..end]))
    }

    /// AV1 input for a new decoder at a declared sync sample. Supply the
    /// sample description's config OBUs again. A tile continuation depends
    /// on an earlier sample, so the caller must restart further back.
    pub fn sync_decoder_input(&self, index: usize) -> Result<(&'a [u8], &'a [u8])> {
        let (prefix, payload) = self.decoder_input(index)?;
        if self.description_range(index).unwrap().start == index {
            return Ok((prefix, payload));
        }
        if !self.samples[index].is_sync || !prefix.is_empty() {
            return Err(Error::Unsupported("dependent sync sample"));
        }
        let config = self
            .sample_entry(index)
            .unwrap()
            .av1_config
            .get(4..)
            .ok_or(Error::Invalid("track av1C"))?;
        if config.len() > MAX_PACKET - payload.len() {
            return Err(Error::Limit);
        }
        Ok((config, payload))
    }

    /// Borrow the two slices to send to AV1 as one temporal unit. The first
    /// slice holds configuration OBUs or a tiled frame's preceding fragment.
    /// Use [Self::samples] instead to read the unmodified container extents.
    pub fn decoder_input(&self, index: usize) -> Result<(&'a [u8], &'a [u8])> {
        let samples = self.samples();
        let bytes = samples
            .get(index)
            .ok_or(Error::Invalid("sample index"))?
            .bytes;
        let prefix = if self.description_range(index).unwrap().start == index {
            self.sample_entry(index)
                .unwrap()
                .av1_config
                .get(4..)
                .ok_or(Error::Invalid("track av1C"))?
        } else {
            let prev = samples[index - 1].bytes;
            &prev[boundary(prev, bytes)?..]
        };
        let payload = if let Some(next) = samples
            .get(index + 1)
            .filter(|n| n.description_index == samples[index].description_index)
        {
            &bytes[..boundary(bytes, next.bytes)?]
        } else {
            bytes
        };
        if prefix
            .len()
            .checked_add(payload.len())
            .ok_or(Error::Limit)?
            > MAX_PACKET
        {
            return Err(Error::Limit);
        }
        Ok((prefix, payload))
    }
}

#[cfg(test)]
mod tests {
    use super::boundary;
    #[test]
    fn only_an_unambiguous_tile_continuation_moves_the_boundary() {
        let pair = [26, 1, 0, 34, 1, 1, 26, 1, 0, 34, 1, 2];
        let tail = [34, 1, 3, 122, 1, 0];
        assert_eq!(boundary(&pair, &tail), Ok(6));
        assert_eq!(boundary(&pair, &pair), Ok(pair.len()));
        assert!(boundary(&pair[..6], &tail).is_err());
        assert!(boundary(&pair, &tail[..2]).is_err());
        assert!(boundary(&pair, &[34, 1, 3, 26, 1, 0]).is_err());
        assert!(boundary(&pair, &[34, 0]).is_err());
        assert!(boundary(&pair[..9], &tail).is_err());
    }
}
