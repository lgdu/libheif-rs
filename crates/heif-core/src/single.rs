// SPDX-License-Identifier: LGPL-3.0-or-later
//! ISO BMFF writer for a single opaque 8/10/12-bit primary item.
use crate::writer::Writer;
use crate::{FileType, ItemError, Nclx};

fn full_range(matrix: u16) -> Nclx {
    Nclx {
        primaries: 1,
        transfer: 13,
        matrix,
        full_range: true,
    }
}

/// Borrowed, already encoded primary image. Configuration records and
/// compressed data are supplied by the corresponding codec adapter.
pub enum SingleImage<'a> {
    /// Length-prefixed vvc1 picture, including the vvcC FullBox payload.
    Vvc { config: &'a [u8], packet: &'a [u8] },
    /// Length-prefixed avc1 picture, with SPS and PPS in avcC.
    Avc { config: &'a [u8], packet: &'a [u8] },
    /// Part 1 or HT JPEG 2000 with its j2kH payload.
    Jpeg2000 { header: &'a [u8], packet: &'a [u8] },
    /// A JPEG image. Use an empty prefix for a self-contained packet.
    Jpeg { prefix: &'a [u8], packet: &'a [u8] },
    /// AV1 with the sequence header in the packet.
    Avif { config: [u8; 4], packet: &'a [u8] },
    /// Single-layer HEVC. VPS, SPS and PPS are stored in hvcC, all
    /// remaining NAL units in mdat. None include Annex B start codes.
    Heic {
        config: [u8; 23],
        parameters: [&'a [u8]; 3],
        nals: &'a [&'a [u8]],
        padded_size: (u32, u32),
    },
}

/// A single-image writer with optional container properties.
/// Construct with [`SingleImage::with_pixel_aspect_ratio`].
pub struct SingleImageWriter<'a> {
    image: SingleImage<'a>,
    pixel_aspect_ratio: Option<(u32, u32)>,
    aperture: Option<(u32, u32)>,
}

