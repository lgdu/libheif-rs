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
    unknown_essential: bool,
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

enum Alignment {
    Origin,
    Center,
    Libheif,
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
        props.transform_rect(size, Alignment::Origin, rect)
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
        self.transform_rect(
            reference,
            if legacy {
                Alignment::Libheif
            } else {
                Alignment::Origin
            },
            None,
        )
    }

    fn transform_rect(
        &self,
        reference: Size,
        alignment: Alignment,
        rect: Option<(i64, i64, u32, u32)>,
    ) -> Result<RegionTransform> {
        if reference.0 == 0 || reference.1 == 0 {
            return Err(Error::Invalid("region reference size"));
        }
        let legacy = matches!(alignment, Alignment::Libheif);
        let (mut w, mut h) = self.size;
        let mut x = [f64::from(w) / f64::from(reference.0), 0., 0.];
        let mut y = [0., f64::from(h) / f64::from(reference.1), 0.];
        if matches!(alignment, Alignment::Center) {
            // Offset in sensor coordinates. A later reflection must reverse
            // the offset too, and a quarter turn swaps the two scale factors.
            x[2] = (x[0] - 1.) * 0.5;
            y[2] = (y[1] - 1.) * 0.5;
        }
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
        self.read_geometry(id, false)
    }

    /// Read only the spatial description. The C directory can expose an
    /// item before validating its transform chain or reading its inputs.
    #[doc(hidden)]
    pub fn directory_geometry(&self, id: u32) -> Result<(Size, Size, Option<u8>)> {
        let props = self.read_geometry(id, true)?;
        Ok((
            props.size,
            props.transform(props.size, false)?.size,
            props.mask_depth,
        ))
    }

    fn read_geometry(&self, id: u32, directory: bool) -> Result<Properties<'a>> {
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
            a.visit(
                |p, essential| {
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
                        b"auxC"
                            if image.is_auxiliary && matches!(&image.kind, b"grid" | b"mski") => {}
                        _ if essential && &image.kind == b"mski" => {
                            return Err(Error::Unsupported("essential mask property"));
                        }
                        _ if essential => props.unknown_essential = true,
                        _ => (),
                    }
                    Ok(())
                },
                directory,
            )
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

    /// Treat integer reference coordinates as sample centres when mapping
    /// a second raster (e.g. a sensor mask) to the displayed image.
    /// Each axis maps as `(position + 0.5) * stored / reference - 0.5`
    /// before any cropping or reorientation. Equal-size grids coincide
    /// with [Self::region_transform]. Ordinary region coordinates keep
    /// their existing origin-aligned scaling.
    pub fn region_pixel_center_transform(
        &self,
        image_id: u32,
        reference_size: Size,
    ) -> Result<RegionTransform> {
        self.region_properties(image_id)?
            .transform_rect(reference_size, Alignment::Center, None)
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

    /// Probe the first declared input without loading pixels. This only
    /// selects a decoder. Every input is independently checked at decode.
    pub fn uses_mask_codec(&self, mut id: u32) -> bool {
        for _ in 0..crate::item::MAX_DERIVED_DEPTH {
            match self.item(id).map(|item| item.kind).as_ref() {
                Some(b"mski") => return true,
                Some(b"grid" | b"iden") => {
                    let Some(edge) = self
                        .references()
                        .find(|e| e.from == id && &e.kind == b"dimg")
                    else {
                        return false;
                    };
                    id = edge.to;
                }
                _ => return false,
            }
        }
        false
    }

    /// Stored dimensions, displayed dimensions and inherited mask depth.
    /// Bound the expanded tree, including duplicate inputs. A grid tile is
    /// never allowed to pull the same master back in as its alpha plane.
    pub fn mask_geometry(&self, id: u32) -> Result<(Size, Size, u8)> {
        let mut left = crate::item::MAX_ITEMS;
        self.mask_layout(id, &mut Vec::new(), &mut left)
    }

    fn mask_layout(
        &self,
        id: u32,
        path: &mut Vec<u32>,
        left: &mut usize,
    ) -> Result<(Size, Size, u8)> {
        if path.contains(&id) {
            return Err(Error::Invalid("mask cycle"));
        }
        if path.len() >= crate::item::MAX_DERIVED_DEPTH || *left == 0 {
            return Err(Error::Limit);
        }
        *left -= 1;
        let item = self.item(id).ok_or(Error::Missing("mask input"))?;
        // Never resolve a nested auxiliary as an independent mask. Check
        // the link before interpreting essential properties on its leaf.
        if item.is_auxiliary && self.auxiliary_images(id).next().is_some() {
            return Err(Error::Invalid("nested mask auxiliary"));
        }
        let props = self.region_properties(id)?;
        if props.unknown_essential {
            return Err(Error::Unsupported("essential mask property"));
        }
        pixels(props.size)?;
        let display = props.transform(props.size, false)?.size;
        path.push(id);
        for aux in self.auxiliary_images(id) {
            if path.contains(&aux)
                || self.auxiliary_images(aux).any(|a| path.contains(&a))
                || self.derived_inputs(aux)?.any(|i| path.contains(&i))
            {
                return Err(Error::Invalid("mask auxiliary cycle"));
            }
            if path.len() > 1 {
                return Err(Error::Unsupported("mask tile auxiliary"));
            }
        }
        let mut inputs = self.derived_inputs(id)?;
        let bits = match &item.kind {
            b"mski" => {
                if inputs.next().is_some() {
                    return Err(Error::Invalid("coded mask inputs"));
                }
                let bits = props.mask_depth.ok_or(Error::Missing("mskC"))?;
                if !matches!(bits, 8 | 16) {
                    return Err(Error::Unsupported("mski depth"));
                }
                bits
            }
            b"grid" | b"iden" => {
                if props.mask_depth.is_some() {
                    return Err(Error::Invalid("derived mskC"));
                }
                let first = inputs.next().ok_or(Error::Missing("mask input"))?;
                let (_, _, bits) = self.mask_layout(first, path, left)?;
                for child in inputs {
                    if &item.kind == b"iden" || self.mask_layout(child, path, left)?.2 != bits {
                        return Err(Error::Invalid("mask input format"));
                    }
                }
                bits
            }
            _ => return Err(Error::Unsupported("mask image codec")),
        };
        path.pop();
        Ok((props.size, display, bits))
    }

    /// Decode a mask, identity or grid in its own display orientation.
    pub fn mask_image(&self, id: u32) -> Result<MaskImage> {
        self.mask_plane(id, false)
    }

    /// Skip only the selected item's presentation transforms. Each input
    /// retains its own crop and orientation in the parent's stored raster.
    pub fn mask_plane(&self, id: u32, ignore_transformations: bool) -> Result<MaskImage> {
        self.validate_miaf_derivations(id)?;
        let bits = self.mask_geometry(id)?.2;
        let mut budget = MAX_ITEM_BYTES;
        self.render_mask(id, bits, ignore_transformations, &mut budget)
    }

    // The complete graph (including repetitions, depth and formats) was
    // bounded by mask_geometry on this immutable index before rendering.
    fn render_mask(
        &self,
        id: u32,
        bits: u8,
        ignore: bool,
        budget: &mut usize,
    ) -> Result<MaskImage> {
        let props = self.region_properties(id)?;
        let step = usize::from(bits / 8);
        let n = pixels(props.size)? * step;
        let item = self.item(id).ok_or(Error::Missing("mask item"))?;
        let mut inputs = self.derived_inputs(id)?;
        let data = match &item.kind {
            b"mski" => {
                *budget = budget.checked_sub(n).ok_or(Error::Limit)?;
                let data = item_data(self.file, self.meta, id as usize, n)?;
                if data.len() != n {
                    return Err(Error::Truncated);
                }
                data
            }
            b"iden" => {
                match self.raw_item_data(id, 1) {
                    Ok(v) if v.is_empty() => (),
                    Err(Error::Missing("primary item data")) => (),
                    Err(e) => return Err(e),
                    _ => return Err(Error::Invalid("identity payload")),
                }
                let input = self.render_mask(
                    inputs.next().ok_or(Error::Missing("identity input"))?,
                    bits,
                    false,
                    budget,
                )?;
                if (input.width, input.height) != props.size {
                    return Err(Error::Invalid("identity mask dimensions"));
                }
                std::borrow::Cow::Owned(input.bytes)
            }
            b"grid" => {
                let mut descriptor = crate::item::PrimaryItem::empty(id, item.kind);
                descriptor.data = item_data(self.file, self.meta, id as usize, 12)?;
                (descriptor.width, descriptor.height) = props.size;
                let (rows, cols) = crate::item::grid::dimensions(&descriptor)?;
                *budget = budget.checked_sub(n).ok_or(Error::Limit)?;
                let (w, h) = props.size;
                let mut canvas = Vec::new();
                let mut tile_size = None;
                for row in 0..rows {
                    for col in 0..cols {
                        let child = inputs.next().ok_or(Error::Missing("grid tile"))?;
                        let tile = self.render_mask(child, bits, false, budget)?;
                        let (tw, th) = (tile.width, tile.height);
                        if let Some(size) = tile_size {
                            if size != (tw, th) {
                                return Err(Error::Invalid("inconsistent mask tiles"));
                            }
                        } else {
                            if w.div_ceil(tw) != cols || h.div_ceil(th) != rows {
                                return Err(Error::Invalid("mask grid coverage"));
                            }
                            canvas.try_reserve_exact(n).map_err(|_| Error::Limit)?;
                            canvas.resize(n, 0);
                            tile_size = Some((tw, th));
                        }
                        let (x, y) = (col * tw, row * th);
                        let bytes = (w - x).min(tw) as usize * step;
                        for j in 0..(h - y).min(th) {
                            let src = (j * tw) as usize * step;
                            let dst = ((y + j) * w + x) as usize * step;
                            canvas[dst..dst + bytes].copy_from_slice(&tile.bytes[src..src + bytes]);
                        }
                    }
                }
                if inputs.next().is_some() {
                    return Err(Error::Invalid("mask grid tile count"));
                }
                std::borrow::Cow::Owned(canvas)
            }
            _ => return Err(Error::Unsupported("mask image codec")),
        };
        if ignore || props.crop.is_none() && props.ops.orientation.is_empty() {
            return Ok(MaskImage {
                width: props.size.0,
                height: props.size.1,
                bits,
                bytes: data.into_owned(),
            });
        }
        let t = props.transform(props.size, false)?;
        let (width, height) = t.size;
        let bytes = {
            // A unit-scale signed permutation has an inverse equal to its
            // transpose. Only visit output pixels inside the aperture.
            let len = pixels(t.size)? * step;
            *budget = budget.checked_sub(len).ok_or(Error::Limit)?;
            let mut dst = vec![0; len];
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
