// SPDX-License-Identifier: LGPL-3.0-or-later
use super::{
    Error, ImageIndex, MAX_ITEM_BYTES, MaskImage, Point, Reader, Result, Size, item_data, pixels,
};
use crate::item::{
    Orientation,
    grid::{GridProperties, camera_crop, region_crop},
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
    pub(crate) fn camera_operations(
        size: Size,
        operations: &[crate::GridTransform],
    ) -> Result<Self> {
        use crate::GridTransform::*;
        let mut props = Properties {
            size,
            ..Default::default()
        };
        let mut rect = None;
        let (mut w, mut h) = size;
        if operations.len() > 3 || w == 0 || h == 0 {
            return Err(Error::Invalid("camera geometry"));
        }
        for op in operations {
            let orientation = match *op {
                Rotate(n @ 0..=3) => {
                    if n % 2 == 1 {
                        (w, h) = (h, w);
                    }
                    Orientation::Rotate(n)
                }
                Mirror(n @ 0..=1) => Orientation::Mirror(n),
                Crop { .. } | CleanAperture(_) if rect.is_none() => {
                    let (x, y, cw, ch) = match *op {
                        Crop {
                            left,
                            top,
                            width,
                            height,
                        } => (left, top, width, height),
                        CleanAperture(data) => crate::grid_crop(w, h, &data)?,
                        _ => unreachable!(),
                    };
                    if cw == 0 || ch == 0 || cw > w || ch > h || x > w - cw || y > h - ch {
                        return Err(Error::Invalid("camera crop"));
                    }
                    rect = Some((i64::from(x), i64::from(y), cw, ch));
                    props.ops.crop_index = props.ops.orientation.len();
                    (w, h) = (cw, ch);
                    continue;
                }
                _ => return Err(Error::Invalid("camera transform")),
            };
            if props
                .ops
                .orientation
                .iter()
                .any(|old| std::mem::discriminant(old) == std::mem::discriminant(&orientation))
            {
                return Err(Error::Invalid("duplicate orientation"));
            }
            props.ops.orientation.push(orientation);
        }
        props.transform_rect(size, false, rect)
    }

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
        self.transform_rect(reference, legacy, None)
    }

    fn transform_rect(
        &self,
        reference: Size,
        legacy: bool,
        rect: Option<(i64, i64, u32, u32)>,
    ) -> Result<RegionTransform> {
        if reference.0 == 0 || reference.1 == 0 {
            return Err(Error::Invalid("region reference size"));
        }
        let (mut w, mut h) = self.size;
        let mut x = [f64::from(w) / f64::from(reference.0), 0., 0.];
        let mut y = [0., f64::from(h) / f64::from(reference.1), 0.];
        let flip = |v: [f64; 3], n: u32| [-v[0], -v[1], f64::from(n - 1) - v[2]];
        for i in 0..=self.ops.orientation.len() {
            if i == self.ops.crop_index && (self.crop.is_some() || rect.is_some()) {
                let (left, top, cw, ch) = match rect {
                    Some(r) => r,
                    None => region_crop(w, h, self.crop.unwrap(), !legacy)?,
                };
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

    /// Resolve integral display coordinates with the actual clipped aperture.
    pub fn raster_transform(&self, id: u32) -> Result<crate::uncompressed::RasterTransform> {
        let p = self.region_properties(id)?;
        crate::uncompressed::RasterTransform::from_region(p.size, p.transform(p.size, false)?)
    }

    /// Use only this item's own cmin, ispe and ordered clap/irot/imir properties.
    pub fn camera_projection(&self, id: u32) -> Result<Option<crate::CameraProjection>> {
        let Some(cam) = self.camera_intrinsics(id)? else {
            return Ok(None);
        };
        let p = self.region_properties(id)?;
        cam.projected(p.size, p.transform(p.size, false)?).map(Some)
    }

    /// Return [fx, fy, cx, cy, skew] in the five-parameter convention of
    /// libheif 1.23.7. A quarter-turn swaps the dimensions for subsequent
    /// operations but leaves the five values unchanged. For the full
    /// displayed 3×3 matrix use [Self::camera_projection].
    pub fn libheif_camera_intrinsics(&self, id: u32) -> Result<Option<[f64; 5]>> {
        let Some(cam) = self.camera_intrinsics(id)? else {
            return Ok(None);
        };
        let p = self.region_properties(id)?;
        let (mut w, mut h) = p.size;
        let [mut fx, mut skew, mut cx, _, mut fy, mut cy, ..] = cam.pixel_matrix(w, h)?;
        for i in 0..=p.ops.orientation.len() {
            if i == p.ops.crop_index {
                if let Some(clap) = p.crop {
                    let (left, top, cw, ch) = camera_crop(clap)?;
                    (w, h) = (cw, ch);
                    cx -= left;
                    cy -= top;
                }
            }
            match p.ops.orientation.get(i) {
                Some(Orientation::Rotate(1 | 3)) => std::mem::swap(&mut w, &mut h),
                Some(Orientation::Mirror(1)) => {
                    fx = -fx;
                    skew = -skew;
                    cx = f64::from(w - 1) - cx;
                }
                Some(Orientation::Mirror(0)) => {
                    fy = -fy;
                    cy = f64::from(h - 1) - cy;
                }
                _ => {}
            }
        }
        Ok(Some([fx, fy, cx, cy, skew]))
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
        // RegionCoordinateTransform::create starts with an identity map
        // when the target ID does not exist or has no spatial extents.
        let props = match self.region_properties(image_id) {
            Err(Error::Missing("region target" | "region target dimensions")) => Properties {
                size: reference_size,
                ..Default::default()
            },
            other => other?,
        };
        props.transform(reference_size, true)
    }

    /// Stored dimensions, displayed dimensions and mask depth without allocating pixels.
    pub fn mask_geometry(&self, id: u32) -> Result<(Size, Size, u8)> {
        if !self.item(id).is_some_and(|i| &i.kind == b"mski") {
            return Err(Error::Unsupported("mask image codec"));
        }
        let props = self.region_properties(id)?;
        let bits = props.mask_depth.ok_or(Error::Missing("mskC"))?;
        if !matches!(bits, 8 | 16) {
            return Err(Error::Unsupported("mski depth"));
        }
        pixels(props.size)?;
        Ok((props.size, props.transform(props.size, false)?.size, bits))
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