impl<'a> SingleImage<'a> {
    /// Set the horizontal and vertical pixel spacing for the next mux.
    /// Like libheif, omit `pasp` for equal spacing and otherwise preserve
    /// both unsigned values without normalization, including zero.
    /// This affects only the container. The encoded bitstream is unchanged.
    pub fn with_pixel_aspect_ratio(self, horizontal: u32, vertical: u32) -> SingleImageWriter<'a> {
        SingleImageWriter {
            image: self,
            aperture: None,
            pixel_aspect_ratio: (horizontal != vertical).then_some((horizontal, vertical)),
        }
    }

    /// Store a padded AV1 picture and signal the top-left visible area with `clap`.
    pub fn mux_avif_cropped(
        self,
        visible: (u32, u32),
        stored: (u32, u32),
        depth: u8,
        chroma: u8,
    ) -> Result<Vec<u8>, ItemError> {
        if !matches!(self, Self::Avif { .. }) {
            return Err(ItemError::Invalid("AVIF item"));
        }
        let mut writer = self.with_pixel_aspect_ratio(1, 1);
        writer.aperture = Some(visible);
        writer.mux_planar(stored.0, stored.1, depth, chroma)
    }

    /// Write an independent VVC picture with its SPS display dimensions.
    pub fn mux_vvc(self, width: u32, height: u32, color: Nclx) -> Result<Vec<u8>, ItemError> {
        let Self::Vvc { config, .. } = self else {
            return Err(ItemError::Invalid("VVC item"));
        };
        let entry = crate::VvcEntry::parse(config)?;
        self.with_pixel_aspect_ratio(1, 1).write(
            width,
            height,
            entry.bit_depth(),
            entry.chroma(),
            Some(color),
        )
    }

    /// Crop a padded VVC picture to the requested top-left rectangle.
    pub fn mux_vvc_cropped(
        self,
        width: u32,
        height: u32,
        color: Nclx,
    ) -> Result<Vec<u8>, ItemError> {
        self.mux_vvc_with_profile(width, height, Some(color))
    }

    /// Keep SPS storage geometry, with an optional NCLX property. A
    /// smaller visible rectangle is represented by a clean aperture.
    pub fn mux_vvc_with_profile(
        self,
        width: u32,
        height: u32,
        color: Option<Nclx>,
    ) -> Result<Vec<u8>, ItemError> {
        let Self::Vvc { config, .. } = self else {
            return Err(ItemError::Invalid("VVC item"));
        };
        let entry = crate::VvcEntry::parse(config)?;
        let (stored_w, stored_h) = entry.dimensions();
        let mut writer = self.with_pixel_aspect_ratio(1, 1);
        writer.aperture = Some((width, height));
        writer.write(stored_w, stored_h, entry.bit_depth(), entry.chroma(), color)
    }

    /// Write an AVC IDR picture with a matching display size and NCLX profile.
    pub fn mux_avc(self, width: u32, height: u32, color: Nclx) -> Result<Vec<u8>, ItemError> {
        let Self::Avc { config, .. } = self else {
            return Err(ItemError::Invalid("AVC item"));
        };
        let entry = crate::AvcEntry::parse(config)?;
        self.with_pixel_aspect_ratio(1, 1).write(
            width,
            height,
            entry.bit_depth(),
            entry.chroma(),
            Some(color),
        )
    }

    /// Write the top-left rectangle of a padded AVC picture. Store the
    /// SPS display size in `ispe` and signal any further crop using `clap`.
    pub fn mux_avc_cropped(
        self,
        width: u32,
        height: u32,
        color: Nclx,
    ) -> Result<Vec<u8>, ItemError> {
        self.mux_avc_with_profile(width, height, Some(color))
    }

    /// As [Self::mux_avc_cropped], optionally omitting the NCLX property.
    pub fn mux_avc_with_profile(
        self,
        width: u32,
        height: u32,
        color: Option<Nclx>,
    ) -> Result<Vec<u8>, ItemError> {
        let Self::Avc { config, .. } = self else {
            return Err(ItemError::Invalid("AVC item"));
        };
        let entry = crate::AvcEntry::parse(config)?;
        let (stored_w, stored_h) = entry.dimensions();
        let mut writer = self.with_pixel_aspect_ratio(1, 1);
        writer.aperture = Some((width, height));
        writer.write(stored_w, stored_h, entry.bit_depth(), entry.chroma(), color)
    }

    /// Take dimensions, precision and sampling directly from SIZ.
    pub fn mux_jpeg2000(self, color: Nclx) -> Result<Vec<u8>, ItemError> {
        self.mux_jpeg2000_with_profile(Some(color))
    }

    /// As [Self::mux_jpeg2000], optionally omitting the NCLX property.
    pub fn mux_jpeg2000_with_profile(self, color: Option<Nclx>) -> Result<Vec<u8>, ItemError> {
        let Self::Jpeg2000 { packet, header } = self else {
            return Err(ItemError::Invalid("JPEG 2000 item"));
        };
        let (s, _) = crate::jpeg2000::Codestream::parse_still(packet, header, color)?;
        self.with_pixel_aspect_ratio(1, 1)
            .write(s.width, s.height, s.depth, s.chroma, color)
    }

    /// Write an 8-bit JPEG item with a full-range color profile.
    pub fn mux_jpeg(
        self,
        width: u32,
        height: u32,
        mono: bool,
        color: Nclx,
    ) -> Result<Vec<u8>, ItemError> {
        self.mux_jpeg_with_profile(width, height, mono, Some(color))
    }

    /// As [Self::mux_jpeg], optionally omitting the NCLX property.
    pub fn mux_jpeg_with_profile(
        self,
        width: u32,
        height: u32,
        mono: bool,
        color: Option<Nclx>,
    ) -> Result<Vec<u8>, ItemError> {
        if !matches!(self, Self::Jpeg { .. })
            || color.is_some_and(|c| !c.full_range || !mono && c.matrix != 6)
        {
            return Err(ItemError::Invalid("JPEG profile"));
        }
        self.with_pixel_aspect_ratio(1, 1)
            .write(width, height, 8, if mono { 0 } else { 1 }, color)
    }

    /// Write a complete file, cropping right and bottom padding if needed.
    pub fn mux(self, width: u32, height: u32) -> Result<Vec<u8>, ItemError> {
        self.with_pixel_aspect_ratio(1, 1).mux(width, height)
    }

    /// Add an explicit full-range NCLX profile (BT.709 primaries, sRGB
    /// transfer). Matrix 6 denotes 4:2:0 YUV, matrix 0 denotes 8/10-bit GBR.
    pub fn mux_with_color(
        self,
        width: u32,
        height: u32,
        depth: u8,
        matrix: u16,
    ) -> Result<Vec<u8>, ItemError> {
        self.with_pixel_aspect_ratio(1, 1)
            .mux_with_color(width, height, depth, matrix)
    }

    /// Write full-range NCLX 1/13/6. The chroma format id is 0 for
    /// monochrome, 1 for 4:2:0, 2 for 4:2:2 or 3 for 4:4:4.
    pub fn mux_planar(
        self,
        width: u32,
        height: u32,
        depth: u8,
        chroma: u8,
    ) -> Result<Vec<u8>, ItemError> {
        self.with_pixel_aspect_ratio(1, 1)
            .mux_planar(width, height, depth, chroma)
    }

    /// Wrap a 10-bit 4:2:0 AV1 or HEVC picture in a limited-range BT.2020
    /// container with PQ (16) or HLG (18). The caller must set matching
    /// colour information in the AV1 sequence header or HEVC VUI.
    pub fn mux_hdr10(self, width: u32, height: u32, transfer: u16) -> Result<Vec<u8>, ItemError> {
        let valid = match &self {
            Self::Vvc { .. } | Self::Avc { .. } | Self::Jpeg { .. } | Self::Jpeg2000 { .. } => {
                false
            }
            Self::Avif { config, .. } => crate::pair::config_layout(config, true)? == (1, 10),
            Self::Heic { config, .. } => {
                (config[16] & 3, config[17] & 7, config[18] & 7) == (1, 2, 2)
            }
        };
        if !matches!(transfer, 16 | 18) || !valid {
            return Err(ItemError::Invalid("unsupported HDR encoding profile"));
        }
        let profile = Nclx {
            primaries: 9,
            transfer,
            matrix: 9,
            full_range: false,
        };
        self.with_pixel_aspect_ratio(1, 1)
            .write(width, height, 10, 1, Some(profile))
    }
}

