// SPDX-License-Identifier: LGPL-3.0-or-later
//! Inspect markers before either native decoder can allocate an image.
//! Each packet is inspected independently, even when jpgC is shared.
use crate::{
    Error::{Invalid, Limit, Unsupported},
    Format, MAX_PIXELS, Result,
};
use std::borrow::Cow;

const MAX_PACKET: usize = 256 << 20;
const SOI: &[u8] = &[0xff, 0xd8];
const EOI: &[u8] = &[0xff, 0xd9];

/// Join the decoder configuration to a sample. A regular jpgC prefix ends
/// at a marker boundary before the first scan. A standalone tables stream
/// can also bracket its tables with SOI/EOI, followed by an abbreviated image.
pub(crate) fn join<'a>(prefix: &[u8], bytes: &'a [u8]) -> Result<Cow<'a, [u8]>> {
    if bytes.is_empty() {
        return Err(Invalid("empty JPEG packet"));
    }
    let n = prefix
        .len()
        .checked_add(bytes.len())
        .filter(|&n| n <= MAX_PACKET)
        .ok_or(Limit)?;
    if prefix.is_empty() {
        return Ok(Cow::Borrowed(bytes));
    }
    let mut out = Vec::new();
    out.try_reserve_exact(n).map_err(|_| Limit)?;
    if let Some(rest) = bytes.strip_prefix(SOI) {
        out.extend_from_slice(SOI);
        let tables = prefix.strip_prefix(SOI).unwrap_or(prefix);
        out.extend_from_slice(tables.strip_suffix(EOI).unwrap_or(tables));
        out.extend_from_slice(rest);
    } else {
        out.extend_from_slice(prefix);
        out.extend_from_slice(bytes);
    }
    Ok(Cow::Owned(out))
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct Header {
    pub width: u32,
    pub height: u32,
    pub format: Format,
    /// Byte offset of the first start-of-scan marker.
    pub scan: usize,
}

/// Coded components, independent of the layout returned by the decoder.
/// Four-channel JPEG is color, never an implicit opacity plane.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum ColorModel {
    Grayscale,
    YCbCr,
    /// Inverted CMYK, as used by Adobe and JPEG files with CMYK component IDs.
    /// Without APP14 the sample polarity is a convention, not a signalled fact.
    Cmyk {
        adobe: bool,
    },
    Ycck,
}

impl ColorModel {
    pub(crate) fn four(self) -> bool {
        matches!(self, Self::Cmyk { .. } | Self::Ycck)
    }
}

fn word(bytes: &[u8]) -> usize {
    u16::from_be_bytes([bytes[0], bytes[1]]) as usize
}

fn sof(b: &[u8], limit: u64) -> Result<Header> {
    if b.len() < 6 || b.len() != 6 + 3 * b[5] as usize {
        return Err(Invalid("JPEG SOF"));
    }
    if b[0] != 8 {
        return Err(Unsupported("JPEG precision"));
    }
    let (height, width) = (word(&b[1..]) as u32, word(&b[3..]) as u32);
    if height == 0 || width == 0 {
        return Err(Invalid("JPEG coded size"));
    }
    if u64::from(width) * u64::from(height) > limit {
        return Err(Limit);
    }
    let format = match b[5] {
        1 if (1..=4).contains(&(b[7] >> 4)) && (1..=4).contains(&(b[7] & 15)) => Format::I400,
        1 => return Err(Invalid("JPEG sampling")),
        3 if b[10] == b[13] => {
            if [b[6], b[9], b[12]] == *b"RGB" {
                return Err(Unsupported("RGB JPEG"));
            }
            let (x, y) = (b[7] >> 4, b[7] & 15);
            let (u, v) = (b[10] >> 4, b[10] & 15);
            if !(1..=4).contains(&u)
                || !(1..=4).contains(&v)
                || x == 0
                || y == 0
                || x > 4
                || y > 4
                || x % u != 0
                || y % v != 0
            {
                return Err(Invalid("JPEG sampling"));
            }
            match (x / u, y / v) {
                (2, 2) => Format::I420,
                (2, 1) => Format::I422,
                (1, 1) => Format::I444,
                _ => return Err(Unsupported("JPEG subsampling")),
            }
        }
        4 => {
            // These samples are rendered to opaque identity GBR. Reject
            // ambiguous fourth components such as a private RGBA stream.
            if !b[6..]
                .chunks_exact(3)
                .all(|c| (1..=4).contains(&(c[1] >> 4)) && (1..=4).contains(&(c[1] & 15)))
            {
                return Err(Invalid("JPEG sampling"));
            }
            Format::I444
        }
        _ => return Err(Unsupported("JPEG components")),
    };
    Ok(Header {
        width,
        height,
        format,
        scan: 0,
    })
}

/// Inspect one JPEG elementary stream. Does not decode entropy data.
pub fn inspect(data: &[u8]) -> Result<Header> {
    Ok(inspect_color(data)?.0)
}

