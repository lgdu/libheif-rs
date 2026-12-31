// SPDX-License-Identifier: LGPL-3.0-or-later
//! Encode linear, display-referred RGB into BT.2100 RGB code words.
use super::{DecodeError, HdrImage, HdrPrimaries, Invalid, Result, applied, display::Matrix};
use crate::{WideFormat, WideImage};
use std::sync::LazyLock;
mod sdr;
pub use sdr::SdrToneMap;
#[cfg(target_arch = "x86_64")]
mod avx2;
#[cfg(all(target_arch = "aarch64", target_endian = "little"))]
mod neon;

/// Output transfer characteristic for 10-bit BT.2020 RGB, HEIC and AVIF.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HdrTransfer {
    /// SMPTE ST 2084. Reference white is 203 cd/m².
    Pq,
    /// BT.2100 HLG, 1000 cd/m² reference display, system gamma 1.2.
    Hlg,
}

impl HdrImage {
    pub(super) fn validate(&self) -> Result<()> {
        let n = self
            .width
            .checked_mul(self.height)
            .ok_or(DecodeError::Limit)?;
        if n > crate::MAX_PIXELS {
            return Err(DecodeError::Limit);
        }
        if n == 0
            || self.rgb16_le.len() != n as usize * 6
            || !self.headroom.is_finite()
            || self.headroom < 1.
        {
            return Err(Invalid("linear HDR image"));
        }
        Ok(())
    }

    /// Convert linear RGB16 to full-range BT.2020 RGB10 (low bits of
    /// little-endian words). Supply the primaries of the *rendered* image.
    /// Clip out-of-gamut components. There is no highlight roll-off.
    pub fn to_bt2020_10bit(
        &self,
        source: HdrPrimaries,
        transfer: HdrTransfer,
    ) -> Result<WideImage> {
        self.validate()?;
        let mut rgb16_le = Vec::new();
        rgb16_le
            .try_reserve_exact(self.rgb16_le.len())
            .map_err(|_| DecodeError::Limit)?;
        rgb16_le.extend_from_slice(&self.rgb16_le);
        Self { rgb16_le, ..*self }.into_bt2020_10bit_with_threads(source, transfer, 1)
    }

    // Shared by in-place full-frame export and the file encoder's
    // two-row staging buffer. The closure owns its tables, never borrows pixels.
    pub(crate) fn signal_encoder(
        &self,
        source: HdrPrimaries,
        transfer: HdrTransfer,
    ) -> Result<impl Fn(&mut [u8]) + Sync + use<>> {
        self.validate()?;
        let matrix = Matrix::between(source, HdrPrimaries::Bt2020);
        let scale = f64::from(self.headroom) / 65535.;
        let pq = if transfer == HdrTransfer::Pq && matrix.is_none() {
            // Each boundary is the light level at a half code. Invert
            // 1023 boundaries once, never exponentiate individual pixels.
            let mut table = vec![0u16; 65536];
            let mut start = 0;
            for i in 0..1023 {
                let end =
                    ((applied::pq((i as f64 + 0.5) / 1023.) / scale).ceil() as usize).min(65536);
                table[start..end].fill(i);
                start = end;
            }
            table[start..].fill(1023);
            Some(table)
        } else {
            None
        };
        Ok(move |buf: &mut [u8]| {
            if let Some(table) = &pq {
                for word in buf.chunks_exact_mut(2) {
                    let i = u16::from_le_bytes([word[0], word[1]]);
                    word.copy_from_slice(&table[i as usize].to_le_bytes());
                }
                return;
            }

            if transfer == HdrTransfer::Hlg && matrix.is_none() {
                HLG.render(buf, scale);
                return;
            }
            for pix in buf.chunks_exact_mut(6) {
                let mut rgb =
                    [0, 2, 4].map(|i| f64::from(u16::from_le_bytes([pix[i], pix[i + 1]])) * scale);
                if let Some(m) = matrix {
                    let [r, g, b] = rgb;
                    rgb = m.1.map(|[a, b1, c]| (a * r + b1 * g + c * b).max(0.));
                }
                let code = match transfer {
                    HdrTransfer::Pq => rgb.map(pq_code),
                    HdrTransfer::Hlg => {
                        let [r, g, b] = rgb;
                        let y = (0.2627 * r + 0.678 * g + 0.0593 * b) * (203. / 1000.);
                        let factor = inverse_ootf(y);
                        rgb.map(|v| HLG.code(v * factor))
                    }
                };
                for (d, v) in pix.chunks_exact_mut(2).zip(code) {
                    d.copy_from_slice(&v.to_le_bytes());
                }
            }
        })
    }

    /// As [Self::to_bt2020_10bit], reusing the image allocation with
    /// a total budget of 1 to 64 threads including the caller.
    pub fn into_bt2020_10bit_with_threads(
        mut self,
        source: HdrPrimaries,
        transfer: HdrTransfer,
        threads: u32,
    ) -> Result<WideImage> {
        if !(1..=64).contains(&threads) {
            return Err(Invalid("thread count"));
        }
        let render = self.signal_encoder(source, transfer)?;
        let chunk = (self.rgb16_le.len() / 6).div_ceil(threads as usize) * 6;
        std::thread::scope(|scope| {
            let mut blocks = self.rgb16_le.chunks_mut(chunk);
            let first = blocks.next().unwrap();
            for block in blocks {
                std::thread::Builder::new()
                    .spawn_scoped(scope, || render(block))
                    .map_err(|_| DecodeError::Limit)?;
            }
            render(first);
            Ok::<(), DecodeError>(())
        })?;
        Ok(WideImage {
            width: self.width,
            height: self.height,
            bit_depth: 10,
            format: WideFormat::RgbLe,
            source_color: heif_core::Nclx {
                primaries: 9,
                transfer: if transfer == HdrTransfer::Pq { 16 } else { 18 },
                matrix: 0,
                full_range: true,
            },
            bytes: self.rgb16_le,
        })
    }
}