impl SingleImageWriter<'_> {
    /// As [`SingleImage::mux`], including the configured properties.
    pub fn mux(self, width: u32, height: u32) -> Result<Vec<u8>, ItemError> {
        self.write(width, height, 8, 1, None)
    }

    /// As [`SingleImage::mux_with_color`], including the configured properties.
    pub fn mux_with_color(
        self,
        width: u32,
        height: u32,
        depth: u8,
        matrix: u16,
    ) -> Result<Vec<u8>, ItemError> {
        if !matches!((depth, matrix), (8 | 10 | 12, 6) | (8 | 10, 0)) {
            return Err(ItemError::Invalid("unsupported encoding profile"));
        }
        self.write(
            width,
            height,
            depth,
            if matrix == 0 { 3 } else { 1 },
            Some(full_range(matrix)),
        )
    }

    /// As [`SingleImage::mux_planar`], including the configured properties.
    pub fn mux_planar(
        self,
        width: u32,
        height: u32,
        depth: u8,
        chroma: u8,
    ) -> Result<Vec<u8>, ItemError> {
        if !matches!(depth, 8 | 10 | 12) || chroma > 3 {
            return Err(ItemError::Invalid("unsupported planar encoding profile"));
        }
        self.write(width, height, depth, chroma, Some(full_range(6)))
    }

    fn write(
        self,
        width: u32,
        height: u32,
        depth: u8,
        chroma: u8,
        color: Option<Nclx>,
    ) -> Result<Vec<u8>, ItemError> {
        use ItemError::{Invalid, Limit};
        let mut mono = chroma == 0;
        let mut pixel_depth = [depth; 3];
        let mut opacity_depth = None;
        let ratio = self.pixel_aspect_ratio;
        let mut miaf_profile = true;
        let (item_type, brand, (w, h), config_len, payload_len) = match self.image {
            SingleImage::Vvc { config, packet } => {
                let entry = crate::VvcEntry::parse(config)?;
                if entry.dimensions() != (width, height)
                    || entry.bit_depth() != depth
                    || entry.chroma() != chroma
                    || !entry.is_irap(packet)?
                {
                    return Err(Invalid("VVC layout or IRAP"));
                }
                (
                    b"vvc1",
                    *b"vvic",
                    (width, height),
                    config.len(),
                    packet.len(),
                )
            }
            SingleImage::Avc { config, packet } => {
                let entry = crate::AvcEntry::parse(config)?;
                if entry.dimensions() != (width, height)
                    || entry.bit_depth() != depth
                    || entry.chroma() != chroma
                    || !entry.is_idr(packet)?
                {
                    return Err(Invalid("AVC layout or IDR"));
                }
                (
                    b"avc1",
                    *b"avci",
                    (width, height),
                    config.len(),
                    packet.len(),
                )
            }
            SingleImage::Jpeg2000 { header, packet } => {
                let (s, palette) = crate::jpeg2000::Codestream::parse_still(packet, header, color)?;
                if let Some(palette) = palette {
                    // SIZ describes one index. Describe the reconstructed
                    // channels, including any separate opacity precision.
                    mono = false;
                    pixel_depth = palette.rgb_columns().map(|c| c.depth);
                    opacity_depth = palette.alpha_depth();
                } else if !mono && color.is_some_and(|c| c.matrix == 0) {
                    return Err(Invalid("JPEG 2000 direct RGB"));
                }
                if (s.width, s.height, s.depth, s.chroma) != (width, height, depth, chroma) {
                    return Err(Invalid("JPEG 2000 dimensions or color"));
                }
                (
                    b"j2k1",
                    *b"j2ki",
                    (width, height),
                    header.len(),
                    packet.len(),
                )
            }
            SingleImage::Jpeg { prefix, packet } => {
                if depth != 8
                    || width > u16::MAX.into()
                    || height > u16::MAX.into()
                    || prefix.len() > 256 << 20
                {
                    return Err(Invalid("JPEG dimensions or configuration"));
                }
                (
                    b"jpeg",
                    *b"jpeg",
                    (width, height),
                    prefix.len(),
                    packet.len(),
                )
            }
            SingleImage::Avif { packet, .. } => {
                (b"av01", *b"avif", (width, height), 4, packet.len())
            }
            SingleImage::Heic {
                parameters,
                nals,
                padded_size,
                config,
            } => {
                if parameters
                    .iter()
                    .any(|nal| nal.is_empty() || nal.len() > u16::MAX as usize)
                {
                    return Err(Invalid("HEVC parameter set length"));
                }
                let config_len = 23 + 3 * 5 + parameters.iter().map(|n| n.len()).sum::<usize>();
                let payload_len = nals
                    .iter()
                    .try_fold(0usize, |size, nal| {
                        size.checked_add(4)?.checked_add(nal.len())
                    })
                    .ok_or(Limit)?;
                let profile = crate::hevc_brand::Profile::for_image(&config);
                let brand = profile.image;
                miaf_profile = profile.miaf;
                (b"hvc1", brand, padded_size, config_len, payload_len)
            }
        };
        let (width, height) = self.aperture.unwrap_or((width, height));
        if width == 0
            || height == 0
            || width > w
            || height > h
            || w > i32::MAX as u32
            || h > i32::MAX as u32
            || payload_len == 0
        {
            return Err(Invalid("image size"));
        }
        let jpeg = &brand == b"jpeg";
        let has_config = !jpeg || config_len != 0;
        if payload_len > 256 << 20 || jpeg && payload_len + config_len > 256 << 20 {
            return Err(Limit);
        }
        let crop = (w, h) != (width, height);
        // The HEVC profiles listed by MIAF do not include Main 12 Intra.
        let miaf = brand == *b"avif"
            || depth <= 10
                && match chroma {
                    1 => (width | height) & 1 == 0,
                    2 => width & 1 == 0,
                    _ => true,
                };
        let brands = [*b"mif1", brand, *b"miaf"];
        let count = if brand == *b"mif1" {
            1
        } else if miaf && miaf_profile && !jpeg && !matches!(&brand, b"j2ki" | b"avci" | b"vvic") {
            3
        } else {
            2
        };
        // Fixed fields excluding the brand list, configuration and optional
        // 40-byte clap, 19-byte colr and 16-byte pasp, each with one
        // extra association. All offsets fit in u32.
        let size = 234 - 2 * usize::from(mono) - 9 * usize::from(!has_config)
            + usize::from(opacity_depth.is_some())
            + count * 4
            + config_len
            + usize::from(crop) * 41
            + usize::from(color.is_some()) * 20
            + usize::from(ratio.is_some()) * 17
            + payload_len;
        let mut out = Writer(Vec::new());
        out.0.try_reserve_exact(size).map_err(|_| Limit)?;
        FileType::new(brand, 0, &brands[..count])
            .map_err(|_| Invalid("brand"))?
            .write_to(&mut out.0)
            .map_err(|_| Limit)?;
        let (meta, iprp, ipco, offset) = start_item(&mut out, item_type, payload_len);
        match self.image {
            SingleImage::Vvc { config, .. } => out.leaf(b"vvcC", config),
            SingleImage::Avc { config, .. } => out.leaf(b"avcC", config),
            SingleImage::Jpeg2000 { header, .. } => out.leaf(b"j2kH", header),
            SingleImage::Jpeg { prefix, .. } => {
                if has_config {
                    out.leaf(b"jpgC", prefix);
                }
            }
            SingleImage::Avif { config, .. } => out.leaf(b"av1C", &config),
            SingleImage::Heic {
                config, parameters, ..
            } => {
                let hvcc = out.start(b"hvcC");
                out.0.extend_from_slice(&config);
                for (kind, nal) in (32u8..=34).zip(parameters) {
                    // Match the array header emitted by libheif 1.23.7.
                    out.0.push(0x40 | kind);
                    out.u16(1);
                    out.u16(nal.len() as u16);
                    out.0.extend_from_slice(nal);
                }
                out.end(hvcc);
            }
        }
        if let Some(profile) = color {
            let colr = out.start(b"colr");
            out.0.extend_from_slice(b"nclx");
            out.u16(profile.primaries);
            out.u16(profile.transfer);
            out.u16(profile.matrix);
            out.0.push(u8::from(profile.full_range) << 7);
            out.end(colr);
        }
        let ispe = out.start(b"ispe");
        out.u32(0);
        out.u32(w);
        out.u32(h);
        out.end(ispe);
        if crop {
            let clap = out.start(b"clap");
            // Align the display aperture to the upper-left of the padded frame.
            // Offsets are signed half-pixels relative to its center.
            for value in [
                width,
                1,
                height,
                1,
                width.wrapping_sub(w),
                2,
                height.wrapping_sub(h),
                2,
            ] {
                out.u32(value);
            }
            out.end(clap);
        }
        if mono {
            out.leaf(b"pixi", &[0, 0, 0, 0, 1, depth]);
        } else if let Some(alpha) = opacity_depth {
            out.leaf(
                b"pixi",
                &[
                    0,
                    0,
                    0,
                    0,
                    4,
                    pixel_depth[0],
                    pixel_depth[1],
                    pixel_depth[2],
                    alpha,
                ],
            );
        } else {
            out.leaf(
                b"pixi",
                &[
                    0,
                    0,
                    0,
                    0,
                    3,
                    pixel_depth[0],
                    pixel_depth[1],
                    pixel_depth[2],
                ],
            );
        }
        if let Some((horizontal, vertical)) = ratio {
            let pasp = out.start(b"pasp");
            out.u32(horizontal);
            out.u32(vertical);
            out.end(pasp);
        }
        out.end(ipco);
        let ipma = out.start(b"ipma");
        out.u32(0);
        out.u32(1);
        out.u16(1);
        // The codec configuration and any clean aperture are essential.
        // Associate pixi and pasp before clap, though clap precedes both in ipco.
        let ispe_index = 1 + u8::from(has_config) + u8::from(color.is_some());
        let pixi_index = ispe_index + 1 + u8::from(crop);
        let property_count = pixi_index + u8::from(ratio.is_some());
        out.0.push(property_count);
        if has_config {
            out.0.push(0x81);
        }
        if color.is_some() {
            out.0.push(1 + u8::from(has_config));
        }
        out.0.extend_from_slice(&[ispe_index, pixi_index]);
        if ratio.is_some() {
            out.0.push(pixi_index + 1);
        }
        if crop {
            out.0.push(0x80 | (ispe_index + 1));
        }
        out.end(ipma);
        out.end(iprp);
        out.end(meta);
        let mdat = out.start(b"mdat");
        out.patch(offset, out.0.len());
        match self.image {
            SingleImage::Vvc { packet, .. }
            | SingleImage::Avc { packet, .. }
            | SingleImage::Jpeg2000 { packet, .. }
            | SingleImage::Jpeg { packet, .. }
            | SingleImage::Avif { packet, .. } => out.0.extend_from_slice(packet),
            SingleImage::Heic { nals, .. } => {
                for nal in nals {
                    out.u32(nal.len() as u32);
                    out.0.extend_from_slice(nal);
                }
            }
        }
        out.end(mdat);
        debug_assert_eq!(out.0.len(), size);
        Ok(out.0)
    }
}

