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
        img.attach_compressed_sensors(&props);
    }
    let calibration = CameraCalibration::from_properties(&props);
    if !calibration.as_ref().is_ok_and(|c| c.is_empty()) {
        img.camera = Some(Camera {
            calibration,
            size: (h.info.ispe_width, h.info.ispe_height),
        });
    }
    if !ignore_transformations
        && (img.camera.is_some()
            || props
                .iter()
                .any(|p| matches!(&p.kind, b"splz" | b"sbpm" | b"snuc")))
        && props
            .iter()
            .any(|p| matches!(&p.kind, b"clap" | b"irot" | b"imir"))
    {
        let t = ImageIndex::parse(h.bytes()).and_then(|i| i.raster_transform(h.info.id));
        match t {
            Ok(t) => img.transform_capture(t),
            Err(_) => img.invalidate_capture(),
        }
    }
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
pub(crate) fn properties(img: &Image, packet: &[u8]) -> Result<Properties, Error> {
    let Some(calibration) = checked(img)? else {
        return Ok(Vec::new());
    };
    let item = heif_core::PrimaryItem::parse(packet).map_err(Failure::from)?;
    let stored = (item.width, item.height);
    let visible = (img.width, img.height);
    if let Some(clap) = item.clean_aperture {
        let rect = heif_core::grid_crop(stored.0, stored.1, clap).map_err(Failure::from)?;
        if rect != (0, 0, visible.0, visible.1) {
            return Err(crate::UNSUPPORTED);
        }
    } else if stored != visible {
        return Err(crate::UNSUPPORTED);
    }
    let adjusted = calibration.padded(visible, stored).map_err(Failure::from)?;
    Ok(adjusted.properties().to_vec())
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
    pub(crate) fn transform(&mut self, t: heif_core::uncompressed::RasterTransform) {
        if self.size != t.source_size() {
            self.invalidate();
            return;
        }
        self.calibration = self
            .calibration
            .as_ref()
            .map_err(|e| *e)
            .and_then(|c| c.transformed(t));
        self.size = t.display_size();
    }

    pub(crate) fn invalidate(&mut self) {
        self.calibration = Err(ItemError::Unsupported("transformed calibration"));
    }
}