fn pq_code(linear: f64) -> u16 {
    let p = (linear * (203. / 10000.)).min(1.).powf(2610. / 16384.);
    let code = ((3424. / 4096. + 2413. / 128. * p) / (1. + 2392. / 128. * p)).powf(2523. / 32.);
    (code * 1023. + 0.5) as u16
}

const FIRST: usize = (1023 - 26) * 32;
static ROOTS: LazyLock<Vec<(f64, f64)>> = LazyLock::new(|| {
    (FIRST..FIRST + 27 * 32)
        .map(|i| {
            let a = f64::from_bits((i as u64) << 47);
            (a.recip(), (203. / 1000.) * a.powf(-1. / 6.))
        })
        .collect()
});

// Inverting display RGB = scene RGB * Y_scene^0.2 requires Y_display^(-1/6).
// The same octave reduction as in applied::hlg_ootf keeps t <= 1/32.
// Unusual luminances, including tiny values after gamut conversion, fall
// back to powf outside the table.
#[inline]
fn inverse_ootf(y: f64) -> f64 {
    let Some(&(inv, factor)) = ROOTS.get(((y.to_bits() >> 47) as usize).wrapping_sub(FIRST)) else {
        return if y == 0. {
            0.
        } else {
            (203. / 1000.) * y.powf(-1. / 6.)
        };
    };
    let t = y * inv - 1.;
    // Pair even and odd coefficients to keep independent terms in flight.
    let a = 1. - t / 6.;
    let b = 0.09722222222222222 - 0.07021604938271607 * t;
    let c = 0.05558770576131689 - 0.04632308813443074 * t;
    let d = 0.03988932589353759 - 0.0351405966204974 * t;
    let e = 0.031480117805862254 - 0.02856529208309723 * t;
    let t2 = t * t;
    let t4 = t2 * t2;
    factor * ((a + t2 * b) + t4 * ((c + t2 * d) + t4 * e))
}

// Split each octave into 512 buckets. The half-code boundaries grow
// faster than the bucket width for both branches of the HLG OETF.
// Store the code at the left edge and the exact bit offset of the next
// boundary in a single cache read. Check that at most one falls inside.
const START: usize = (1023 - 24) * 512;
const END: usize = 1023 * 512;
const UNIT: u64 = 1 << 43;
struct HlgTable {
    bins: Vec<u64>,
}
static HLG: LazyLock<HlgTable> = LazyLock::new(|| {
    let edges: Vec<_> = (0..1023)
        .map(|i| applied::hlg_scene((i as f64 + 0.5) / 1023.).to_bits())
        .chain([u64::MAX, u64::MAX])
        .collect();
    let mut j = 0;
    let bins = (START..=END)
        .map(|i| {
            let x = (i as u64) << 43;
            while edges[j] <= x {
                j += 1;
            }
            assert!(edges[j + 1] >= x + UNIT);
            ((j as u64) << 44) | (edges[j] - x).min(UNIT)
        })
        .collect();
    HlgTable { bins }
});
impl HlgTable {
    #[inline(always)]
    fn code(&self, x: f64) -> u16 {
        let v = x.to_bits().clamp((START as u64) << 43, (END as u64) << 43);
        let packed = self.bins[((v >> 43) as usize) - START];
        (packed >> 44) as u16 + u16::from((v & (UNIT - 1)) >= (packed & (UNIT * 2 - 1)))
    }

    fn render(&self, buf: &mut [u8], scale: f64) {
        #[allow(unused_mut)] // Only the SIMD paths advance the scalar starting position.
        let mut done = 0;
        if scale <= 4. / 65535. {
            #[cfg(target_arch = "x86_64")]
            if is_x86_feature_detected!("avx2") {
                done = buf.len() / 48 * 48;
                // SAFETY: AVX2 available, complete eight-pixel blocks only.
                unsafe {
                    avx2::render(self, &mut buf[..done], scale);
                }
            }
            #[cfg(all(target_arch = "aarch64", target_endian = "little"))]
            if std::arch::is_aarch64_feature_detected!("neon") {
                done = buf.len() / 48 * 48;
                neon::render(self, &mut buf[..done], scale);
            }
        }
        self.scalar(&mut buf[done..], scale);
    }

    fn scalar(&self, buf: &mut [u8], scale: f64) {
        for pixel in buf.chunks_exact_mut(6) {
            let [r, g, b] =
                [0, 2, 4].map(|i| f64::from(u16::from_le_bytes([pixel[i], pixel[i + 1]])));
            let y = (r * 0.2627 + g * 0.678 + b * 0.0593) * (scale * 203. / 1000.);
            let factor = scale * inverse_ootf(y);
            for (word, v) in pixel.chunks_exact_mut(2).zip([r, g, b]) {
                word.copy_from_slice(&self.code(v * factor).to_le_bytes());
            }
        }
    }
}
