// SPDX-License-Identifier: LGPL-3.0-or-later
//! ISO/IEC 23008-12 Annex O minimized still images. This view is restricted
//! to version 0, implicit AV1 / HEVC codecs and integer SDR samples. It is
//! suitable for metadata inspection, packet remux and native plane extraction.
mod expand;
mod write;
pub use write::orientation;
#[cfg(test)]
mod upstream;
use crate::{
    Boxes, FileType, HevcEntry, ItemError as Error, Nclx, SingleImage,
    boxes::{Reader, Result},
    mux_alpha,
    nal::Bits,
    uncompressed::components::Components,
};

#[derive(Clone, Copy, Debug)]
struct Picture<'a> {
    config: &'a [u8],
    packet: &'a [u8],
}

/// A borrowed minimized image. ICC, Exif and XMP stay in their original
/// byte representation. Exif and XMP may be compressed.
#[derive(Debug)]
pub struct MiniImage<'a> {
    pub width: u32,
    pub height: u32,
    pub depth: u8,
    pub chroma: u8,
    pub color: Nclx,
    /// EXIF orientation 1 through 8, independent of the stored dimensions.
    pub orientation: u8,
    /// Centering flags for subsampled chroma in horizontal and vertical order.
    pub centered: [bool; 2],
    pub explicit_cicp: bool,
    pub icc: &'a [u8],
    pub exif: &'a [u8],
    pub xmp: &'a [u8],
    pub compressed_metadata: bool,
    pub premultiplied: bool,
    av1: bool,
    main: Picture<'a>,
    alpha: Option<Picture<'a>>,
}

impl<'a> MiniImage<'a> {
    pub fn parse(file: &'a [u8]) -> Result<Self> {
        let ftyp = FileType::parse(file).map_err(|_| Error::Invalid("mini file type"))?;
        if ftyp.major_brand != *b"mif3" {
            return Err(Error::Unsupported("mini major brand"));
        }
        let av1 = match &ftyp.minor_version.to_be_bytes() {
            b"avif" => true,
            b"heic" => false,
            _ => return Err(Error::Unsupported("mini codec")),
        };
        let mut boxes = Boxes::new(file);
        let _ = boxes.next().ok_or(Error::Truncated)??;
        let mini = boxes.next().ok_or(Error::Missing("mini"))??;
        if mini.kind != *b"mini" || boxes.next().is_some() {
            return Err(Error::Unsupported("mini file structure"));
        }
        let mut b = Bits(mini.payload, 0);
        // Version, explicit codec types, floating point.
        if b.read(4)? != 0 {
            return Err(Error::Unsupported("mini version or sample type"));
        }
        let full_range = b.read(1)? != 0;
        let alpha = b.read(1)? != 0;
        let cicp = b.read(1)? != 0;
        if b.read(1)? != 0 {
            return Err(Error::Unsupported("mini HDR"));
        }
        let icc = b.read(1)? != 0;
        let exif = b.read(1)? != 0;
        let xmp = b.read(1)? != 0;
        let chroma = b.read(2)? as u8;
        let orientation = 1 + b.read(3)? as u8;
        let dimension = if b.read(1)? == 0 { 7 } else { 15 };
        let width = b.read(dimension)? + 1;
        let height = b.read(dimension)? + 1;
        if u64::from(width) * u64::from(height) > crate::item::MAX_DERIVED_PIXELS {
            return Err(Error::Limit);
        }
        let centered = [
            matches!(chroma, 1 | 2) && b.read(1)? != 0,
            chroma == 1 && b.read(1)? != 0,
        ];
        let depth = if b.read(1)? == 0 {
            8
        } else {
            9 + b.read(3)? as u8
        };
        if !matches!(depth, 8 | 10 | 12) {
            return Err(Error::Unsupported("mini precision"));
        }
        let premultiplied = alpha && b.read(1)? != 0;
        let color = Nclx {
            primaries: if cicp {
                b.read(8)? as u16
            } else if icc {
                2
            } else {
                1
            },
            transfer: if cicp {
                b.read(8)? as u16
            } else if icc {
                2
            } else {
                13
            },
            matrix: if cicp {
                b.read(8)? as u16
            } else if chroma == 0 {
                2
            } else {
                6
            },
            full_range,
        };
        let meta = if (icc || exif || xmp) && b.read(1)? != 0 {
            20
        } else {
            10
        };
        let config = if b.read(1)? == 0 { 3 } else { 12 };
        let data = if b.read(1)? == 0 { 15 } else { 28 };
        let icc_size = if icc { b.read(meta)? as usize + 1 } else { 0 };
        let config_size = b.read(config)? as usize;
        let data_size = b.read(data)? as usize + 1;
        let alpha_size = if alpha { b.read(data)? as usize } else { 0 };
        if alpha && alpha_size == 0 {
            return Err(Error::Unsupported("in-band mini alpha"));
        }
        let alpha_config_size = if alpha { b.read(config)? as usize } else { 0 };
        let compressed_metadata = (exif || xmp) && b.read(1)? != 0;
        let exif_size = if exif { b.read(meta)? as usize + 1 } else { 0 };
        let xmp_size = if xmp { b.read(meta)? as usize + 1 } else { 0 };
        let mut r = Reader(&mini.payload[b.1.div_ceil(8)..]);
        let config = r.take(config_size)?;
        let alpha_config = if alpha_config_size == 0 {
            config
        } else {
            r.take(alpha_config_size)?
        };
        let icc = r.take(icc_size)?;
        let alpha = if alpha {
            Some(Picture {
                config: alpha_config,
                packet: r.take(alpha_size)?,
            })
        } else {
            None
        };
        let main = Picture {
            config,
            packet: r.take(data_size)?,
        };
        let exif = r.take(exif_size)?;
        let xmp = r.take(xmp_size)?;
        r.end()?;
        Ok(Self {
            width,
            height,
            depth,
            chroma,
            color,
            orientation,
            centered,
            explicit_cicp: cicp,
            icc,
            exif,
            xmp,
            compressed_metadata,
            premultiplied,
            av1,
            main,
            alpha,
        })
    }

