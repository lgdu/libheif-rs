// SPDX-License-Identifier: LGPL-3.0-or-later
use super::*;
use crate::{FileType, SequenceConfig, SequencePlays, SequenceWriter};

impl Image {
    /// Encode one unci primary item, preferring the compact profile by
    /// default, like libheif's prefer_uncC_short_form option.
    pub fn encode(&self) -> Result<Vec<u8>> {
        self.encode_with_short_form(true)
    }
    /// Prefer a version 1 RGB or packed YUV profile for an exact match. Fall
    /// back to the full description for tiles, padding or other channels.
    pub fn encode_with_short_form(&self, prefer_short: bool) -> Result<Vec<u8>> {
        self.file(
            &self.encode_packet()?,
            &[],
            0,
            self.short_profile(prefer_short),
        )
    }
    fn short_profile(&self, prefer_short: bool) -> Option<[u8; 4]> {
        if !prefer_short {
            None
        } else if self.layout == Layout::rgb(8, false) {
            Some(*b"rgb3")
        } else if self.layout == Layout::rgb(8, true) {
            Some(*b"rgba")
        } else if self.layout.interleave == Interleave::MultiY || self.layout.block_size != 0 {
            [
                *b"2vuy", *b"yuv2", *b"yvyu", *b"vyuy", *b"yuv1", *b"y210", *b"v210", *b"v410",
            ]
            .into_iter()
            .find(|p| Layout::short(*p).is_ok_and(|l| l == self.layout))
        } else {
            None
        }
    }
    /// Apply an explicitly signalled generic compression method. Requires
    /// the compression feature. Units are independent streams.
    pub fn encode_compressed(&self, encoding: Compression, units: Units) -> Result<Vec<u8>> {
        self.encode_configured(Some(encoding), units, false, &[])
    }

    pub(super) fn encode_configured(
        &self,
        encoding: Option<Compression>,
        units: Units,
        prefer_short: bool,
        sensors: &[boxes::Property],
    ) -> Result<Vec<u8>> {
        let profile = self.short_profile(prefer_short && sensors.is_empty());
        let Some(encoding) = encoding else {
            return self.file_with_sensors(&self.encode_packet()?, &[], 0, profile, sensors);
        };
        let raw = if units == Units::Tile {
            self.encode_grouped()?
        } else {
            self.encode_packet()?
        };
        let (coded, props) = compression::pack(self, &raw, encoding, units)?;
        self.file_with_sensors(
            &coded,
            &props.0,
            if units == Units::Image { 1 } else { 2 },
            profile,
            sensors,
        )
    }
    fn file(
        &self,
        packet: &[u8],
        extras: &[u8],
        extra_count: u8,
        profile: Option<[u8; 4]>,
    ) -> Result<Vec<u8>> {
        self.file_with_sensors(packet, extras, extra_count, profile, &[])
    }
    fn file_with_sensors(
        &self,
        packet: &[u8],
        extras: &[u8],
        extra_count: u8,
        profile: Option<[u8; 4]>,
        sensors: &[boxes::Property],
    ) -> Result<Vec<u8>> {
        let mut w = Writer(Vec::new());
        w.0.try_reserve_exact(packet.len() + self.layout.check()? + extras.len() + 512)
            .map_err(|_| Error::Limit)?;
        FileType::new(*b"mif1", 0, &[*b"mif1", *b"iso8"])
            .map_err(|_| BAD)?
            .write_to(&mut w.0)
            .map_err(|_| Error::Limit)?;
        let (meta, iprp, ipco, offset) = crate::single::start_item(&mut w, b"unci", packet.len());
        let first_size_property = if let Some(profile) = profile {
            let pos = w.start(b"uncC");
            w.u32(1 << 24);
            w.0.extend_from_slice(&profile);
            w.end(pos);
            2
        } else {
            self.layout.write_properties(&mut w);
            3 + u8::from(self.layout.pattern.is_some())
        };
        // Sensor boxes are nonessential and require explicit cmpd indices.
        if sensors.len()
            + usize::from(first_size_property + extra_count + u8::from(self.color.is_some()))
            > crate::item::MAX_PROPERTIES
        {
            return Err(Error::Limit);
        }
        for sensor in sensors {
            if !matches!(&sensor.kind(), b"splz" | b"sbpm" | b"snuc") {
                return Err(BAD);
            }
            let bytes = sensor.encode()?;
            if w.0.len() + bytes.len() > MAX_BYTES {
                return Err(Error::Limit);
            }
            w.0.try_reserve(bytes.len()).map_err(|_| Error::Limit)?;
            w.0.extend_from_slice(&bytes);
        }
        let ispe = w.start(b"ispe");
        w.u32(0);
        w.u32(self.width);
        w.u32(self.height);
        w.end(ispe);
        if let Some(color) = self.color {
            let colr = w.start(b"colr");
            w.0.extend_from_slice(b"nclx");
            w.u16(color.primaries);
            w.u16(color.transfer);
            w.u16(color.matrix);
            w.0.push(u8::from(color.full_range) << 7);
            w.end(colr);
        }
        w.0.extend_from_slice(extras);
        w.end(ipco);
        let ipma = w.start(b"ipma");
        w.u32(0);
        w.u32(1);
        w.u16(1);
        let ispe = first_size_property + sensors.len() as u8;
        let last = ispe + u8::from(self.color.is_some());
        w.0.push(last + extra_count);
        for i in 1..first_size_property {
            w.0.push(0x80 | i)
        }
        w.0.extend(first_size_property..=ispe);
        if self.color.is_some() {
            w.0.push(last)
        }
        for n in 1..=extra_count {
            w.0.push(0x80 | (last + n))
        }
        w.end(ipma);
        w.end(iprp);
        w.end(meta);
        w.patch(offset, w.0.len() + 8);
        w.leaf(b"mdat", packet);
        Ok(w.0)
    }
    pub fn decode(data: &[u8]) -> Result<Self> {
        Self::decode_with_byte_budget(data, usize::MAX)
    }

