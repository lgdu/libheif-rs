// SPDX-License-Identifier: LGPL-3.0-or-later
//! Progressive HTJ2K with whole resolutions assigned to quality layers.
//! OpenJPH writes one layer. Keep each compressed code-block intact and
//! rebuild the JPEG 2000 packet headers in RLCP order. Only our own encoder's
//! output, with one precinct per nonempty component-resolution, enters here.
use super::*;
mod packet;

const MAX_PACKET: usize = 256 << 20;
const TLM_RECORDS: usize = (u16::MAX as usize - 4) / 6;

impl GridComponents {
    /// Write a progressive HTJ2K primary item. In RLCP order, one tile-part
    /// per resolution, assign each resolution to its first quality layer.
    /// For example, with three decompositions, &[0, 0, 1, 2] supplies the
    /// two coarsest resolutions first, then one more per layer. The final
    /// image has exactly the same coding passes as [Self::encode_ht].
    ///
    /// Layer indices start at zero, with no gaps. The reference grid must
    /// fit the default 32768 × 32768 precinct and at most 15 decompositions.
    /// Use [crate::decode_resolution_layers] for progressive reads. OpenJPH
    /// itself currently accepts only one quality layer on input.
    pub fn encode_ht_layers(&self, options: HtOptions<'_>, first: &[u8]) -> Result<Vec<u8>> {
        let packet = self.encode_ht_layers_packet(options, first)?;
        self.mux(&packet)
    }

    /// As [Self::encode_ht_layers], returning the raw codestream.
    pub fn encode_ht_layers_packet(&self, options: HtOptions<'_>, first: &[u8]) -> Result<Vec<u8>> {
        if options.progression != Progression::Rlcp || options.tile_parts != TileParts::Resolution {
            return Err(ItemError::Unsupported("HTJ2K layered packet order").into());
        }
        if first.len() != usize::from(options.decompositions) + 1
            || first.first() != Some(&0)
            || first.windows(2).any(|w| w[1] < w[0] || w[1] - w[0] > 1)
        {
            return Err(ItemError::Invalid("HTJ2K resolution layer assignment").into());
        }
        if first.last() == Some(&0) {
            return self.encode_ht_packet(options);
        }
        let (x, y) = self.grid.image;
        if x.saturating_add(self.width) > 32768
            || y.saturating_add(self.height) > 32768
            || options.decompositions > 15
        {
            return Err(ItemError::Unsupported("HTJ2K layered precinct geometry").into());
        }
        // Let the encoder delimit every packet. Never search the entropy
        // data or an arbitrary COM payload for the next marker.
        let stream = self.encode_ht_packet(HtOptions {
            tile_parts: TileParts::Both,
            tlm: false,
            ..options
        })?;
        let info = Codestream::parse(&stream)?;
        let shape = Shape {
            grid: self.grid,
            info,
            planes: self.format.plane_count(),
            dx: self.format.chroma_divisor() as u32,
            dy: self.format.chroma_divisor_y() as u32,
        };
        shape.build(&stream, first, options.tlm)
    }
}

struct Shape {
    grid: ReferenceGrid,
    info: Codestream,
    planes: usize,
    dx: u32,
    dy: u32,
}

// A default precinct covers this component's entire resolution. Work
// in reference coordinates until both clipped tile endpoints are known.
impl Shape {
    fn bands(&self, tile: u32, r: u8, c: usize) -> [(usize, usize); 3] {
        let info = &self.info;
        let (x, y) = self.grid.image;
        let (tx, ty) = self.grid.tile;
        let (tw, th) = (info.tile_width, info.tile_height);
        let cols = (x + info.width - tx).div_ceil(tw);
        let left = tx + tile % cols * tw;
        let top = ty + tile / cols * th;
        let sample = |s| if c == 0 { 1 } else { s };
        let scale = 1u32 << (info.levels - r);
        let span = |lo: u32, hi: u32, step: u32, block: u16, high: bool| {
            let position = |v: u32| {
                v.div_ceil(step)
                    .saturating_sub(if high { scale } else { 0 })
                    .div_ceil(if r == 0 { scale } else { scale * 2 })
            };
            let (lo, hi) = (position(lo), position(hi));
            let b = u32::from(block);
            if lo == hi {
                0
            } else {
                (hi.div_ceil(b) - lo / b) as usize
            }
        };
        std::array::from_fn(|i| {
            let band = if r == 0 {
                if i > 0 {
                    return (0, 0);
                }
                0
            } else {
                i + 1
            };
            (
                span(
                    left.max(x),
                    (left + tw).min(x + info.width),
                    sample(self.dx),
                    info.block_size.0,
                    band & 1 != 0,
                ),
                span(
                    top.max(y),
                    (top + th).min(y + info.height),
                    sample(self.dy),
                    info.block_size.1,
                    band & 2 != 0,
                ),
            )
        })
    }

