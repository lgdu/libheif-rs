// SPDX-License-Identifier: LGPL-3.0-or-later
//! Large, reusable output buffers can evict the decoder frame and cause a
//! read for ownership on every overwritten line. Stream complete cache lines
//! and use ordinary copies for the unaligned ends.
use super::{PixelError, PlaneView};
use std::arch::x86_64::*;

struct FinishStores;
impl Drop for FinishStores {
    #[allow(unused_unsafe)] // _mm_sfence was unsafe on Rust 1.85.
    fn drop(&mut self) {
        // SAFETY: SSE is part of x86-64. Publish the non-temporal stores
        // before releasing the exclusive buffer, even on errors or unwinding.
        unsafe { _mm_sfence() }
    }
}

#[target_feature(enable = "avx2")]
pub(super) unsafe fn copy(view: &PlaneView<'_>, dst: &mut [u8]) -> Result<(), PixelError> {
    let _finish = FinishStores;
    let mut offset = 0;
    view.packed_chunks(|src| {
        let end = offset + src.len();
        let dest = &mut dst[offset..end];
        offset = end;
        let head = dest.as_ptr().align_offset(64).min(src.len());
        let tail = head + ((src.len() - head) & !63);
        dest[..head].copy_from_slice(&src[..head]);
        dest[tail..].copy_from_slice(&src[tail..]);
        for i in (head..tail).step_by(64) {
            // SAFETY: the caller checked AVX2. Each input spans 64 visible
            // bytes, read unaligned. Both 32-byte writes are aligned, wholly
            // within this unique row, and disjoint from its ordinary stores.
            // No touched byte is read or written again before the sfence.
            unsafe {
                let a = _mm256_loadu_si256(src.as_ptr().add(i).cast());
                let b = _mm256_loadu_si256(src.as_ptr().add(i + 32).cast());
                _mm256_stream_si256(dest.as_mut_ptr().add(i).cast(), a);
                _mm256_stream_si256(dest.as_mut_ptr().add(i + 32).cast(), b);
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use crate::{ENCODE_COLOR, Format, PixelError, PlaneView, Planes};
    struct Rows(usize);
    impl Planes for Rows {
        fn row(&self, plane: usize, y: usize) -> &[u8] {
            static DATA: [u8; 8192] = [0x39; 8192];
            let width = if plane == 0 { 3841 } else { 1921 };
            &DATA[1..1 + 2 * width - usize::from(y == self.0)]
        }
    }
    #[test]
    fn unaligned_streaming_rows_keep_guards_and_publish_on_error() {
        let view = PlaneView::new(&Rows(usize::MAX), 3841, 1200, ENCODE_COLOR, Format::I422p12);
        let len = view.byte_len();
        let mut out = vec![0xEE; len + 32];
        view.copy_into(&mut out[7..]).unwrap();
        assert!(out[..7].iter().chain(&out[len + 7..]).all(|&x| x == 0xEE));
        assert!(out[7..len + 7].iter().all(|&x| x == 0x39));
        out[..8192].fill(0);
        let bad = PlaneView::new(&Rows(1), 3841, 1200, ENCODE_COLOR, Format::I422p12);
        assert!(matches!(bad.copy_into(&mut out), Err(PixelError::Layout)));
        assert!(out[..7682].iter().all(|&x| x == 0x39));
        assert!(out[7682..8192].iter().all(|&x| x == 0));
    }
}