/// Common self-contained single-item directory. The caller appends properties,
/// completes ipma, then patches the local extent when mdat is written.
pub(crate) fn start_item(
    out: &mut Writer,
    item_type: &[u8; 4],
    payload_len: usize,
) -> (usize, usize, usize, usize) {
    let meta = out.start(b"meta");
    out.u32(0);
    let hdlr = out.start(b"hdlr");
    out.0.extend_from_slice(&[0; 8]);
    out.0.extend_from_slice(b"pict");
    out.0.extend_from_slice(&[0; 13]);
    out.end(hdlr);

    let iloc = out.start(b"iloc");
    out.u32(0);
    out.u16(0x4440); // four-byte offset, length and base offset
    out.u16(1); // item count
    out.u16(1); // item id
    out.u16(0); // local data
    let offset = out.0.len();
    out.u32(0);
    out.u16(1); // one extent
    out.u32(0);
    out.u32(payload_len as u32);
    out.end(iloc);

    let iinf = out.start(b"iinf");
    out.u32(0);
    out.u16(1);
    let infe = out.start(b"infe");
    out.u32(2 << 24);
    out.u16(1);
    out.u16(0);
    out.0.extend_from_slice(item_type);
    out.0.push(0);
    out.end(infe);
    out.end(iinf);
    out.leaf(b"pitm", &[0, 0, 0, 0, 0, 1]);

    let iprp = out.start(b"iprp");
    let ipco = out.start(b"ipco");
    (meta, iprp, ipco, offset)
}