/// Inspect the signalled component model. For CMYK and YCCK, the header
/// format describes opaque 4:4:4 output. The returned planar image's
/// matrix distinguishes converted GBR from FFmpeg's full-range YCbCr.
pub fn inspect_color(data: &[u8]) -> Result<(Header, ColorModel)> {
    markers(data, false, u64::from(MAX_PIXELS))
}

/// Check ispe at SOF, before processing any scan or selecting a decoder.
pub(crate) fn inspect_picture(data: &[u8], size: (u32, u32)) -> Result<(Header, ColorModel)> {
    let limit = heif_core::coded_pixel_limit(size, 64, u64::from(MAX_PIXELS));
    markers(data, false, limit)
}
/// Read coded dimensions even for a header-only JPEG. No cached SOF is reused.
pub fn coded_size(data: &[u8]) -> Result<(u32, u32)> {
    let (h, _) = markers(data, true, u64::from(MAX_PIXELS))?;
    Ok((h.width, h.height))
}

fn model(h: Header, ids: Option<[u8; 4]>, transform: Option<u8>) -> Result<(Header, ColorModel)> {
    let color = if let Some(ids) = ids {
        match transform {
            None if ids == *b"CMYK" => ColorModel::Cmyk { adobe: false },
            Some(0) if ids == *b"CMYK" || ids == [1, 2, 3, 4] => ColorModel::Cmyk { adobe: true },
            Some(2) if ids == [1, 2, 3, 4] => ColorModel::Ycck,
            _ => return Err(Unsupported("JPEG four-component color model")),
        }
    } else if h.format == Format::I400 {
        ColorModel::Grayscale
    } else {
        ColorModel::YCbCr
    };
    Ok((h, color))
}

fn markers(data: &[u8], header_only: bool, limit: u64) -> Result<(Header, ColorModel)> {
    visit(data, header_only, limit, |_| Ok(()))
}

pub(super) fn visit<'a>(
    data: &'a [u8],
    header_only: bool,
    limit: u64,
    mut icc: impl FnMut(&'a [u8]) -> Result<()>,
) -> Result<(Header, ColorModel)> {
    if data.len() > MAX_PACKET {
        return Err(Limit);
    }
    if !data.starts_with(SOI) {
        return Err(Invalid("JPEG SOI"));
    }
    const BAD: crate::Error = Invalid("JPEG marker");
    let mut pos = 2;
    let mut in_scan = false;
    let mut frame: Option<Header> = None;
    let mut scans = 0;
    let mut ids = None;
    let mut transform = None;
    loop {
        if in_scan {
            pos += data[pos..]
                .iter()
                .position(|&v| v == 255)
                .ok_or(Invalid("JPEG EOI"))?;
        }
        let start = pos;
        if data.get(pos) != Some(&255) {
            return Err(BAD);
        }
        while data.get(pos) == Some(&255) {
            pos += 1;
        }
        let kind = *data.get(pos).ok_or(BAD)?;
        pos += 1;
        match kind {
            0 | 0xd0..=0xd7 if in_scan => continue,
            // Some fixed-size JPEG records pad a complete codestream
            // with ASCII spaces. Never consume a second image or arbitrary
            // bytes as padding, even when libjpeg would ignore the tail.
            0xd9 if scans > 0 && data[pos..].iter().all(|&b| b == b' ') => {
                return model(frame.ok_or(BAD)?, ids, transform);
            }
            0 | 1 | 0xd0..=0xd9 => return Err(BAD),
            _ => {}
        }
        in_scan = false;
        let len = word(data.get(pos..pos + 2).ok_or(BAD)?);
        if len < 2 {
            return Err(BAD);
        }
        let payload = data.get(pos + 2..pos + len).ok_or(BAD)?;
        pos += len;
        match kind {
            0xc0..=0xc2 => {
                if frame.is_some() {
                    return Err(Invalid("multiple JPEG frames"));
                }
                let h = sof(payload, limit)?;
                if payload[5] == 4 {
                    ids = Some([payload[6], payload[9], payload[12], payload[15]]);
                }
                if header_only {
                    return model(h, ids, transform);
                }
                frame = Some(h);
            }
            0xda => {
                let h = frame.as_mut().ok_or(Invalid("missing JPEG SOF"))?;
                if payload.is_empty()
                    || payload[0] == 0
                    || payload.len() != 4 + 2 * payload[0] as usize
                {
                    return Err(Invalid("JPEG SOS"));
                }
                if scans == 0 {
                    h.scan = start;
                }
                scans += 1;
                if scans > 256 {
                    return Err(Limit);
                }
                in_scan = true;
            }
            0xe2 if payload.starts_with(b"ICC_PROFILE\0") => icc(&payload[12..])?,
            0xee if payload.starts_with(b"Adobe") => {
                if scans != 0 || payload.len() < 12 || transform.replace(payload[11]).is_some() {
                    return Err(Invalid("JPEG Adobe marker"));
                }
            }
            0xc4 | 0xdb | 0xdd | 0xe0..=0xef | 0xfe => {}
            _ => return Err(Unsupported("JPEG marker")),
        }
    }
}
