// SPDX-License-Identifier: LGPL-3.0-or-later
//! Attach ordered properties to one coded primary and its optional alpha.
use super::super::{GridTransform, dimensions, grid::Chain};
use super::{Entry, Image, ImageCollection, Invalid, Limit, Properties, Result, Role, Source};
use crate::item::MAX_DERIVED_PIXELS;

/// Attach ordered transformations to a canonical [`crate::SingleImage`]
/// file, optionally adding a monochrome alpha file of the same codec and
/// geometry. The colour and alpha bit depths can differ. Both packets are
/// copied without changing their samples. Set `premultiplied` only when
/// the colour samples already include coverage.
///
/// Operations refer to the visible image after removing encoder padding.
/// At most one aperture, one rotation and one mirror can be requested.
/// An existing padding aperture and an explicit crop are combined into
/// one `clap`, using the effective pixel rectangle for a fractional crop.
/// The result is limited to 256 MiB and 142,606,336 coded pixels per item.
///
/// For an Exif orientation, pass [`GridTransform::from_exif_orientation`].
/// The output carries HEIF properties, without creating an Exif item.
pub fn mux_image_with_transforms(
    color_file: &[u8],
    alpha_file: Option<&[u8]>,
    premultiplied: bool,
    transforms: &[GridTransform],
) -> Result<Vec<u8>> {
    mux(
        color_file,
        alpha_file,
        premultiplied,
        transforms,
        None,
        None,
    )
}

/// Copy a single compressed image with camera properties in its original
/// coded coordinates, followed by ordered transformations. Any existing
/// padding aperture is combined with the requested visible crop.
pub fn mux_calibrated_image(
    file: &[u8],
    camera: &crate::CameraIntrinsics,
    pose: Option<&crate::CameraExtrinsics>,
    transforms: &[GridTransform],
) -> Result<Vec<u8>> {
    mux(
        file,
        None,
        false,
        transforms,
        Some(&camera.to_cmin()?),
        pose.map(crate::CameraExtrinsics::to_cmex)
            .transpose()?
            .as_deref(),
    )
}

fn mux<'a>(
    color_file: &'a [u8],
    alpha_file: Option<&'a [u8]>,
    premultiplied: bool,
    transforms: &[GridTransform],
    camera: Option<&'a [u8]>,
    pose: Option<&'a [u8]>,
) -> Result<Vec<u8>> {
    let color = Source::parse_for(color_file, true)?;
    let kind = color.kind;
    let av1 = kind == *b"av01";
    let coded = dimensions(color.fields.ispe, None)?;
    if u64::from(coded.0) * u64::from(coded.1) > MAX_DERIVED_PIXELS {
        return Err(Limit);
    }
    let color = Entry::from(color);
    let alpha = if let Some(file) = alpha_file {
        let source = Source::parse(file)?;
        if source.kind != kind {
            return Err(Invalid("image pair codec"));
        }
        let mut mask = Entry::from(source);
        mask.role = Role::Alpha(1, premultiplied);
        ImageCollection::check_layout(mask.role, &mask, &color)?;
        Some(mask)
    } else {
        if premultiplied {
            return Err(Invalid("premultiplication without alpha"));
        }
        None
    };
    let chain = Chain::single(transforms, color.layout.visible, coded, color.layout.chroma)?;
    let crop = transforms.iter().any(|op| {
        matches!(
            op,
            GridTransform::Crop { .. } | GridTransform::CleanAperture(_)
        )
    });
    // Preserve the source brands for canonical Exif sequences. Do not
    // claim MIAF compatibility for arbitrary order or aperture changes.
    let ftyp = if crop
        || matches!(
            transforms,
            [GridTransform::Mirror(_), GridTransform::Rotate(_)]
        ) {
        color
            .layout
            .ftyp
            .strip_suffix(b"miaf")
            .unwrap_or(color.layout.ftyp)
    } else {
        color.layout.ftyp
    };
    let mut properties = Properties::default();
    // At most six descriptive properties and three transformations.
    let mut add = |entry| -> Result<Image<'_, 10>> {
        let mut entry: Entry<'_> = entry;
        if crop {
            entry.fields.clap = None;
        }
        let mut image = properties.add_calibrated::<10>(&entry, av1, None, camera, pose)?;
        for id in chain
            .ids(&mut properties)?
            .into_iter()
            .filter(|&id| id != 0)
        {
            let n = image.associations[0] + 1;
            image.associations[usize::from(n)] = super::super::expand_association(id);
            image.associations[0] = n;
        }
        Ok(image)
    };
    let primary = add(color)?;
    if let Some(mask) = alpha {
        let mask = add(mask)?;
        let refs = [(*b"auxl", 2, 1), (*b"prem", 1, 2)];
        properties.finish(
            ftyp,
            &kind,
            1,
            &refs[..1 + usize::from(premultiplied)],
            &[primary, mask],
        )
    } else {
        properties.finish(ftyp, &kind, 1, &[], &[primary])
    }
}