    pub fn component_descriptions(&self) -> Result<Components> {
        Components::planar(
            self.width,
            self.height,
            self.chroma,
            self.depth,
            self.alpha.map(|_| self.depth),
        )
    }

    /// Produce a temporary, canonical input to the native planar decoders.
    /// Compressed samples are copied unchanged. The generated file uses
    /// the muxer's planar default colour tags, omits external metadata and
    /// must not be used for colour conversion or as an archival export.
    /// Use the original `color` and `icc` with the resulting native planes.
    pub fn planar_decode_input(&self) -> Result<Vec<u8>> {
        if self.orientation != 1 {
            return Err(Error::Unsupported("mini orientation"));
        }
        let main = self.mux(self.main, self.chroma)?;
        if let Some(aux) = self.alpha {
            let alpha = self.mux(aux, 0)?;
            mux_alpha(&main, &alpha, self.premultiplied)
        } else {
            Ok(main)
        }
    }

    fn mux(&self, picture: Picture<'_>, chroma: u8) -> Result<Vec<u8>> {
        let Picture { config, packet } = picture;
        let nals;
        let image = if self.av1 {
            let config = config
                .try_into()
                .map_err(|_| Error::Unsupported("mini av1C"))?;
            SingleImage::Avif { config, packet }
        } else {
            let h = HevcEntry::parse(config)?;
            let [vps, sps, pps] = h.config_nals() else {
                return Err(Error::Unsupported("mini parameter sets"));
            };
            if (vps[0], sps[0], pps[0]) != (64, 66, 68) || h.nal_length_size != 4 {
                return Err(Error::Unsupported("mini HEVC structure"));
            }
            let mut r = Reader(packet);
            let mut list = Vec::new();
            while !r.0.is_empty() {
                if list.len() >= 4096 {
                    return Err(Error::Limit);
                }
                let len = r.uint(4)?;
                if len < 2 {
                    return Err(Error::Invalid("mini NAL unit length"));
                }
                list.push(r.take(len)?);
            }
            nals = list;
            SingleImage::Heic {
                config: config[..23].try_into().unwrap(),
                parameters: [vps, sps, pps],
                nals: &nals,
                padded_size: (self.width, self.height),
            }
        };
        image.mux_planar(self.width, self.height, self.depth, chroma)
    }
}

