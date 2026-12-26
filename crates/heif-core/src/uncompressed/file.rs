// SPDX-License-Identifier: LGPL-3.0-or-later
use super::*;
use crate::{FileType, SequenceConfig, SequencePlays, SequenceWriter};

impl Image {
    /// Encode one unci primary item, preferring the compact profile by
    /// default, like libheif's prefer_uncC_short_form option.
    pub fn encode(&self) -> Result<Vec<u8>> {
        self.encode_with_short_form(true)
    }
    /// Prefer the version 1 rgb3/rgba profile for an exact match. Fall
    /// back to the full description for tiles, padding or other channels.
    pub fn encode_with_short_form(&self, prefer_short: bool) -> Result<Vec<u8>> {
        let profile = if !prefer_short {
            None
        } else if self.layout == Layout::rgb(8, false) {
            Some(*b"rgb3")
        } else if self.layout == Layout::rgb(8, true) {
            Some(*b"rgba")
        } else {
            None
        };
        self.file(&self.encode_packet()?, &[], 0, profile)
    }
    /// Apply an explicitly signalled generic compression method. Requires
    /// the compression feature. Units are independent streams.
    pub fn encode_compressed(&self, encoding: Compression, units: Units) -> Result<Vec<u8>> {
        let (coded, props) = compression::pack(self, &self.encode_packet()?, encoding, units)?;
        self.file(
            &coded,
            &props.0,
            if units == Units::Image { 1 } else { 2 },
            None,
        )
    }
    fn file(
        &self,
        packet: &[u8],
        extras: &[u8],
        extra_count: u8,
        profile: Option<[u8; 4]>,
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
        let ispe = first_size_property;
        let last = ispe + u8::from(self.color.is_some());
        w.0.push(last + extra_count);
        for i in 1..ispe {
            w.0.push(0x80 | i)
        }
        w.0.push(ispe);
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
        let item = PrimaryItem::parse(data)?;
        let layout = item.uncompressed_layout()?;
        let mut image = layout.decode_packet(
            item.width,
            item.height,
            &item.uncompressed_data(&layout, None)?,
        )?;
        image.color = item.color;
        Ok(image)
    }
}

impl PrimaryItem<'_> {
    /// Decode a single tile without decoding its neighbours. Compressed
    /// tiles must have their own streams. The entire unit directory is
    /// checked even when only a subset of streams is expanded.
    pub fn decode_uncompressed_tile(&self, col: u32, row: u32) -> Result<Image> {
        let mut l = self.uncompressed_layout()?;
        if col >= l.columns || row >= l.rows {
            return Err(Error::Invalid("uncompressed tile index"));
        }
        let mut image = if self.cmp_c.is_some() {
            let data = self.uncompressed_data(&l, Some((row * l.columns + col) as usize))?;
            let (w, h) = (self.width / l.columns, self.height / l.rows);
            l.columns = 1;
            l.rows = 1;
            l.decode_packet(w, h, &data)?
        } else {
            l.decode_tile(
                self.width,
                self.height,
                &self.uncompressed_data(&l, None)?,
                col,
                row,
            )?
        };
        image.color = self.color;
        Ok(image)
    }

    pub fn uncompressed_layout(&self) -> Result<Layout> {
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
        let layout = Layout::parse_properties(
            self.cmpd,
            self.unc_c.ok_or(Error::Missing("uncC"))?,
            self.cpat,
        )?;
        layout.check()?;
        Ok(layout)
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
