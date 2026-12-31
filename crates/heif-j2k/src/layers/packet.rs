// SPDX-License-Identifier: LGPL-3.0-or-later
//! Move one HT packet to a later layer without modifying any code-block.
//! A tag tree codes child values relative to the parent. Delaying every
//! block by d layers therefore changes only each inclusion tree's root.
use super::{Error, ItemError, Result, reserve};

struct Header<'a> {
    input: &'a [u8],
    output: &'a mut Vec<u8>,
    byte: usize,
    bits: u8,
    next: u8,
    stuffed: bool,
    value: u8,
    space: u8,
}

impl Header<'_> {
    fn put(&mut self, bit: u8) -> Result<()> {
        self.space -= 1;
        self.value |= bit << self.space;
        if self.space == 0 {
            if self.output.len() == self.output.capacity() {
                reserve(self.output, 1)?;
            }
            self.output.push(self.value);
            self.space = if self.value == 0xff { 7 } else { 8 };
            self.value = 0;
        }
        Ok(())
    }

    // Read only actual header bits. The stuffed bit after 0xff may move
    // to an entirely different byte in the resulting packet header.
    fn copy_bit(&mut self) -> Result<bool> {
        if self.bits == 0 {
            self.next = *self.input.get(self.byte).ok_or(Error::Encode)?;
            if self.stuffed && self.next & 0x80 != 0 {
                return Err(Error::Encode);
            }
            self.bits = if self.stuffed { 7 } else { 8 };
            self.stuffed = self.next == 0xff;
            self.byte += 1;
        }
        self.bits -= 1;
        let bit = (self.next >> self.bits) & 1;
        self.put(bit)?;
        Ok(bit != 0)
    }

    fn number(&mut self, n: u8) -> Result<usize> {
        if n > 30 {
            return Err(Error::Encode);
        }
        let mut v = 0;
        for _ in 0..n {
            v = (v << 1) | usize::from(self.copy_bit()?);
        }
        Ok(v)
    }

    fn block_len(&mut self) -> Result<usize> {
        // OpenJPH emits one HT set per block, with 1 to 3 coding passes.
        let passes = if !self.copy_bit()? {
            1
        } else if !self.copy_bit()? {
            2
        } else if self.number(2)? == 0 {
            3
        } else {
            return Err(Error::Encode);
        };
        let mut bits = 3;
        while self.copy_bit()? {
            bits += 1;
            if bits > 29 {
                return Err(Error::Encode);
            }
        }
        let cleanup = self.number(bits)?;
        if passes == 1 {
            return Ok(cleanup);
        }
        Ok(cleanup + self.number(bits + u8::from(passes == 3))?)
    }

    fn band(&mut self, width: usize, height: usize, delay: u8) -> Result<usize> {
        if width == 0 || height == 0 {
            return Ok(0);
        }
        let mut levels = [(0, 0); 16];
        let (mut w, mut h) = (width, height);
        let mut n = 0;
        let mut len = 0;
        loop {
            levels[n] = (len, w);
            n += 1;
            len += w * h;
            if w == 1 && h == 1 {
                break;
            }
            w = w.div_ceil(2);
            h = h.div_ceil(2);
        }
        // One byte of state per tree node. Inclusion and zero bit-plane
        // counts use the same path and are visited in raster order.
        let mut nodes = Vec::new();
        nodes.try_reserve_exact(len).map_err(|_| ItemError::Limit)?;
        nodes.resize(len, 0u8);
        const PRESENT: u8 = 1;
        const ABSENT: u8 = 2;
        const ZERO_PLANES: u8 = 4;
        for _ in 0..delay {
            self.put(0)?;
        }
        let mut total = 0usize;
        for y in 0..height {
            'block: for x in 0..width {
                let path = levels[..n]
                    .iter()
                    .enumerate()
                    .rev()
                    .map(|(k, (start, stride))| start + (y >> k) * stride + (x >> k));
                for pos in path.clone() {
                    if nodes[pos] == 0 {
                        nodes[pos] = if self.copy_bit()? { PRESENT } else { ABSENT };
                    }
                    if nodes[pos] == ABSENT {
                        continue 'block;
                    }
                }
                for pos in path {
                    if nodes[pos] & ZERO_PLANES == 0 {
                        while !self.copy_bit()? {}
                        nodes[pos] |= ZERO_PLANES;
                    }
                }
                total = total.checked_add(self.block_len()?).ok_or(Error::Encode)?;
                if total > self.input.len() {
                    return Err(Error::Encode);
                }
            }
        }
        Ok(total)
    }
}

pub(super) fn append(
    src: &[u8],
    delay: u8,
    bands: [(usize, usize); 3],
    dst: &mut Vec<u8>,
) -> Result<()> {
    reserve(dst, src.len())?;
    if delay == 0 || src == [0] {
        dst.extend_from_slice(src);
        return Ok(());
    }
    let mut h = Header {
        input: src,
        output: dst,
        byte: 0,
        bits: 0,
        next: 0,
        stuffed: false,
        value: 0,
        space: 8,
    };
    if !h.copy_bit()? {
        return Err(Error::Encode);
    }
    let mut body = 0usize;
    for (x, y) in bands {
        body = body
            .checked_add(h.band(x, y, delay)?)
            .ok_or(Error::Encode)?;
    }
    // A complete final 0xff requires one more stuffed byte, even when
    // no additional header bits are present.
    let end = h.byte + usize::from(h.bits == 0 && h.stuffed);
    if end > src.len() || src.len() - end != body {
        return Err(Error::Encode);
    }
    while h.space != 8 {
        h.put(0)?;
    }
    reserve(h.output, body)?;
    h.output.extend_from_slice(&src[end..]);
    Ok(())
}
