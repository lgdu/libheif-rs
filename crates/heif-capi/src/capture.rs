// SPDX-License-Identifier: LGPL-3.0-or-later
//! Explicit transfer of calibration through a decoded C image.
use crate::{Error, Failure, context::Handle, image::Image};
use heif_core::{AnnotationWriter, CameraCalibration, ImageIndex, ItemError};

type Properties = Vec<([u8; 4], Vec<u8>)>;

#[derive(Clone)]
pub(crate) struct Camera {
    calibration: Result<CameraCalibration, ItemError>,
    size: (u32, u32),
}

pub(crate) fn attach(
    h: &Handle,
    img: &mut Image,
    ignore_transformations: bool,
) -> Result<(), Error> {
    // No borrowed pointers into the source context escape this call.
    let props = crate::metadata::properties(h.bytes(), h.info.id);
    if h.info.coded && !h.info.unci && !h.info.mask {
        img.attach_compressed_sensors(&props, ignore_transformations);
    }
    let mut calibration = CameraCalibration::from_properties(&props);
    if calibration.as_ref().is_ok_and(|c| c.is_empty()) {
        return Ok(());
    }
    // A rotated projection may no longer fit a five-coefficient cmin.
    // Preserve pixel-only decoding, but make an explicit copy fail rather
    // than silently applying the old calibration to a new raster.
    if !ignore_transformations
        && props
            .iter()
            .any(|p| matches!(&p.kind, b"clap" | b"irot" | b"imir"))
    {
        calibration = Err(ItemError::Unsupported("transformed calibration"));
    }
    img.camera = Some(Camera {
        calibration,
        size: (h.info.ispe_width, h.info.ispe_height),
    });
    Ok(())
}

fn checked(img: &Image) -> Result<Option<&CameraCalibration>, Error> {
    let Some(camera) = &img.camera else {
        return Ok(None);
    };
    if camera.size != (img.width, img.height) {
        return Err(crate::UNSUPPORTED);
    }
    Ok(Some(
        camera.calibration.as_ref().map_err(|e| Failure::from(*e))?,
    ))
}
pub(crate) fn properties(img: &Image) -> Result<Properties, Error> {
    Ok(checked(img)?.map_or_else(Vec::new, |c| c.properties().to_vec()))
}

pub(crate) fn unci(file: Vec<u8>, img: &Image) -> Result<Vec<u8>, Error> {
    let Some(calibration) = checked(img)? else {
        return Ok(file);
    };
    let id = ImageIndex::parse(&file)
        .map_err(Failure::from)?
        .primary_id();
    let mut edit = AnnotationWriter::new(&file).map_err(Failure::from)?;
    edit.set_camera_calibration(id, calibration)
        .map_err(Failure::from)?;
    Ok(edit.write().map_err(Failure::from)?)
}

impl Camera {
    pub(crate) fn invalidate(&mut self) {
        self.calibration = Err(ItemError::Unsupported("transformed calibration"));
    }
}