    /// Bound the combined sizes of the complete uncompressed sample (including
    /// all row and tile padding) and the destination planes. The sample counts
    /// even if borrowed. For display transforms also bound the sum of stored
    /// and displayed planes. This does not account for input, metadata, allocator
    /// overhead or codec scratch memory. The separate hard limits still apply.
    pub fn decode_with_byte_budget(data: &[u8], max_bytes: usize) -> Result<Self> {
        let item = PrimaryItem::parse(data)?;
        let transform = if item.has_transform {
            Some(crate::ImageIndex::parse(data)?.raster_transform(item.id)?)
        } else {
            None
        };
        let raw = item.coded_view().decode_unc(None, max_bytes, |range| {
            item.data.get(range).ok_or(Error::Truncated)
        })?;
        match transform {
            Some(t) => raw.render(t, max_bytes),
            None => Ok(raw),
        }
    }
}

impl PrimaryItem<'_> {
    /// Number of independently addressable columns and rows. Where compressed
    /// streams cross storage tiles the only readable tile is the full image.
    /// This metadata query does not allocate tiles or promise that the
    /// declared dimensions fit the decoder's resource limits.
    pub fn uncompressed_tiling(&self) -> Result<(u32, u32)> {
        let mut r = Reader(self.unc_config()?);
        let (version, _) = r.full(1, 0)?;
        let profile = r.fourcc()?;
        let (cols, rows, interleave) = if version == 0 {
            let c = boxes::Configuration::read(&mut r, profile)?;
            (c.columns, c.rows, c.interleave)
        } else {
            (1, 1, Layout::short(profile)?.interleave)
        };
        r.end()?;
        let index = compression::Directory::parse(self, cols, rows, interleave)?;
        Ok(if index.as_ref().is_some_and(|d| !d.independent()) {
            (1, 1)
        } else {
            (cols, rows)
        })
    }

    /// Decode all planes of this untransformed, resolved unci item.
    pub fn decode_uncompressed(&self) -> Result<Image> {
        self.decode_unc(None, usize::MAX, |range| {
            self.data.get(range).ok_or(Error::Truncated)
        })
    }

    /// Decode one tile of the grid returned by [Self::uncompressed_tiling].
    /// Validate the complete directory, even for independent tile reads.
    pub fn decode_uncompressed_tile(&self, col: u32, row: u32) -> Result<Image> {
        self.decode_unc(Some((col, row)), usize::MAX, |range| {
            self.data.get(range).ok_or(Error::Truncated)
        })
    }

    /// Byte ranges relative to the item data for one independently
    /// compressed tile. A plain packet needs the normal layout reader.
    /// Validate the entire directory before requesting any media bytes.
    pub fn uncompressed_tile_ranges(
        &self,
        col: u32,
        row: u32,
    ) -> Result<Option<Vec<std::ops::Range<usize>>>> {
        let (layout, index) = self.unc_storage(Some((col, row)))?;
        let Some(index) = index else {
            return Ok(None);
        };
        layout.packet_size(self.width, self.height)?;
        let units = index.selected(Some((row * layout.columns + col) as usize))?;
        let mut ranges = Vec::new();
        ranges
            .try_reserve_exact(units.len())
            .map_err(|_| Error::Limit)?;
        // Directory::parse checked both endpoints against the item length.
        for unit in units {
            ranges.push(unit.offset as usize..(unit.offset + unit.size) as usize);
        }
        Ok(Some(ranges))
    }

    fn unc_storage(
        &self,
        tile: Option<(u32, u32)>,
    ) -> Result<(Layout, Option<compression::Directory>)> {
        let layout = match self.uncompressed_layout() {
            Ok(l) => l,
            Err(err @ (Error::Limit | Error::Invalid(_))) if tile.is_some() => {
                // An oversized storage layout can still advertise a single
                // logical tile. Reject invalid coordinates before expansion.
                let (cols, rows) = self.uncompressed_tiling()?;
                if tile.is_some_and(|(x, y)| x >= cols || y >= rows) {
                    return Err(Error::Invalid("uncompressed tile index"));
                }
                return Err(err);
            }
            Err(e) => return Err(e),
        };
        let index =
            compression::Directory::parse(self, layout.columns, layout.rows, layout.interleave)?;
        let whole = index.as_ref().is_some_and(|d| !d.independent());
        if let Some((x, y)) = tile {
            if x >= layout.columns || y >= layout.rows || (whole && (x, y) != (0, 0)) {
                return Err(Error::Invalid("uncompressed tile index"));
            }
        }
        Ok((layout, index))
    }

    pub(super) fn decode_unc<'a>(
        &self,
        tile: Option<(u32, u32)>,
        budget: usize,
        read: impl FnMut(std::ops::Range<usize>) -> Result<&'a [u8]>,
    ) -> Result<Image> {
        let (mut layout, index) = self.unc_storage(tile)?;
        let whole = index.as_ref().is_some_and(|d| !d.independent());
        let (mut w, mut h) = (self.width, self.height);
        let packet = layout.packet_size(w, h)?;
        if budget != usize::MAX
            && layout.plane_bytes(w, h)? > budget.checked_sub(packet).ok_or(Error::Limit)?
        {
            return Err(Error::Limit);
        }
        let mut image = if let Some(dir) = index {
            let n = tile.map(|(x, y)| (y * layout.columns + x) as usize);
            let data = dir.expand(n, packet, read)?;
            if let Some((col, row)) = tile.filter(|_| !whole) {
                w /= layout.columns;
                h /= layout.rows;
                layout.local_tile((self.width, self.height), col, row)?;
            }
            if whole {
                layout.decode_packet(w, h, &data)?
            } else {
                layout.decode_grouped(w, h, &data)?
            }
        } else if let Some((x, y)) = tile {
            layout.decode_tile(w, h, &self.data, x, y)?
        } else {
            layout.decode_packet(w, h, &self.data)?
        };
        image.color = self.color;
        Ok(image)
    }

    /// A single coded raster for a caller that resolves the auxiliary
    /// graph independently. Keep normal uncompressed image reads strict.
    #[doc(hidden)]
    pub fn uncompressed_raster(&self) -> PrimaryItem<'_> {
        let mut raster = self.coded_view();
        raster.has_auxiliary = false;
        raster.auxiliary_type = None;
        raster
    }

    fn unc_config(&self) -> Result<&[u8]> {
        if &self.kind != b"unci"
            || self.has_transform
            || self.has_auxiliary
            || self.auxiliary_type.is_some()
        {
            return Err(Error::Unsupported("uncompressed primary item"));
        }
        if self.hevc_config.is_some() || self.av1_config.is_some() {
            return Err(BAD);
        }
        self.unc_c.ok_or(Error::Missing("uncC"))
    }

    /// Inspect channels without allocating pixels or validating a storage
    /// size. Decoding still requires the stricter [Self::uncompressed_layout].
    pub fn uncompressed_channels(&self) -> Result<(Vec<Component>, Sampling)> {
        let l = Layout::describe(self.cmpd, self.unc_config()?, self.cpat)?;
        Ok((l.components, l.sampling))
    }

    pub fn uncompressed_layout(&self) -> Result<Layout> {
        Layout::parse_properties(self.cmpd, self.unc_config()?, self.cpat)
    }
}

