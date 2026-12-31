// SPDX-License-Identifier: LGPL-3.0-or-later
//! Expand an Annex O image to the item graph used by ordinary HEIF consumers.
use super::{Error, HevcEntry, MiniImage, Result};
use crate::{GridTransform, TextCompression, writer::Writer};

impl MiniImage<'_> {
    /// Build a regular HEIF document for the image, its independent Alpha,
    /// colour tags and metadata. The original compressed picture samples are
    /// copied verbatim. Item numbers and property slots follow Annex O.
    ///
    /// An ordinary Exif item has no content-encoding field, so compressed
    /// Exif must be decoded here (requires the compression feature). The
    /// caller bounds the resulting Exif bytes. XMP keeps its MIME encoding.
    /// Keep the original mini file to retain mini-only chroma centering flags.
    pub fn expand(&self, exif_limit: usize) -> Result<Vec<u8>> {
        self.checked_sizes()?;
        let (codec, config, brands) = if self.av1 {
            (b"av01", b"av1C", b"avif\0\0\0\0mif1avif")
        } else {
            (b"hvc1", b"hvcC", b"heic\0\0\0\0mif1heic")
        };
        for pic in [Some(self.main), self.alpha].into_iter().flatten() {
            if self.av1 {
                if pic.config.len() < 4 || pic.config[0] != 0x81 {
                    return Err(Error::Invalid("mini av1C"));
                }
            } else {
                HevcEntry::parse(pic.config)?;
            }
        }
        let uncompressed;
        let exif = if self.compressed_metadata && !self.exif.is_empty() {
            uncompressed = TextCompression::Deflate.unpack(self.exif, exif_limit.min(1 << 28))?;
            if uncompressed.is_empty() {
                return Err(Error::Invalid("empty mini Exif"));
            }
            uncompressed.as_slice()
        } else if self.exif.len() > exif_limit {
            return Err(Error::Limit);
        } else {
            self.exif
        };
        let mut parts = vec![(1u16, codec, self.main.packet)];
        if let Some(aux) = self.alpha {
            parts.push((2, codec, aux.packet));
        }
        if !exif.is_empty() {
            parts.push((6, b"Exif", exif));
        }
        if !self.xmp.is_empty() {
            parts.push((7, b"mime", self.xmp));
        }

        let mut w = Writer(Vec::new());
        let size = parts.iter().map(|p| p.2.len()).sum::<usize>()
            + self.icc.len()
            + self.main.config.len()
            + self.alpha.map_or(0, |p| p.config.len());
        w.0.try_reserve_exact(size + 1024)
            .map_err(|_| Error::Limit)?;
        w.leaf(b"ftyp", brands);
        let meta = w.start(b"meta");
        w.u32(0);
        w.leaf(b"hdlr", b"\0\0\0\0\0\0\0\0pict\0\0\0\0\0\0\0\0\0\0\0\0\0");
        w.leaf(b"pitm", &[0, 0, 0, 0, 0, 1]);
        let table = w.start(b"iinf");
        w.u32(0);
        w.u16(parts.len() as u16);
        for &(id, kind, _) in &parts {
            let entry = w.start(b"infe");
            w.u32(2 << 24);
            w.u16(id);
            w.u16(0);
            w.0.extend_from_slice(kind);
            w.0.push(0);
            if id == 7 {
                w.0.extend_from_slice(b"application/rdf+xml\0");
                if self.compressed_metadata {
                    w.0.extend_from_slice(b"deflate");
                }
                w.0.push(0);
            }
            w.end(entry);
        }
        w.end(table);
        if parts.len() > 1 {
            let refs = w.start(b"iref");
            w.u32(0);
            for &(id, _, _) in &parts[1..] {
                let pos = w.start(if id == 2 { b"auxl" } else { b"cdsc" });
                w.u16(id);
                w.u16(1);
                w.u16(1);
                w.end(pos);
            }
            if self.premultiplied {
                w.leaf(b"prem", &[0, 1, 0, 1, 0, 2]);
            }
            w.end(refs);
        }
        self.properties(&mut w, config)?;
        let iloc = w.start(b"iloc");
        w.u32(0);
        w.u16(0x4400);
        w.u16(parts.len() as u16);
        let mut offsets = Vec::new();
        for &(id, _, bytes) in &parts {
            w.u16(id);
            w.u16(0);
            w.u16(1);
            offsets.push(w.0.len());
            w.u32(0);
            w.u32(bytes.len() as u32);
        }
        w.end(iloc);
        w.end(meta);
        let mdat = w.start(b"mdat");
        for (pos, (_, _, bytes)) in offsets.into_iter().zip(parts) {
            w.patch(pos, w.0.len());
            w.0.extend_from_slice(bytes);
        }
        w.end(mdat);
        Ok(w.0)
    }

    fn properties(&self, w: &mut Writer, config: &[u8; 4]) -> Result<()> {
        use GridTransform::{Mirror, Rotate};
        let iprp = w.start(b"iprp");
        let ipco = w.start(b"ipco");
        w.leaf(config, self.main.config);
        let ispe = w.start(b"ispe");
        w.u32(0);
        w.u32(self.width);
        w.u32(self.height);
        w.end(ispe);
        let n = if self.chroma == 0 { 1 } else { 3 };
        let pixi = w.start(b"pixi");
        w.u32(0);
        w.0.push(n);
        w.0.extend_from_slice(&[self.depth; 3][..n as usize]);
        w.end(pixi);
        let colr = w.start(b"colr");
        w.0.extend_from_slice(b"nclx");
        w.u16(self.color.primaries);
        w.u16(self.color.transfer);
        w.u16(self.color.matrix);
        w.0.push(u8::from(self.color.full_range) << 7);
        w.end(colr);
        // Keep the slot numbers. The second, alternate colour profile or
        // its placeholder is optional for native sample readers.
        if self.icc.is_empty() {
            w.leaf(b"free", &[]);
        } else {
            let colr = w.start(b"colr");
            w.0.extend_from_slice(b"prof");
            w.0.extend_from_slice(self.icc);
            w.end(colr);
        }
        if let Some(aux) = self.alpha {
            w.leaf(config, aux.config);
            w.leaf(
                b"auxC",
                b"\0\0\0\0urn:mpeg:mpegB:cicp:systems:auxiliary:alpha\0",
            );
            w.leaf(b"free", &[]);
        }
        let ops = GridTransform::from_exif_orientation(self.orientation)?;
        let first = if self.alpha.is_some() { 9 } else { 6 };
        for op in ops {
            match *op {
                Rotate(turns) => w.leaf(b"irot", &[turns]),
                Mirror(axis) => w.leaf(b"imir", &[axis]),
                _ => return Err(Error::Unsupported("mini transform")),
            }
        }
        w.end(ipco);
        let ipma = w.start(b"ipma");
        w.u32(0);
        w.u32(1 + u32::from(self.alpha.is_some()));
        let mut assign = |id, list: &[u8]| {
            w.u16(id);
            w.0.push((list.len() + ops.len()) as u8);
            w.0.extend_from_slice(list);
            w.0.extend((0..ops.len() as u8).map(|i| 0x80 | (first + i)));
        };
        assign(1, &[0x81, 2, 3, 0x84, 5]);
        if self.alpha.is_some() {
            assign(2, &[0x86, 2, 0x87, 8]);
        }
        w.end(ipma);
        w.end(iprp);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ImageIndex;

    #[test]
    fn ordinary_directory_retains_untransformed_payloads() {
        let mut m =
            MiniImage::new(*b"avif", (11, 17), 1, 10, &[0x81, 0, 0x4c, 0], b"coded").unwrap();
        m.set_alpha(&[0x81, 0, 0x5c, 0], b"coverage", true);
        m.icc = b"profile";
        m.exif = b"\0\0\0\x06Exif\0\0MM\0*";
        m.xmp = b"<xmp/>";
        for o in 1..=8 {
            m.orientation = o;
            let mini = m.encode().unwrap();
            let input = MiniImage::parse(&mini).unwrap();
            let data = input.expand(m.exif.len()).unwrap();
            let graph = ImageIndex::parse(&data).unwrap();
            assert_eq!(
                graph.items().iter().map(|i| i.id).collect::<Vec<_>>(),
                [1, 2, 6, 7]
            );
            assert_eq!(graph.alpha_image_id(1).unwrap(), Some(2));
            assert!(
                graph
                    .references()
                    .any(|r| r.kind == *b"prem" && r.from == 1 && r.to == 2)
            );
            assert_eq!(graph.primary().unwrap().data.as_ref(), b"coded");
            assert_eq!(graph.resolve(2).unwrap().data.as_ref(), b"coverage");
            assert_eq!(graph.raw_item_data(6, 100).unwrap().as_ref(), m.exif);
            assert_eq!(graph.raw_item_data(7, 100).unwrap().as_ref(), m.xmp);
            for id in [1, 2] {
                let p = graph.associated_properties(id).unwrap();
                assert_eq!(
                    super::super::orientation(p.iter().map(|b| (b.kind, b.payload))).unwrap(),
                    o
                );
                if id == 1 {
                    assert_eq!(p[4].payload, b"profprofile");
                }
            }
            assert_eq!(input.expand(m.exif.len() - 1), Err(Error::Limit));
        }
    }

    #[cfg(feature = "compression")]
    #[test]
    fn one_compression_flag_preserves_mime_framing_and_bounds_tiff() {
        let mut m = MiniImage::new(*b"avif", (8, 8), 1, 8, &[0x81, 0, 12, 0], b"picture").unwrap();
        let bytes = b"Exif\0\0II*\0".repeat(80);
        let compressed = TextCompression::Deflate.pack(&bytes).unwrap();
        m.exif = &compressed;
        m.xmp = &compressed;
        m.compressed_metadata = true;
        assert_eq!(m.expand(bytes.len() - 1), Err(Error::Limit));
        let data = m.expand(bytes.len()).unwrap();
        let graph = ImageIndex::parse(&data).unwrap();
        assert_eq!(graph.raw_item_data(6, 1000).unwrap().as_ref(), bytes);
        assert_eq!(graph.raw_item_data(7, 1000).unwrap().as_ref(), compressed);
    }
}
