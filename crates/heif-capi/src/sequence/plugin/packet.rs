// SPDX-License-Identifier: LGPL-3.0-or-later
//! Frame compressed data for the libheif plugin ABI. Configuration is
//! submitted at chunk starts. Validate exactly the bytes the plugin sees.
use super::*;
use heif_core::{ItemError, VisualEntry};
use std::borrow::Cow;

pub(super) fn assemble<'a>(
    entry: &VisualEntry<'a>,
    mut sample: &'a [u8],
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
            // Configuration is submitted separately at the start of each run.
            sample = v.sample_parts(sample).map_err(Failure::from)?.1;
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
    if !first {
        nals = &[];
        prefix = &[];
    }
    let data = plugins::frame_packet(nals, prefix, sample, length, limits)?;
    let (area, pictures) = match entry {
        VisualEntry::Av1(_) => heif_core::av1::coded_work(prefix, sample).map_err(Failure::from)?,
        // plugin_media_track verifies every unconfigured HEVC NAL is a
        // single-layer access unit delimiter, including header-only AUDs.
        VisualEntry::Hevc(v) if v.config_nals().is_empty() => (0, 0),
        VisualEntry::Hevc(v) => (
            heif_heic::sequence_packet_pixels(v, &data, 4, dimensions).map_err(Failure::from)?,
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
        VisualEntry::Jpeg(_) => (plugins::jpeg_area(&data)?, 1),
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
