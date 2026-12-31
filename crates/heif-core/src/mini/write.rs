// SPDX-License-Identifier: LGPL-3.0-or-later
use super::*;
use crate::{GridTransform, writer::Writer};
#[derive(Default)]
struct Bits {
    bytes: Vec<u8>,
    used: u8,
}
impl Bits {
    fn push(&mut self, v: u32, n: usize) {
        for k in (0..n).rev() {
            if self.used == 0 {
                self.bytes.push(0)
            }
            let pos = self.bytes.len() - 1;
            self.bytes[pos] |= (((v >> k) & 1) as u8) << (7 - self.used);
            self.used = (self.used + 1) % 8;
        }
    }
}

/// Collapse ordered irot/imir properties to an EXIF orientation. Other
/// properties (including ispe) do not participate in the composition.
pub fn orientation<'a>(properties: impl IntoIterator<Item = ([u8; 4], &'a [u8])>) -> Result<u8> {
    let mut value = 1;
    for (kind, data) in properties {
        let next = match (&kind, data) {
            (b"irot", [n @ 0..=3]) => [1, 8, 3, 6][*n as usize],
            (b"imir", [0]) => 4,
            (b"imir", [1]) => 2,
            (b"irot" | b"imir", _) => return Err(Error::Invalid("orientation property")),
            _ => continue,
        };
        value = GridTransform::concat_orientation(value, next);
    }
    Ok(value)
}

impl<'a> MiniImage<'a> {
    /// Construct the minimized container around a compressed AV1 or HEVC
    /// sample. This checks header fields on write, without decoding the data.
    pub fn new(
        brand: [u8; 4],
        (width, height): (u32, u32),
        chroma: u8,
        depth: u8,
        config: &'a [u8],
        packet: &'a [u8],
    ) -> Result<Self> {
        let av1 = match &brand {
            b"avif" => true,
            b"heic" => false,
            _ => return Err(Error::Unsupported("mini codec")),
        };
        Ok(Self {
            width,
            height,
            depth,
            chroma,
            av1,
            orientation: 1,
            centered: [false; 2],
            color: Nclx {
                primaries: 1,
                transfer: 13,
                matrix: if chroma == 0 { 2 } else { 6 },
                full_range: true,
            },
            explicit_cicp: false,
            icc: &[],
            exif: &[],
            xmp: &[],
            compressed_metadata: false,
            premultiplied: false,
            main: Picture { config, packet },
            alpha: None,
        })
    }

    pub fn set_alpha(&mut self, config: &'a [u8], packet: &'a [u8], premultiplied: bool) {
        self.alpha = Some(Picture { config, packet });
        self.premultiplied = premultiplied;
    }

    pub(super) fn checked_sizes(&self) -> Result<(u32, usize, usize, usize)> {
        let alpha = self.alpha.is_some();
        let aux = self.alpha.unwrap_or(Picture {
            config: &[],
            packet: &[],
        });
        let exif = !self.exif.is_empty();
        let xmp = !self.xmp.is_empty();
        let dimension = self.width.max(self.height);
        if self.width == 0
            || self.height == 0
            || dimension > 32768
            || u64::from(self.width) * u64::from(self.height) > crate::item::MAX_DERIVED_PIXELS
            || self.chroma > 3
            || !(1..=8).contains(&self.orientation)
            || !matches!(self.depth, 8 | 10 | 12)
            || (self.centered[0] && !matches!(self.chroma, 1 | 2))
            || (self.centered[1] && self.chroma != 1)
            || self.main.packet.is_empty()
            || (alpha && aux.packet.is_empty())
            || (!alpha && self.premultiplied)
            || (self.compressed_metadata && !(exif || xmp))
        {
            return Err(Error::Invalid("mini fields"));
        }
        let metadata = self.icc.len().max(self.exif.len()).max(self.xmp.len());
        let config = self.main.config.len().max(aux.config.len());
        let data = (self.main.packet.len() - 1).max(aux.packet.len());
        if metadata > 1 << 20 || config >= 1 << 12 || data >= 1 << 28 {
            return Err(Error::Limit);
        }
        Ok((dimension, metadata, config, data))
    }

