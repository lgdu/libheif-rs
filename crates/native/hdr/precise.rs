// SPDX-License-Identifier: LGPL-3.0-or-later
//! Rare curves where rounding the base-plus-offset LUT to f32 can
//! erase the SDR signal, or large colours can cancel in the matrix.
use super::{Compose, Display, IsoGainMapMetadata};

pub(super) fn needed(m: &IsoGainMapMetadata) -> bool {
    m.base_offset
        .iter()
        .chain(&m.alternate_offset)
        .any(|v| v.abs() > 1.)
        || m.gain_map_max.iter().any(|&v| v > 7.)
}

pub(super) struct Precise<'a> {
    samples: &'a [u8],
    map: (usize, usize),
    size: (usize, usize),
    m: &'a IsoGainMapMetadata,
    matrix: Option<[[f64; 3]; 3]>,
    quant: f64,
    base: [f64; 256],
}

impl<'a> Precise<'a> {
    pub(super) fn new(
        samples: &'a [u8],
        map: (u32, u32),
        size: (usize, usize),
        m: &'a IsoGainMapMetadata,
        display: Display,
    ) -> Self {
        Self {
            samples,
            map: (map.0 as usize, map.1 as usize),
            size,
            m,
            matrix: display.matrix.map(|x| x.1),
            quant: 65535. / display.stops.exp2(),
            base: std::array::from_fn(super::linear),
        }
    }
    fn sample(&self, x: usize, y: usize, c: usize) -> f64 {
        let (w, h) = self.map;
        let axis = |p: usize, src: usize, dst: usize| {
            let f = ((p as f64 + 0.5) * src as f64 / dst as f64 - 0.5).clamp(0., (src - 1) as f64);
            (f as usize, (f as usize + 1).min(src - 1), f.fract())
        };
        let (l, r, dx) = axis(x, w, self.size.0);
        let (t, b, dy) = axis(y, h, self.size.1);
        let at = |i, j| f64::from(self.samples[(j * w + i) * self.m.channels as usize + c]);
        let lerp = |a: f64, b: f64, t: f64| a + (b - a) * t;
        lerp(
            lerp(at(l, t), at(r, t), dx),
            lerp(at(l, b), at(r, b), dx),
            dy,
        ) / 255.
    }
}

impl Compose for Precise<'_> {
    fn size(&self) -> (usize, usize) {
        self.size
    }
    fn row(&self, x: usize, y: usize, src: &[u8], dst: &mut [u8], flip: bool) {
        let m = self.m;
        for (i, out) in dst.chunks_exact_mut(6).enumerate() {
            let at = if flip { src.len() - 3 * (i + 1) } else { 3 * i };
            let rgb = std::array::from_fn(|c| {
                let k = if m.channels == 1 { 0 } else { c };
                let f = self.sample(x + i, y, k).powf(m.gamma[k].recip());
                let stops = m.gain_map_min[k] + (m.gain_map_max[k] - m.gain_map_min[k]) * f;
                let value = self.base[usize::from(src[at + c])];
                let base = m.base_offset[k];
                let alt = m.alternate_offset[k];
                if stops.abs() < 0.5 {
                    // Preserve the low bits when gain is near one and the
                    // two large offsets nearly cancel.
                    value * stops.exp2()
                        + (base - alt)
                        + base * (std::f64::consts::LN_2 * stops).exp_m1()
                } else {
                    (value + base).mul_add(stops.exp2(), -alt)
                }
            });
            let result = match self.matrix {
                None => rgb,
                Some(matrix) => matrix.map(|[a, b, c]| a * rgb[0] + b * rgb[1] + c * rgb[2]),
            };
            for (word, v) in out.chunks_exact_mut(2).zip(result) {
                word.copy_from_slice(&((v * self.quant).round() as u16).to_le_bytes());
            }
        }
    }
}
