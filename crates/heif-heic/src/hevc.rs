// SPDX-License-Identifier: LGPL-3.0-or-later
//! HEVC configuration arrays and length-prefixed image NAL units. The input
//! bytes (including emulation prevention) go straight to de265_push_NAL.
use crate::{
    DecodeError::{self, Invalid, Limit, Unsupported},
    Format, MAX_PIXELS,
};
use heif_core::PrimaryItem;

#[cfg(test)]
mod hevc_sps;
mod restart;
pub(super) use restart::can_start;

const MAX_NALS: usize = 4096;
type Result<T> = std::result::Result<T, DecodeError>;

fn take<'a>(src: &mut &'a [u8], len: usize) -> Result<&'a [u8]> {
    let (field, tail) = src
        .split_at_checked(len)
        .ok_or(Invalid("truncated HEVC data"))?;
    *src = tail;
    Ok(field)
}

fn length(src: &mut &[u8], width: usize) -> Result<usize> {
    let mut n = [0; 4];
    n[4 - width..].copy_from_slice(take(src, width)?);
    Ok(u32::from_be_bytes(n) as usize)
}

// Read just the SPS prefix required for size, conformance window and format
// validation. Removing escape bytes on demand avoids a full RBSP allocation.
#[derive(Default)]
struct Bits<'a> {
    src: &'a [u8],
    byte: u8,
    left: u8,
    zeros: u8,
}

impl Bits<'_> {
    fn read(&mut self, count: u32) -> Result<u32> {
        let mut value = 0;
        for _ in 0..count {
            if self.left == 0 {
                let mut b = take(&mut self.src, 1)?[0];
                if self.zeros == 2 && b == 3 {
                    b = take(&mut self.src, 1)?[0];
                    if b > 3 {
                        return Err(Invalid("SPS escape"));
                    }
                    self.zeros = 0;
                }
                self.zeros = if b == 0 { (self.zeros + 1).min(2) } else { 0 };
                self.byte = b;
                self.left = 8;
            }
            self.left -= 1;
            value = (value << 1) | u32::from((self.byte >> self.left) & 1);
        }
        Ok(value)
    }

    fn ue(&mut self) -> Result<u32> {
        let mut zeroes = 0;
        while self.read(1)? == 0 {
            zeroes += 1;
            if zeroes > 31 {
                return Err(Invalid("SPS code length"));
            }
        }
        Ok((1u32 << zeroes) - 1 + self.read(zeroes)?)
    }
}

// libheif 1.23.7, tighten_image_size_limit_for_ispe: a hardware encoder
// can pad a tiny image far beyond one CTU along one axis. Limit the area
// of the entire coded frame, before submitting it to the decoder. The
// conformance window must still produce exactly the declared ispe below.
fn check_coded_size((w, h): (u32, u32), ispe: (u32, u32)) -> Result<()> {
    const MAX_CTU: u32 = 64;

    if w == 0 || h == 0 || w % 2 != 0 || h % 2 != 0 {
        return Err(Invalid("coded dimensions"));
    }
    let budget = heif_core::coded_pixel_limit(ispe, MAX_CTU, u64::from(MAX_PIXELS));
    if u64::from(w) * u64::from(h) > budget {
        return Err(Limit);
    }
    Ok(())
}

// The 12 profile_tier_level bytes also populate the encoder's hvcC record.
pub(crate) fn check_sps(
    payload: &[u8],
    width: u32,
    height: u32,
    format: Format,
) -> Result<[u8; 12]> {
    Ok(checked_profile(payload, width, height, format)?.0)
}

fn checked_profile(
    payload: &[u8],
    width: u32,
    height: u32,
    format: Format,
) -> Result<([u8; 12], u64)> {
    let (profile, (w, h)) = checked_sps(payload, width, height, format)?;
    Ok((profile, u64::from(w) * u64::from(h)))
}