/// Inspect the two-box mini file without expanding packets or metadata.
pub fn dump(file: &[u8]) -> Result<String> {
    use std::fmt::Write;
    let m = MiniImage::parse(file)?;
    let mut output = String::new();
    let mut boxes = Boxes::new(file);
    let ftyp = boxes.next().ok_or(Error::Truncated)??;
    let body = boxes.next().ok_or(Error::Truncated)??;
    let codec = if m.av1 { "avif" } else { "heic" };
    let brands = ftyp.payload[8..]
        .chunks_exact(4)
        .map(String::from_utf8_lossy)
        .collect::<Vec<_>>()
        .join(", ");
    let _ = write!(
        output,
        "Box: ftyp ----- (File Type)\nsize: {}   (header size: {})\nmajor brand: mif3\nminor version: {codec}\ncompatible brands: {brands}\n",
        ftyp.payload_offset + ftyp.payload.len(),
        ftyp.payload_offset
    );
    let header = body.payload_offset - ftyp.payload_offset - ftyp.payload.len();
    let _ = write!(
        output,
        "Box: mini -----\nsize: {}   (header size: {header})\n",
        body.payload.len() + header
    );
    for (field, value) in [
        ("version", false),
        ("explicit_codec_types_flag", false),
        ("float_flag", false),
        ("full_range_flag", m.color.full_range),
        ("alpha_flag", m.alpha.is_some()),
        ("explicit_cicp_flag", m.explicit_cicp),
        ("hdr_flag", false),
        ("icc_flag", !m.icc.is_empty()),
        ("exif_flag", !m.exif.is_empty()),
        ("xmp_flag", !m.xmp.is_empty()),
    ] {
        let _ = writeln!(output, "{field}: {}", u8::from(value));
    }
    let _ = write!(
        output,
        "chroma_subsampling: {}\norientation: {}\nwidth: {}\nheight: {}\n",
        m.chroma, m.orientation, m.width, m.height
    );
    if matches!(m.chroma, 1 | 2) {
        let _ = writeln!(
            output,
            "chroma_is_horizontally_centered: {}",
            u8::from(m.centered[0])
        );
    }
    if m.chroma == 1 {
        let _ = writeln!(
            output,
            "chroma_is_vertically_centered: {}",
            u8::from(m.centered[1])
        );
    }
    let _ = writeln!(output, "bit_depth: {}", m.depth);
    if m.alpha.is_some() {
        let _ = writeln!(
            output,
            "alpha_is_premultiplied: {}",
            u8::from(m.premultiplied)
        );
    }
    let _ = write!(
        output,
        "colour_primaries: {}\ntransfer_characteristics: {}\nmatrix_coefficients: {}\n",
        m.color.primaries, m.color.transfer, m.color.matrix
    );
    if let Some(a) = m.alpha {
        let _ = writeln!(output, "alpha_item_code_config size: {}", a.config.len());
    }
    let _ = writeln!(
        output,
        "main_item_code_config size: {}",
        m.main.config.len()
    );
    if !m.icc.is_empty() {
        let _ = writeln!(output, "icc_data size: {}", m.icc.len());
    }
    for (name, data) in [
        ("alpha_item", m.alpha.map_or(&[][..], |a| a.packet)),
        ("main_item", m.main.packet),
        ("exif", m.exif),
        ("xmp", m.xmp),
    ] {
        if !data.is_empty() {
            let at = data.as_ptr().addr() - file.as_ptr().addr();
            let _ = writeln!(output, "{name}_data offset: {at}, size: {}", data.len());
        }
    }
    Ok(output)
}
