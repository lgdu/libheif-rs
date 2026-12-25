// SPDX-License-Identifier: LGPL-3.0-or-later
use super::{
    Error, ImageIndex, MAX_ITEM_BYTES, MaskImage, Point, Reader, Result, Size, item_data, pixels,
};
use crate::item::{
    Orientation,
    grid::{GridProperties, region_crop},
    required, visit_associations,
};

#[derive(Default)]
pub(super) struct Properties<'a> {
    pub size: Size,
    mask_depth: Option<u8>,
    ops: GridProperties<'a>,
    crop: Option<&'a [u8]>,
}

/// Reference coordinates to displayed pixels, preserving signed extents.
/// Coordinates are not clipped to the visible canvas.
#[derive(Clone, Copy, Debug)]
pub struct RegionTransform {
    x: [f64; 3],
    y: [f64; 3],
    size: Size,
    legacy: bool,
}

impl RegionTransform {
    /// Apply to a point, corner, centre or polygon vertex.
    pub fn point(&self, (x, y): Point) -> (f64, f64) {
        let (x, y) = (f64::from(x), f64::from(y));
        // region.cc in 1.23.7 uses the input X twice in the first row.
        (
            self.x[0] * x + self.x[1] * if self.legacy { x } else { y } + self.x[2],
            self.y[0] * x + self.y[1] * y + self.y[2],
        )
    }

    /// Apply to a rectangle's size or an ellipse's radii, without translation.
    /// Take absolute values for unsigned display radii.
    pub fn extent(&self, (w, h): Size) -> (f64, f64) {
        let (w, h) = (f64::from(w), f64::from(h));
        (self.x[0] * w + self.x[1] * h, self.y[0] * w + self.y[1] * h)
    }

    pub fn display_size(&self) -> Size {
        self.size
    }
}

impl Properties<'_> {
    fn transform(&self, reference: Size, legacy: bool) -> Result<RegionTransform> {
        if reference.0 == 0 || reference.1 == 0 {
            return Err(Error::Invalid("region reference size"));
        }
        let (mut w, mut h) = self.size;
        let mut x = [f64::from(w) / f64::from(reference.0), 0., 0.];
        let mut y = [0., f64::from(h) / f64::from(reference.1), 0.];
        let flip = |v: [f64; 3], n: u32| [-v[0], -v[1], f64::from(n - 1) - v[2]];
        for i in 0..=self.ops.orientation.len() {
            if let Some(clap) = self.crop.filter(|_| i == self.ops.crop_index) {
                let (left, top, cw, ch) = region_crop(w, h, clap, !legacy)?;
                x[2] -= left as f64;
                y[2] -= top as f64;
                (w, h) = (cw, ch);
            }
            match self.ops.orientation.get(i) {
                Some(Orientation::Mirror(0)) => y = flip(y, h),
                Some(Orientation::Mirror(1)) => x = flip(x, w),
                Some(Orientation::Rotate(1)) => {
                    (x, y) = (y, flip(x, w));
                    (w, h) = (h, w);
                }
                Some(Orientation::Rotate(2)) => {
                    (x, y) = (flip(x, w), flip(y, h));
                }
                Some(Orientation::Rotate(3)) => {
                    (x, y) = (flip(y, h), x);
                    (w, h) = (h, w);
                }
                _ => (),
            }
        }
        Ok(RegionTransform {
            x,
            y,
            size: (w, h),
            legacy,
        })
    }
}

