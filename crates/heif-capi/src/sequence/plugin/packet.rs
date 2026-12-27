// SPDX-License-Identifier: LGPL-3.0-or-later
//! Frame compressed data for the libheif plugin ABI. Configuration is
//! submitted at chunk starts. Validate exactly the bytes the plugin sees.
use super::*;
use heif_core::{ItemError, VisualEntry};
use std::borrow::Cow;

pub(super) fn assemble<'a>(
    entry: &VisualEntry<'a>,
    sample: &'a [u8],
    dimensions: (u32, u32),
    first: bool,
    limits: &Limits,
) -> Result<Cow<'a, [u8]>, Error> {
    let mut nals: &[&[u8]] = &[];
    let mut prefix: &[u8] = &[];
    let mut length = 4;
    match entry {
        VisualEntry::Av1(v) => prefix = v.av1_config.get(4..).ok_or(BAD)?,
        VisualEntry::Hevc(v) => {
            nals = v.config_nals();
            length = v.nal_length_size;
        }
        VisualEntry::Avc(v) => {
            nals = v.config_nals();
            length = v.nal_length_size;
        }
        VisualEntry::Vvc(v) => {
            nals = v.config_nals();
            length = v.nal_length_size;
        }
        VisualEntry::Jpeg(v) => prefix = v.jpeg_config,
        // j2kH describes the codestream, it isn't part of the packet.
        VisualEntry::Jpeg2000(_) => {}
        VisualEntry::Uncompressed(_) => return Err(UNSUPPORTED),
    }
    if length != 4 {
        return Err(UNSUPPORTED);
    }
    let extra = if first {
        nals.iter()
            .try_fold(prefix.len(), |n, unit| {
                n.checked_add(4)?.checked_add(unit.len())
            })
            .ok_or(EXCEEDED)?
    } else {
        0
    };
    let len = extra.checked_add(sample.len()).ok_or(EXCEEDED)?;
    if len > 256 << 20
        || [limits.max_memory_block_size, limits.max_total_memory]
            .iter()
            .any(|&cap| cap != 0 && len as u64 > cap)
    {
        return Err(Failure::Limit.into());
    }
    let data = if extra == 0 {
        Cow::Borrowed(sample)
    } else {
        let mut data = Vec::new();
        data.try_reserve_exact(len).map_err(|_| Failure::Memory)?;
        for nal in nals {
            data.extend_from_slice(&(nal.len() as u32).to_be_bytes());
            data.extend_from_slice(nal);
        }
        data.extend_from_slice(prefix);
        data.extend_from_slice(sample);
        Cow::Owned(data)
    };
    let (area, pictures) = match entry {
        VisualEntry::Av1(_) => {
            heif_core::av1::coded_work(&data[..extra], sample).map_err(Failure::from)?
        }
        VisualEntry::Hevc(v) => (
            heif_heic::sequence_coded_pixels(v, &data, dimensions).map_err(Failure::from)?,
            heif_core::HevcEntry::picture_count(&data, 4).map_err(Failure::from)?,
        ),
        VisualEntry::Avc(_) => (
            area(heif_core::avc::max_coded_size(&data, 4))?,
            heif_core::avc::picture_count(&data, 4).map_err(Failure::from)?,
        ),
        VisualEntry::Vvc(_) => (
            area(heif_core::vvc::max_coded_size(&data, 4))?,
            heif_core::vvc::picture_count(&data, 4).map_err(Failure::from)?,
        ),
        VisualEntry::Jpeg(_) => (jpeg_area(&data)?, 1),
        VisualEntry::Jpeg2000(_) => {
            let h = heif_core::jpeg2000::MainHeader::parse(&data).map_err(Failure::from)?;
            (u64::from(h.width) * u64::from(h.height), 1)
        }
        VisualEntry::Uncompressed(_) => return Err(UNSUPPORTED),
    };
    if pictures > 8 {
        return Err(Failure::Invalid.into());
    }
    if limits.max_image_size_pixels != 0 && area > limits.max_image_size_pixels {
        return Err(Failure::Limit.into());
    }
    Ok(data)
}

// A packet between random access points need not repeat the SPS.
fn area(size: Result<(u32, u32), ItemError>) -> Result<u64, Error> {
    match size {
        Ok((w, h)) => Ok(u64::from(w) * u64::from(h)),
        Err(ItemError::Missing(_)) => Ok(0),
        Err(e) => Err(Failure::from(e).into()),
    }
}

// Stop at SOF. Optional JPEG codec features must not be needed merely to
// check the dimensions of a sample going to an external plugin.
fn jpeg_area(data: &[u8]) -> Result<u64, Error> {
    let mut data = data.strip_prefix(&[255, 216]).ok_or(BAD)?;
    loop {
        data = data.strip_prefix(&[255]).ok_or(BAD)?;
        while let Some(rest) = data.strip_prefix(&[255]) {
            data = rest;
        }
        let (&kind, segment) = data.split_first().ok_or(BAD)?;
        let (len, _) = segment.split_first_chunk::<2>().ok_or(BAD)?;
        let len = usize::from(u16::from_be_bytes(*len));
        if len < 2 || matches!(kind, 0 | 0xd0..=0xda) {
            return Err(Failure::Invalid.into());
        }
        let (header, rest) = segment.split_at_checked(len).ok_or(BAD)?;
        if matches!(kind, 0xc0..=0xc3 | 0xc5..=0xc7 | 0xc9..=0xcb | 0xcd..=0xcf) {
            let header = header.first_chunk::<7>().ok_or(BAD)?;
            let height = u16::from_be_bytes([header[3], header[4]]);
            let width = u16::from_be_bytes([header[5], header[6]]);
            if width == 0 || height == 0 {
                return Err(Failure::Invalid.into());
            }
            return Ok(u64::from(width) * u64::from(height));
        }
        data = rest;
    }
}