/// Fixed-description uncv encoder. For multiple descriptions use
/// SequenceWriter with SequenceConfig::Uncompressed and Image::encode_packet.
pub struct SequenceEncoder {
    writer: SequenceWriter,
    width: u16,
    height: u16,
    color: Option<Nclx>,
    layout: Layout,
}
impl SequenceEncoder {
    pub fn new(
        width: u16,
        height: u16,
        scale: u32,
        plays: SequencePlays,
        layout: Layout,
        color: Option<Nclx>,
    ) -> Result<Self> {
        layout.packet_size(width.into(), height.into())?;
        let writer = SequenceWriter::with_optional_color(width, height, scale, plays, color)?;
        Ok(Self {
            writer,
            width,
            height,
            layout,
            color,
        })
    }
    pub fn push_frame(&mut self, image: &Image, duration: u32) -> Result<()> {
        if image.layout != self.layout
            || image.color != self.color
            || duration == 0
            || (image.width, image.height) != (self.width.into(), self.height.into())
        {
            return Err(BAD);
        }
        self.writer
            .push_sample(&image.encode_packet()?, duration, true)
    }
    pub fn finish(self) -> Result<Vec<u8>> {
        self.writer
            .finish(SequenceConfig::Uncompressed(&self.layout), None)
    }
}

#[cfg(test)]
#[path = "tiles_tests.rs"]
mod tiles_tests;