    fn build(&self, src: &[u8], first: &[u8], tlm: bool) -> Result<Vec<u8>> {
        let (mut pos, cod) = main_header(src)?;
        let layers = usize::from(*first.last().ok_or(Error::Encode)?) + 1;
        let count = first.len();
        let info = &self.info;
        if usize::from(info.levels) + 1 != count
            || info.quality_layers != 1
            || !info.high_throughput
            || info.progression != 1
        {
            return Err(Error::Encode);
        }
        let tiles = self.grid.tiles(
            (info.width, info.height),
            (info.tile_width, info.tile_height),
        )? as usize;
        let mut dst = heif_pixels::reserve_pixels(src.len()).map_err(Error::Pixels)?;
        dst.extend_from_slice(&src[..pos]);
        dst[cod + 6..cod + 8].copy_from_slice(&(layers as u16).to_be_bytes());
        let table = dst.len();
        if tlm {
            for (i, start) in (0..tiles * count).step_by(TLM_RECORDS).enumerate() {
                let n = TLM_RECORDS.min(tiles * count - start);
                reserve(&mut dst, 6 + n * 6)?;
                dst.extend_from_slice(&[0xff, 0x55]);
                dst.extend_from_slice(&((4 + n * 6) as u16).to_be_bytes());
                // Two-byte tile index, four-byte tile-part length.
                dst.extend_from_slice(&[i as u8, 0x60]);
                dst.resize(dst.len() + n * 6, 0);
            }
        }
        for tile in 0..tiles {
            for (r, &delay) in first.iter().enumerate() {
                let offset = dst.len();
                reserve(&mut dst, 14 + layers * self.planes)?;
                dst.extend_from_slice(&[0xff, 0x90, 0, 10]);
                dst.extend_from_slice(&(tile as u16).to_be_bytes());
                dst.extend_from_slice(&[0, 0, 0, 0, r as u8, count as u8, 0xff, 0x93]);
                // Empty packets contain a zero present bit and zero pad.
                // A component with no precinct has no packets in any layer.
                let packets = component_parts(src, &mut pos, self.planes, tile, r, count)?;
                let present = packets.iter().filter(|b| !b.is_empty()).count();
                dst.resize(dst.len() + present * usize::from(delay), 0);
                for (c, data) in packets.iter().enumerate() {
                    if !data.is_empty() {
                        packet::append(data, delay, self.bands(tile as u32, r as u8, c), &mut dst)?;
                    }
                }
                let padding = present * (layers - usize::from(delay) - 1);
                reserve(&mut dst, padding)?;
                dst.resize(dst.len() + padding, 0);
                let len = ((dst.len() - offset) as u32).to_be_bytes();
                dst[offset + 6..offset + 10].copy_from_slice(&len);
                if tlm {
                    let i = tile * count + r;
                    let entry = table + 6 * (i + i / TLM_RECORDS + 1);
                    dst[entry..entry + 2].copy_from_slice(&(tile as u16).to_be_bytes());
                    dst[entry + 2..entry + 6].copy_from_slice(&len);
                }
            }
        }
        if src.get(pos..) != Some(&[0xff, 0xd9]) {
            return Err(Error::Encode);
        }
        reserve(&mut dst, 2)?;
        dst.extend_from_slice(&[0xff, 0xd9]);
        Ok(dst)
    }
}

fn reserve(dst: &mut Vec<u8>, count: usize) -> Result<()> {
    if count > MAX_PACKET.saturating_sub(dst.len()) {
        return Err(ItemError::Limit.into());
    }
    dst.try_reserve(count).map_err(|_| ItemError::Limit.into())
}

fn main_header(src: &[u8]) -> Result<(usize, usize)> {
    let mut pos = 2;
    let mut cod = None;
    loop {
        let data = src
            .get(pos..)
            .filter(|s| s.len() >= 4)
            .ok_or(Error::Encode)?;
        if data[..2] == [0xff, 0x90] {
            return Ok((pos, cod.ok_or(Error::Encode)?));
        }
        let n = usize::from(u16::from_be_bytes([data[2], data[3]]));
        if n < 2 || n > data.len() - 2 || data[0] != 0xff {
            return Err(Error::Encode);
        }
        match data[1] {
            0x52 if n == 12 && data[4] == 0 && cod.is_none() => cod = Some(pos),
            0x51 | 0x50 | 0x5c | 0x5d | 0x64 => (),
            _ => return Err(Error::Encode),
        }
        pos += 2 + n;
    }
}

fn component_parts<'a>(
    src: &'a [u8],
    pos: &mut usize,
    planes: usize,
    tile: usize,
    r: usize,
    count: usize,
) -> Result<[&'a [u8]; 3]> {
    let mut data: [&[u8]; 3] = [&[]; 3];
    for (c, dst) in data.iter_mut().take(planes).enumerate() {
        let part = src
            .get(*pos..)
            .filter(|s| s.len() >= 14)
            .ok_or(Error::Encode)?;
        if part[..4] != [0xff, 0x90, 0, 10]
            || part[4..6] != (tile as u16).to_be_bytes()
            || part[10] as usize != r * planes + c
            || part[11] as usize != count * planes
            || part[12..14] != [0xff, 0x93]
        {
            return Err(Error::Encode);
        }
        let n = u32::from_be_bytes(part[6..10].try_into().unwrap()) as usize;
        *dst = part.get(14..n).ok_or(Error::Encode)?;
        *pos += n;
    }
    Ok(data)
}
