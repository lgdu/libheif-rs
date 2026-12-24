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
