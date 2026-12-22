// SPDX-License-Identifier: LGPL-3.0-or-later
//! HEVC configuration arrays and length-prefixed image NAL units. The input
//! bytes (including emulation prevention) go straight to de265_push_NAL.
use crate::{
    DecodeError::{self, Invalid, Limit, Unsupported},
    Format, MAX_PIXELS,
};
use heif_core::PrimaryItem;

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

// The 12 profile_tier_level bytes also populate the encoder's hvcC record.
pub(crate) fn check_sps(
    payload: &[u8],
    width: u32,
    height: u32,
    format: Format,
) -> Result<[u8; 12]> {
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
    if bits.ue()? != 1 {
        return Err(Unsupported("HEVC chroma format"));
    }
    let w = bits.ue()?;
    let h = bits.ue()?;
    if w == 0 || h == 0 || w % 2 != 0 || h % 2 != 0 {
        return Err(Invalid("coded dimensions"));
    }
    // An encoder may pad to a coding tree unit. Bound even the
    // pre-crop surface before it reaches a native frame allocator.
    if w.checked_mul(h).ok_or(Limit)? > MAX_PIXELS
        || w > width.saturating_add(64)
        || h > height.saturating_add(64)
    {
        return Err(Limit);
    }
    let mut visible = [w, h];
    if bits.read(1)? != 0 {
        for dim in &mut visible {
            let a = bits.ue()?;
            let b = bits.ue()?;
            let trim = a
                .checked_add(b)
                .and_then(|n| n.checked_mul(2))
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
    Ok(profile)
}

pub fn submit(item: &PrimaryItem<'_>, mut push: impl FnMut(&[u8]) -> Result<()>) -> Result<Format> {
    let mut config = item.hevc_config.ok_or(Invalid("missing hvcC"))?;
    let mut sample = item.data.as_ref();
    let header = take(&mut config, 23)?;
    if header[0] != 1 {
        return Err(Unsupported("hvcC version"));
    }
    // hvcC stores chroma_format_idc and the luma/chroma depths minus 8.
    let format = match (header[16] & 3, header[17] & 7, header[18] & 7) {
        (1, 0, 0) => Format::I420,
        (1, 2, 2) => Format::I420p10,
        _ => return Err(Unsupported("hvcC pixel format")),
    };
    if item
        .pixel_depths
        .is_some_and(|d| d != [format.bit_depth(); 3])
    {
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
        if nal.len() < 3 || nal[0] & 0x80 != 0 || nal[1] & 7 == 0 {
            return Err(Invalid("NAL header"));
        }
        if nal[0] & 1 != 0 || nal[1] & 0xf8 != 0 {
            return Err(Unsupported("multilayer HEVC"));
        }
        let kind = (nal[0] >> 1) & 63;
        if expected.is_some_and(|tag| tag != kind) {
            return Err(Invalid("hvcC NAL type"));
        }
        match kind {
            32..=34 => {
                if kind == 33 {
                    check_sps(&nal[2..], item.width, item.height, format)?;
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
    Ok(format)
}
