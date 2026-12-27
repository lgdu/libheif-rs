// SPDX-License-Identifier: LGPL-3.0-or-later
//! Unit-scale item geometry shared by pixels, bad-pixel maps and calibration.
use super::*;
use crate::{GridTransform, RegionTransform};

/// Integral pixel-centre transform in property association order. There is no
/// rescaling. Coordinates outside a crop remain signed until clipped by the caller.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RasterTransform {
    source: (u32, u32),
    display: (u32, u32),
    pub(crate) x: [i64; 3],
    pub(crate) y: [i64; 3],
}

impl RasterTransform {
    pub fn new(size: (u32, u32), operations: &[GridTransform]) -> Result<Self> {
        Self::from_region(size, RegionTransform::camera_operations(size, operations)?)
    }

    pub(crate) fn from_region(size: (u32, u32), t: RegionTransform) -> Result<Self> {
        let (x, y) = t.point((0, 0));
        let (a, c) = t.extent((1, 0));
        let (b, d) = t.extent((0, 1));
        if ![a, b, c, d].iter().all(|&v| matches!(v, -1. | 0. | 1.))
            || a.abs() + b.abs() != 1.
            || c.abs() + d.abs() != 1.
            || (a * d - b * c).abs() != 1.
            || x.fract() != 0.
            || y.fract() != 0.
        {
            return Err(Error::Unsupported("non-integral raster transform"));
        }
        let tr = Self {
            source: size,
            display: t.display_size(),
            x: [a as i64, b as i64, x as i64],
            y: [c as i64, d as i64, y as i64],
        };
        // A signed permutation is bounded by these two opposite corners.
        let (w, h) = tr.display;
        for (u, v) in [(0, 0), (w - 1, h - 1)] {
            let (x, y) = tr.original(u, v);
            if !(0..i64::from(size.0)).contains(&x) || !(0..i64::from(size.1)).contains(&y) {
                return Err(Error::Invalid("raster transform bounds"));
            }
        }
        Ok(tr)
    }

    pub fn source_size(self) -> (u32, u32) {
        self.source
    }
    pub fn display_size(self) -> (u32, u32) {
        self.display
    }
    pub fn swaps_axes(self) -> bool {
        self.x[0] == 0
    }
    pub fn is_identity(self) -> bool {
        self.source == self.display && self.x == [1, 0, 0] && self.y == [0, 1, 0]
    }
    pub fn display(self, x: u32, y: u32) -> (i64, i64) {
        let eval = |[a, b, c]: [i64; 3]| a * i64::from(x) + b * i64::from(y) + c;
        (eval(self.x), eval(self.y))
    }
    pub fn original(self, x: u32, y: u32) -> (i64, i64) {
        let u = i64::from(x) - self.x[2];
        let v = i64::from(y) - self.y[2];
        (u * self.x[0] + v * self.y[0], u * self.x[1] + v * self.y[1])
    }

    /// Rephase a repeating pattern, including sites outside the visible
    /// rectangle when the crop is narrower than one full period.
    pub fn pattern<T: Copy>(self, w: u16, h: u16, sites: &[T]) -> Result<(u16, u16, Vec<T>)> {
        if w == 0 || h == 0 || usize::from(w) * usize::from(h) != sites.len() || sites.len() > 4096
        {
            return Err(Error::Invalid("capture pattern"));
        }
        let (dw, dh) = if self.swaps_axes() { (h, w) } else { (w, h) };
        let mut out = Vec::with_capacity(sites.len());
        for y in 0..dh {
            for x in 0..dw {
                let (u, v) = self.original(x.into(), y.into());
                let at = v.rem_euclid(h.into()) * i64::from(w) + u.rem_euclid(w.into());
                out.push(sites[at as usize]);
            }
        }
        Ok((dw, dh, out))
    }
}

impl Image {
    /// Render native sample planes. Keep the exact sample bit patterns, even
    /// for private, floating and complex components. When a crop splits a
    /// chroma cell or a quarter turn swaps asymmetric sampling axes, expand
    /// to full resolution by repeating each sample over its source cell.
    pub fn into_display(self, t: RasterTransform) -> Result<Self> {
        self.render(t, usize::MAX)
    }

    pub(super) fn render(mut self, t: RasterTransform, budget: usize) -> Result<Self> {
        if t.source != (self.width, self.height) {
            return Err(Error::Invalid("raster source size"));
        }
        self.validate_pixels()?;
        if t.is_identity() {
            return Ok(self);
        }
        let (w, h) = t.display;
        let mut target = self.layout.clone();
        target.columns = 1;
        target.rows = 1;
        if let Some(p) = &mut target.pattern {
            (p.width, p.height, p.sites) = t.pattern(p.width, p.height, &p.sites)?;
        }
        let (dx, dy) = match self.layout.sampling {
            Sampling::Full => (1, 1),
            Sampling::Yuv420 => (2, 2),
            Sampling::Yuv422 => (2, 1),
            Sampling::Yuv411 => (4, 1),
        };
        let (x, y) = t.original(0, 0);
        let aligned =
            |at: i64, sign: i64, cell: u32| (at + i64::from(sign < 0)) % i64::from(cell) == 0;
        if (t.swaps_axes() && dx != dy)
            || !aligned(x, t.x[0] + t.y[0], dx)
            || !aligned(y, t.x[1] + t.y[1], dy)
        {
            target.sampling = Sampling::Full;
        }
        let bytes = target.plane_bytes(w, h)?;
        let stored = self.layout.plane_bytes(self.width, self.height)?;
        if bytes > budget.checked_sub(stored).ok_or(Error::Limit)? {
            return Err(Error::Limit);
        }
        // Release each source plane before allocating the next destination.
        for (i, (c, plane)) in target.components.iter().zip(&mut self.planes).enumerate() {
            let (sw, _) = self.layout.dimensions(i, self.width, self.height)?;
            let (dw, dh) = target.dimensions(i, w, h)?;
            let (sx, sy) = if c.is_chroma() { (dx, dy) } else { (1, 1) };
            let (tx, ty) = if target.sampling == Sampling::Full {
                (1, 1)
            } else {
                (sx, sy)
            };
            let step = c.bytes();
            let mut data = storage::zero(dw as usize * dh as usize * step)?;
            for (y, row) in data.chunks_exact_mut(dw as usize * step).enumerate() {
                for (x, dst) in row.chunks_exact_mut(step).enumerate() {
                    let (u, v) = t.original(x as u32 * tx, y as u32 * ty);
                    let at =
                        ((v as u32 / sy) as usize * sw as usize + (u as u32 / sx) as usize) * step;
                    dst.copy_from_slice(&plane[at..at + step]);
                }
            }
            *plane = data;
        }
        self.width = w;
        self.height = h;
        self.layout = target;
        Ok(self)
    }
}

impl Layout {
    /// A storage tile inherits the image's filter lattice at its absolute
    /// origin, not necessarily the top-left site of its parent.
    pub(super) fn local_tile(&mut self, size: (u32, u32), col: u32, row: u32) -> Result<()> {
        if col >= self.columns || row >= self.rows {
            return Err(Error::Invalid("uncompressed tile index"));
        }
        if let Some(p) = &mut self.pattern {
            let (width, height) = (size.0 / self.columns, size.1 / self.rows);
            let rect = GridTransform::Crop {
                left: col * width,
                top: row * height,
                width,
                height,
            };
            let t = RasterTransform::new(size, &[rect])?;
            (p.width, p.height, p.sites) = t.pattern(p.width, p.height, &p.sites)?;
        }
        self.columns = 1;
        self.rows = 1;
        Ok(())
    }
}