fn checked_sps(
    payload: &[u8],
    width: u32,
    height: u32,
    format: Format,
) -> Result<([u8; 12], (u32, u32))> {
    let mut bits = Bits {
        src: payload,
        ..Bits::default()
    };
    bits.read(4)?; // sps_video_parameter_set_id
    let layers = bits.read(3)? as usize;
    if layers > 6 {
        return Err(Invalid("SPS sublayers"));
    }
    bits.read(1)?; // sps_temporal_id_nesting_flag
    let mut profile = [0; 12];
    for byte in &mut profile {
        *byte = bits.read(8)? as u8;
    }
    if layers != 0 {
        let mut flags = [0; 6];
        for flag in &mut flags[..layers] {
            *flag = bits.read(2)?;
        }
        bits.read(2 * (8 - layers as u32))?;
        for flag in &flags[..layers] {
            if flag & 2 != 0 {
                bits.read(88)?;
            }
            if flag & 1 != 0 {
                bits.read(8)?;
            }
        }
    }
    if bits.ue()? > 15 {
        return Err(Invalid("SPS id"));
    }
    let chroma = bits.ue()?;
    if chroma > 3 {
        return Err(Invalid("SPS chroma_format_idc"));
    }
    if chroma != u32::from(format.chroma_id()) {
        return Err(Invalid("SPS and hvcC chroma format"));
    }
    // Only 4:4:4 carries separate_colour_plane_flag. Independent coded
    // pictures for each color plane are outside our single-picture model.
    if chroma == 3 && bits.read(1)? != 0 {
        return Err(Unsupported("separate HEVC color planes"));
    }
    let w = bits.ue()?;
    let h = bits.ue()?;
    check_coded_size((w, h), (width, height))?;
    let mut visible = [w, h];
    if bits.read(1)? != 0 {
        // Conformance offsets are in units of SubWidthC and SubHeightC,
        // respectively. Both are one for a monochrome picture.
        let units = [format.chroma_divisor(), format.chroma_divisor_y()];
        for (dim, unit) in visible.iter_mut().zip(units) {
            let a = bits.ue()?;
            let b = bits.ue()?;
            let trim = a
                .checked_add(b)
                .and_then(|n| n.checked_mul(unit as u32))
                .ok_or(Limit)?;
            *dim = dim
                .checked_sub(trim)
                .ok_or(Invalid("SPS conformance window"))?;
        }
    }
    if visible != [width, height] {
        return Err(Invalid("SPS and ispe dimensions"));
    }
    let depth_minus_8 = u32::from(format.bit_depth()) - 8;
    if bits.ue()? != depth_minus_8 || bits.ue()? != depth_minus_8 {
        return Err(Invalid("SPS and hvcC bit depth"));
    }
    Ok((profile, (w, h)))
}

fn pixel_format(header: &[u8]) -> Result<Format> {
    if header[0] != 1 {
        return Err(Unsupported("hvcC version"));
    }
    // hvcC stores chroma_format_idc and the luma/chroma depths minus 8.
    let format = match (header[16] & 3, header[17] & 7, header[18] & 7) {
        (0, 0, 0) => Format::I400,
        (0, 2, 2) => Format::I400p10,
        (0, 4, 4) => Format::I400p12,
        (1, 0, 0) => Format::I420,
        (1, 2, 2) => Format::I420p10,
        (1, 4, 4) => Format::I420p12,
        (2, 0, 0) => Format::I422,
        (2, 2, 2) => Format::I422p10,
        (2, 4, 4) => Format::I422p12,
        (3, 0, 0) => Format::I444,
        (3, 2, 2) => Format::I444p10,
        (3, 4, 4) => Format::I444p12,
        _ => return Err(Unsupported("hvcC pixel format")),
    };
    Ok(format)
}

fn nal_type(nal: &[u8]) -> Result<u8> {
    if nal.len() < 3 || nal[0] & 0x80 != 0 || nal[1] & 7 == 0 {
        return Err(Invalid("NAL header"));
    }
    if nal[0] & 1 != 0 || nal[1] & 0xf8 != 0 {
        return Err(Unsupported("multilayer HEVC"));
    }
    let kind = (nal[0] >> 1) & 63;
    Ok(kind)
}

/// Inspect all SPS units in a length-prefixed sequence packet (including
/// any submitted configuration). Non-sync packets may contain no SPS.
#[doc(hidden)]
pub fn sequence_coded_pixels(
    entry: &heif_core::HevcEntry<'_>,
    packet: &[u8],
    dimensions: (u32, u32),
) -> Result<u64> {
    sequence_packet_pixels(entry, packet, entry.nal_length_size, dimensions)
}

