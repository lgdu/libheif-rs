// SPDX-License-Identifier: LGPL-3.0-or-later
//! Lossless transport of camera calibration between still image items.
use crate::{
    BoxView, CameraExtrinsics, CameraIntrinsics, ImageIndex, ItemError as Error, boxes::Result,
    depth::calibration_payload,
};

pub(crate) fn camera_property(p: BoxView<'_>) -> bool {
    [*b"cmin", *b"cmex"]
        .into_iter()
        .any(|kind| calibration_payload(p, kind).is_some())
}

/// An owned pair of optional camera properties. Native FourCC and legacy
/// UUID forms retain the exact fixed-point representation, flags and order.
/// This does not copy the pixels or change the calibration coordinate system.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CameraCalibration {
    wire: Vec<([u8; 4], Vec<u8>)>,
}

impl CameraCalibration {
    /// Author new calibration using the encoders' default precision.
    /// For existing calibration prefer [ImageIndex::camera_calibration].
    pub fn new(
        intrinsic: Option<&CameraIntrinsics>,
        extrinsic: Option<&CameraExtrinsics>,
    ) -> Result<Self> {
        let mut wire = Vec::new();
        if let Some(i) = intrinsic {
            wire.push((*b"cmin", i.to_cmin()?));
        }
        if let Some(e) = extrinsic {
            wire.push((*b"cmex", e.to_cmex()?));
        }
        Ok(Self { wire })
    }

    /// Read the calibration in an item's associated properties. Ignore
    /// unrelated properties. Duplicate native/UUID aliases are ambiguous.
    pub fn from_properties(props: &[BoxView<'_>]) -> Result<Self> {
        let mut intrinsic = false;
        let mut extrinsic = false;
        let mut wire = Vec::new();
        for &p in props {
            if let Some(bytes) = calibration_payload(p, *b"cmin") {
                if intrinsic {
                    return Err(Error::Invalid("duplicate camera intrinsics"));
                }
                CameraIntrinsics::from_cmin(bytes)?;
                intrinsic = true;
            } else if let Some(bytes) = calibration_payload(p, *b"cmex") {
                if extrinsic {
                    return Err(Error::Invalid("duplicate camera extrinsics"));
                }
                CameraExtrinsics::from_cmex(bytes)?;
                extrinsic = true;
            } else {
                continue;
            }
            wire.push((p.kind, p.payload.to_vec()));
        }
        Ok(Self { wire })
    }

    pub fn is_empty(&self) -> bool {
        self.wire.is_empty()
    }

    /// Associated property payloads, including the user type for UUID boxes.
    pub fn properties(&self) -> &[([u8; 4], Vec<u8>)] {
        &self.wire
    }
}

impl ImageIndex<'_> {
    /// Copy this item's own camera parameters without converting them through
    /// presentation coordinates. No parameters returns an empty calibration.
    pub fn camera_calibration(&self, id: u32) -> Result<CameraCalibration> {
        self.item(id)
            .filter(|it| it.is_image)
            .ok_or(Error::Missing("image"))?;
        CameraCalibration::from_properties(&self.associated_properties(id)?)
    }
}