impl<'a> ImageIndex<'a> {
    pub(super) fn region_properties(&self, id: u32) -> Result<Properties<'a>> {
        let image = self.item(id).ok_or(Error::Missing("region target"))?;
        if !image.is_image || image.protected {
            return Err(Error::Invalid("region target"));
        }
        let mut props = Properties::default();
        let mut seen = false;
        visit_associations(required(self.meta, b"iprp")?, |current, a| {
            if current != id {
                return Ok(());
            }
            if std::mem::replace(&mut seen, true) {
                return Err(Error::Invalid("duplicate region target association"));
            }
            a.for_each(|p, essential| {
                let mut r = Reader(p.payload);
                match &p.kind {
                    b"ispe" => {
                        if props.size != (0, 0) {
                            return Err(Error::Invalid("duplicate ispe"));
                        }
                        r.full(0, 0)?;
                        props.size = (r.uint(4)? as u32, r.uint(4)? as u32);
                        if props.size.0 == 0 || props.size.1 == 0 {
                            return Err(Error::Invalid("region dimensions"));
                        }
                        r.end()?;
                    }
                    b"mskC" => {
                        r.full(0, 0)?;
                        if props.mask_depth.replace(r.uint(1)? as u8).is_some() {
                            return Err(Error::Invalid("duplicate mskC"));
                        }
                        r.end()?;
                    }
                    b"clap" | b"imir" | b"irot" => {
                        if &p.kind == b"clap" && props.crop.replace(p.payload).is_some() {
                            return Err(Error::Invalid("duplicate clap"));
                        }
                        props.ops.read(p)?;
                    }
                    b"pixi" => (),
                    _ if essential && &image.kind == b"mski" => {
                        return Err(Error::Unsupported("essential mask property"));
                    }
                    _ => (),
                }
                Ok(())
            })
        })?;
        if props.size == (0, 0) {
            return Err(Error::Missing("region target dimensions"));
        }
        Ok(props)
    }

    /// Scale to ispe, then apply clap, imir and irot in association order.
    pub fn region_transform(&self, image_id: u32, reference_size: Size) -> Result<RegionTransform> {
        self.region_properties(image_id)?
            .transform(reference_size, false)
    }

    /// Reproduce libheif 1.23.7 region getters, including nominal (unclipped)
    /// apertures and their use of X for both terms of the transformed X.
    pub fn libheif_region_transform(
        &self,
        image_id: u32,
        reference_size: Size,
    ) -> Result<RegionTransform> {
        self.region_properties(image_id)?
            .transform(reference_size, true)
    }

    /// Decode an uncompressed mask in its own display orientation. The mask
    /// region's placement does not cause any resampling of this plane.
    pub fn mask_image(&self, id: u32) -> Result<MaskImage> {
        if !self.item(id).is_some_and(|i| &i.kind == b"mski") {
            return Err(Error::Unsupported("mask image codec"));
        }
        let props = self.region_properties(id)?;
        let bits = props.mask_depth.ok_or(Error::Missing("mskC"))?;
        if !matches!(bits, 8 | 16) {
            return Err(Error::Unsupported("mski depth"));
        }
        let step = usize::from(bits / 8);
        let n = pixels(props.size)? * step;
        if n > MAX_ITEM_BYTES {
            return Err(Error::Limit);
        }
        let data = item_data(self.file, self.meta, id as usize, n)?;
        if data.len() != n {
            return Err(Error::Truncated);
        }
        let t = props.transform(props.size, false)?;
        let (width, height) = t.size;
        let bytes = if props.crop.is_none() && props.ops.orientation.is_empty() {
            data.into_owned()
        } else {
            // A unit-scale signed permutation has an inverse equal to its
            // transpose. Only visit output pixels inside the aperture.
            let mut dst = vec![0; pixels(t.size)? * step];
            for (i, pixel) in dst.chunks_exact_mut(step).enumerate() {
                let x = (i % width as usize) as f64 - t.x[2];
                let y = (i / width as usize) as f64 - t.y[2];
                let sx = (x * t.x[0] + y * t.y[0]) as i64;
                let sy = (x * t.x[1] + y * t.y[1]) as i64;
                if !(0..i64::from(props.size.0)).contains(&sx)
                    || !(0..i64::from(props.size.1)).contains(&sy)
                {
                    return Err(Error::Invalid("mask transform"));
                }
                let offset = (sy as usize * props.size.0 as usize + sx as usize) * step;
                pixel.copy_from_slice(&data[offset..offset + step]);
            }
            dst
        };
        Ok(MaskImage {
            width,
            height,
            bits,
            bytes,
        })
    }
}