/// As above, after reframing samples for a decoder with a fixed prefix width.
#[doc(hidden)]
pub fn sequence_packet_pixels(
    entry: &heif_core::HevcEntry<'_>,
    mut packet: &[u8],
    length_size: usize,
    (width, height): (u32, u32),
) -> Result<u64> {
    if !matches!(length_size, 1 | 2 | 4) || entry.hevc_config.len() < 23 {
        return Err(Invalid("HEVC sequence configuration"));
    }
    let format = pixel_format(entry.hevc_config)?;
    let mut area = 0;
    let mut count = 0;
    while !packet.is_empty() {
        count += 1;
        if count > MAX_NALS {
            return Err(Limit);
        }
        let n = length(&mut packet, length_size)?;
        let unit = take(&mut packet, n)?;
        if nal_type(unit)? == 33 {
            let (_, size) = checked_profile(&unit[2..], width, height, format)?;
            area = area.max(size);
        }
    }
    Ok(area)
}

/// Largest coded SPS area before conformance cropping, including in-band parameter sets.
#[doc(hidden)]
pub fn coded_pixels(item: &PrimaryItem<'_>) -> Result<u64> {
    Ok(visit(item, |_| Ok(()))?.1)
}

pub fn submit(item: &PrimaryItem<'_>, push: impl FnMut(&[u8]) -> Result<()>) -> Result<Format> {
    Ok(visit(item, push)?.0)
}

fn visit(
    item: &PrimaryItem<'_>,
    mut push: impl FnMut(&[u8]) -> Result<()>,
) -> Result<(Format, u64)> {
    let mut area = 0;
    let mut config = item.hevc_config.ok_or(Invalid("missing hvcC"))?;
    let mut sample = item.data.as_ref();
    let header = take(&mut config, 23)?;
    let format = pixel_format(header)?;
    // Some older HEIC writers use one 8-bit pixi entry even for 4:2:0,
    // sometimes sharing it with a monochrome alpha item. Use hvcC for
    // the plane layout. Every SPS must independently confirm that layout
    // and both depths before we submit the picture.
    if item.pixel_depths.is_some_and(|depths| {
        let compact = format == Format::I420 && depths.len() == 1;
        (!compact && depths.len() != format.plane_count())
            || depths.iter().any(|&bits| bits != format.bit_depth())
    }) {
        return Err(Unsupported("pixel depth"));
    }
    let prefix = usize::from(header[21] & 3) + 1;
    if prefix == 3 {
        return Err(Invalid("reserved NAL length size"));
    }
    let mut count = 0;
    let mut parameters = 0u8;
    let mut picture = false;
    let mut send = |nal: &[u8], expected: Option<u8>| -> Result<()> {
        count += 1;
        if count > MAX_NALS || nal.len() > i32::MAX as usize {
            return Err(Limit);
        }
        let kind = nal_type(nal)?;
        if expected.is_some_and(|tag| tag != kind) {
            return Err(Invalid("hvcC NAL type"));
        }
        match kind {
            32..=34 => {
                if kind == 33 {
                    let (_, pixels) = checked_profile(&nal[2..], item.width, item.height, format)?;
                    area = area.max(pixels);
                }
                parameters |= 1 << (kind - 32);
            }
            16..=21 if expected.is_none() => {
                if parameters != 7 {
                    return Err(Invalid("missing VPS, SPS or PPS"));
                }
                let first = nal[2] & 0x80 != 0;
                if first == picture {
                    return Err(Unsupported("expected one independent picture"));
                }
                picture = true;
            }
            39 | 40 => {}                       // prefix/suffix SEI
            35..=38 if expected.is_none() => {} // delimiter, end and filler
            _ => return Err(Unsupported("HEVC NAL type")),
        }
        push(nal)
    };
    for _ in 0..header[22] {
        let kind = take(&mut config, 1)?[0] & 63;
        let num = length(&mut config, 2)?;
        for _ in 0..num {
            let len = length(&mut config, 2)?;
            send(take(&mut config, len)?, Some(kind))?;
        }
    }
    if !config.is_empty() {
        return Err(Invalid("trailing hvcC data"));
    }
    while !sample.is_empty() {
        let len = length(&mut sample, prefix)?;
        send(take(&mut sample, len)?, None)?;
    }
    if !picture {
        return Err(Invalid("missing HEVC picture"));
    }
    Ok((format, area))
}