    /// Serialize a version-zero integer image. Use the smallest field widths
    /// that can hold all declared lengths, including the non-biased Alpha size.
    pub fn encode(&self) -> Result<Vec<u8>> {
        let alpha = self.alpha.is_some();
        let aux = self.alpha.unwrap_or(Picture {
            config: &[],
            packet: &[],
        });
        let (icc, exif, xmp) = (
            !self.icc.is_empty(),
            !self.exif.is_empty(),
            !self.xmp.is_empty(),
        );
        let (dimension, metadata, config, data) = self.checked_sizes()?;
        let color = self.color;
        let values = [color.primaries, color.transfer, color.matrix];
        let cicp = self.explicit_cicp
            || values
                != [
                    if icc { 2 } else { 1 },
                    if icc { 2 } else { 13 },
                    if self.chroma == 0 { 2 } else { 6 },
                ];
        let mut bits = Bits::default();
        bits.push(0, 4);
        for flag in [color.full_range, alpha, cicp, false, icc, exif, xmp] {
            bits.push(flag.into(), 1);
        }
        bits.push(self.chroma.into(), 2);
        bits.push((self.orientation - 1).into(), 3);
        bits.push((dimension > 128).into(), 1);
        let n = if dimension > 128 { 15 } else { 7 };
        bits.push(self.width - 1, n);
        bits.push(self.height - 1, n);
        if matches!(self.chroma, 1 | 2) {
            bits.push(self.centered[0].into(), 1);
        }
        if self.chroma == 1 {
            bits.push(self.centered[1].into(), 1);
        }
        bits.push((self.depth > 8).into(), 1);
        if self.depth > 8 {
            bits.push((self.depth - 9).into(), 3);
        }
        if alpha {
            bits.push(self.premultiplied.into(), 1);
        }
        if cicp {
            for v in values {
                bits.push(
                    u8::try_from(v)
                        .map_err(|_| Error::Invalid("mini CICP"))?
                        .into(),
                    8,
                );
            }
        }
        let m = if metadata > 1024 { 20 } else { 10 };
        let c = if config > 7 { 12 } else { 3 };
        let d = if data >= 32768 { 28 } else { 15 };
        if metadata > 0 {
            bits.push((m == 20).into(), 1);
        }
        bits.push((c == 12).into(), 1);
        bits.push((d == 28).into(), 1);
        if icc {
            bits.push(self.icc.len() as u32 - 1, m);
        }
        bits.push(self.main.config.len() as u32, c);
        bits.push(self.main.packet.len() as u32 - 1, d);
        if alpha {
            bits.push(aux.packet.len() as u32, d);
            bits.push(aux.config.len() as u32, c);
        }
        if exif || xmp {
            bits.push(self.compressed_metadata.into(), 1);
        }
        if exif {
            bits.push(self.exif.len() as u32 - 1, m);
        }
        if xmp {
            bits.push(self.xmp.len() as u32 - 1, m);
        }
        let fields = [
            bits.bytes.as_slice(),
            self.main.config,
            aux.config,
            self.icc,
            aux.packet,
            self.main.packet,
            self.exif,
            self.xmp,
        ];
        let mut out = Writer(Vec::new());
        out.0
            .try_reserve_exact(24 + fields.iter().map(|b| b.len()).sum::<usize>())
            .map_err(|_| Error::Limit)?;
        out.leaf(b"ftyp", if self.av1 { b"mif3avif" } else { b"mif3heic" });
        let pos = out.start(b"mini");
        for data in fields {
            out.0.extend_from_slice(data);
        }
        out.end(pos);
        Ok(out.0)
    }
}
