// SPDX-License-Identifier: LGPL-3.0-or-later
// In-memory BMFF boxes. Callers bound all lengths and offsets before writing.
pub(crate) struct Writer(pub(crate) Vec<u8>);
impl Writer {
    pub(crate) fn u16(&mut self, n: u16) {
        self.0.extend_from_slice(&n.to_be_bytes());
    }
    pub(crate) fn u32(&mut self, n: u32) {
        self.0.extend_from_slice(&n.to_be_bytes());
    }
    pub(crate) fn patch(&mut self, at: usize, value: usize) {
        self.0[at..at + 4].copy_from_slice(&(value as u32).to_be_bytes());
    }
    pub(crate) fn start(&mut self, kind: &[u8; 4]) -> usize {
        let pos = self.0.len();
        self.u32(0);
        self.0.extend_from_slice(kind);
        pos
    }
    pub(crate) fn end(&mut self, pos: usize) {
        self.patch(pos, self.0.len() - pos);
    }
    pub(crate) fn leaf(&mut self, kind: &[u8; 4], data: &[u8]) {
        let pos = self.start(kind);
        self.0.extend_from_slice(data);
        self.end(pos);
    }
}

/// MSB-first output used by the depth SEI writer. A partial final byte
/// stays in the vector with its low bits clear until the next field.
#[derive(Default)]
pub(crate) struct BitWriter(pub(crate) Vec<u8>, pub(crate) usize);

impl BitWriter {
    pub(crate) fn put(&mut self, value: u32, n: usize) {
        assert!(n <= 32);
        if self.1 % 8 == 0 && n % 8 == 0 {
            self.bytes(&value.to_be_bytes()[4 - n / 8..]);
            return;
        }
        for bit in (0..n).rev() {
            if self.1 % 8 == 0 {
                self.0.push(0);
            }
            let byte = self.byte_index();
            self.0[byte] |= (((value >> bit) & 1) as u8) << (7 - self.1 % 8);
            self.1 += 1;
        }
    }

    fn byte_index(&self) -> usize {
        self.1 / 8
    }

    pub(crate) fn align(&mut self) {
        self.1 = self.0.len() * 8;
    }

    fn bytes(&mut self, data: &[u8]) {
        assert_eq!(self.1 % 8, 0);
        self.0.extend_from_slice(data);
        self.1 += data.len() * 8;
    }
}

#[cfg(test)]
mod bitstream_tests;