// hvc1 stores all parameter sets in the sample description. Validate
// every SPS against the track before queuing any configuration data.
pub(super) fn track_format(track: &heif_core::HeicTrack<'_>, index: usize) -> Result<Format> {
    let entry = track.sample_entry(index).ok_or(Invalid("sample entry"))?;
    let format = pixel_format(entry.hevc_config)?;
    for nal in entry.config_nals() {
        if nal[0] >> 1 == 33 {
            let (w, h) = track
                .sample_dimensions(index)
                .ok_or(Invalid("sample dimensions"))?;
            check_sps(&nal[2..], w, h, format)?;
        }
    }
    Ok(format)
}

/// One access unit per sample. Inter pictures are allowed only after the
/// start of a sequence. Keep the still-item independent-picture rule above.
pub(super) fn submit_sample(
    mut bytes: &[u8],
    prefix: usize,
    first: bool,
    mut push: impl FnMut(&[u8]) -> Result<()>,
) -> Result<u8> {
    let mut picture = None;
    let mut count = 0;
    while !bytes.is_empty() {
        count += 1;
        if count > MAX_NALS {
            return Err(Limit);
        }
        let len = length(&mut bytes, prefix)?;
        let nal = take(&mut bytes, len)?;
        let kind = nal_type(nal)?;
        match kind {
            0..=9 | 16..=21 => {
                if first && kind < 16 {
                    return Err(Invalid("dependent first HEVC sample"));
                }
                let first_slice = nal[2] & 0x80 != 0;
                if first_slice != picture.is_none() || picture.is_some_and(|k| k != kind) {
                    return Err(Invalid("HEVC sample picture boundary"));
                }
                picture = Some(kind);
            }
            35..=40 => {} // AUD, end, filler and SEI
            _ => return Err(Unsupported("hvc1 sample NAL type")),
        }
        push(nal)?;
    }
    picture.ok_or(Invalid("missing HEVC picture"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn conformance_padding_uses_a_bounded_area_before_cropping() {
        for side in [2, 16, 64] {
            check_coded_size((160, 64), (side, side)).unwrap();
        }
        // The small-image allowance is a floor on the budget, not a
        // waiver of the coded frame limit.
        check_coded_size((256, 256), (2, 2)).unwrap();
        assert_eq!(check_coded_size((258, 256), (2, 2)), Err(Limit));
        check_coded_size((576, 320), (512, 256)).unwrap();
        assert_eq!(check_coded_size((576, 322), (512, 256)), Err(Limit));
        assert_eq!(check_coded_size((16384, 16384), (16384, 16384)), Err(Limit));
        assert_eq!(check_coded_size((65536, 65536), (65536, 65536)), Err(Limit));
        assert_eq!(
            check_coded_size((161, 64), (2, 2)),
            Err(Invalid("coded dimensions"))
        );
    }

    #[test]
    fn sps_window_units_follow_subsampling_on_each_axis() {
        // x265 4.1 SPS payloads from synthetic 66x98 stills, coded at 72x104.
        // Luma-only trims six columns and six rows. 4:2:2 signals the same
        // window using three horizontal and six vertical units.
        let mono = [
            0x01, 0x04, 0x08, 0x00, 0x00, 0x03, 0x00, 0x9f, 0xf8, 0x00, 0x00, 0x03, 0x00, 0x00,
            0x1e, 0xc0, 0x92, 0x06, 0x9c, 0xf3, 0xe5, 0xba, 0x92, 0x4a, 0x6b, 0x9b, 0x80, 0x86,
            0x83, 0x02, 0x00, 0x00, 0x03, 0x00, 0x32, 0x00, 0x00, 0x03, 0x00, 0x02, 0x10,
        ];
        let yuv422 = [
            0x01, 0x04, 0x08, 0x00, 0x00, 0x03, 0x00, 0x9d, 0x38, 0x00, 0x00, 0x03, 0x00, 0x00,
            0x1e, 0xb0, 0x24, 0x81, 0xa7, 0x24, 0xed, 0x96, 0xea, 0x49, 0x29, 0xae, 0x6e, 0x02,
            0x1a, 0x0c, 0x08, 0x00, 0x00, 0x03, 0x00, 0xc8, 0x00, 0x00, 0x03, 0x00, 0x08, 0x40,
        ];
        check_sps(&mono, 66, 98, Format::I400).unwrap();
        check_sps(&yuv422, 66, 98, Format::I422p10).unwrap();
    }
}
