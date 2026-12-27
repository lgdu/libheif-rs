// SPDX-License-Identifier: LGPL-3.0-or-later
//! Keep sensor coordinates in the same pixel-centre frame as decoded planes.
use super::*;
use heif_core::uncompressed::RasterTransform;

impl Bad {
    fn transform(&mut self, t: RasterTransform) -> Result<(), Error> {
        let (w, h) = t.source_size();
        let (dw, dh) = t.display_size();
        if self.rows.iter().any(|&v| v >= h)
            || self.cols.iter().any(|&u| u >= w)
            || self.pixels.iter().any(|&[v, u]| u >= w || v >= h)
        {
            return Err(BAD);
        }
        // For a whole defective row only its orthogonal coordinate matters.
        // An origin outside the other axis of the crop does not hide the row.
        let visible = |p: i64, bound: u32| (0..i64::from(bound)).contains(&p);
        self.rows.retain_mut(|v| {
            let (x, y) = t.display(0, *v);
            let (p, n) = if t.swaps_axes() { (x, dw) } else { (y, dh) };
            *v = p as u32;
            visible(p, n)
        });
        self.cols.retain_mut(|u| {
            let (x, y) = t.display(*u, 0);
            let (p, n) = if t.swaps_axes() { (y, dh) } else { (x, dw) };
            *u = p as u32;
            visible(p, n)
        });
        if t.swaps_axes() {
            std::mem::swap(&mut self.rows, &mut self.cols);
        }
        self.pixels.retain_mut(|p| {
            let (x, y) = t.display(p[1], p[0]);
            *p = [y as u32, x as u32];
            visible(x, dw) && visible(y, dh)
        });
        Ok(())
    }
}

impl Nuc {
    fn transform(&mut self, t: RasterTransform) -> Result<(), Error> {
        // A lower-resolution calibration grid has no unambiguous pixel origin.
        if (self.w, self.h) != t.source_size() {
            return Err(crate::UNSUPPORTED);
        }
        let (dw, dh) = t.display_size();
        for data in [&mut self.gains, &mut self.offsets] {
            let mut out = Vec::new();
            let n = (dw as usize).checked_mul(dh as usize).ok_or(BAD)?;
            out.try_reserve_exact(n).map_err(|_| Failure::Memory)?;
            for y in 0..dh {
                for x in 0..dw {
                    let (u, v) = t.original(x, y);
                    out.push(
                        *data
                            .get(v as usize * self.w as usize + u as usize)
                            .ok_or(BAD)?,
                    );
                }
            }
            *data = out;
        }
        (self.w, self.h) = (dw, dh);
        Ok(())
    }
}

impl Sensor {
    fn transform(&mut self, t: RasterTransform) -> Result<(), Error> {
        if t.is_identity() {
            return Ok(());
        }
        for p in &mut self.bad {
            p.transform(t)?;
        }
        for p in &mut self.nuc {
            p.transform(t)?;
        }
        for p in &mut self.polar {
            // A translation only changes the phase of a repeated pattern.
            // Do not guess a different convention for the physical angle.
            let (x, y) = t.display(0, 0);
            if t.display(1, 1) != (x + 1, y + 1) || t.swaps_axes() {
                return Err(crate::UNSUPPORTED);
            }
            (p.w, p.h, p.angles) = t.pattern(p.w, p.h, &p.angles).map_err(Failure::from)?;
        }
        Ok(())
    }
}

impl Image {
    pub(crate) fn transform_capture(&mut self, t: RasterTransform) {
        if t.display_size() != (self.width, self.height) {
            self.invalidate_capture();
            return;
        }
        if let Some(camera) = &mut self.camera {
            camera.transform(t);
        }
        let sensor = &mut self.components.sensor;
        // Preserve capture-space metadata as a unit when calibration
        // cannot be resampled (e.g. sub-resolution NUC). It stays readable
        // but may not be serialized as corrected display coordinates.
        if !t.is_identity()
            && (sensor.nuc.iter().any(|n| (n.w, n.h) != t.source_size())
                || (!sensor.polar.is_empty() && {
                    let (x, y) = t.display(0, 0);
                    t.swaps_axes() || t.display(1, 1) != (x + 1, y + 1)
                }))
        {
            sensor.incompatible = true;
            return;
        }
        if sensor.transform(t).is_err() {
            *sensor = Sensor::stale();
        }
    }
}

#[cfg(test)]
mod capture_tests {
    use super::*;
    use heif_core::GridTransform::{Crop, Rotate};

    #[test]
    fn crop_rephases_polarization_and_gathers_native_nuc_values() {
        let mut s = Sensor::default();
        s.polar.push(Polar {
            ids: vec![2],
            w: 2,
            h: 2,
            angles: vec![0., 45., 90., f32::from_bits(u32::MAX)],
        });
        s.nuc.push(Nuc {
            ids: vec![3],
            applied: 1,
            w: 4,
            h: 3,
            gains: (0..12).map(|i| i as f32).collect(),
            offsets: (0..12).map(|i| -(i as f32)).collect(),
        });
        let crop = Crop {
            left: 1,
            top: 1,
            width: 2,
            height: 2,
        };
        let t = RasterTransform::new((4, 3), &[crop]).unwrap();
        s.transform(t).map_err(|e| e.code).unwrap();
        assert_eq!(s.polar[0].angles[0].to_bits(), u32::MAX);
        assert_eq!(s.polar[0].angles[1..], [90., 45., 0.]);
        assert_eq!(s.nuc[0].gains, [5., 6., 9., 10.]);
        assert_eq!(s.nuc[0].offsets, [-5., -6., -9., -10.]);
        let t = RasterTransform::new((2, 2), &[Rotate(1)]).unwrap();
        let mut rotated = s.clone();
        assert!(rotated.transform(t).is_err());
        s.polar.clear();
        s.transform(t).map_err(|e| e.code).unwrap();
        assert_eq!(s.nuc[0].gains, [6., 10., 5., 9.]);
        assert!(
            s.transform(RasterTransform::new((4, 3), &[crop]).unwrap())
                .is_err()
        );
    }
}
