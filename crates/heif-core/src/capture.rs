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

impl CameraCalibration {
    /// Re-express this calibration for a baked crop or orientation. Keep the
    /// extrinsics and native/UUID aliases intact. Never round a parameter or
    /// silently discard the lower-left entry of a rotated projection.
    pub fn transformed(&self, t: crate::uncompressed::RasterTransform) -> Result<Self> {
        self.rebased(t, t.display_size(), false)
    }

    /// Bake a 90°/270° crop and rotation into both camera axes and the
    /// displayed raster. This explicitly changes the camera coordinate
    /// system. For lossless transport keep the orientation property and
    /// original calibration instead.
    ///
    /// Requires zero skew, positive focal lengths, an explicit orientation
    /// and an exactly encodable new intrinsic matrix. Camera centre, world
    /// frame and native/UUID forms are preserved. The new pose is written
    /// at Q30 precision. Reject reflections and any pose for which a
    /// rotation-matrix coefficient would change by more than 2e-8.
    pub fn with_rotated_axes(&self, t: crate::uncompressed::RasterTransform) -> Result<Self> {
        if !t.swaps_axes() || t.x[1] != -t.y[0] {
            return Err(Error::Unsupported("camera axes require a quarter-turn"));
        }
        self.rebased(t, t.display_size(), true)
    }

    /// Adjust normalization when the encoder appends columns or rows on the
    /// right or bottom. The visible pixel centres stay in the same positions.
    pub fn padded(&self, source: (u32, u32), stored: (u32, u32)) -> Result<Self> {
        if source.0 > stored.0 || source.1 > stored.1 {
            return Err(Error::Invalid("calibration padding"));
        }
        self.rebased(
            crate::uncompressed::RasterTransform::new(source, &[])?,
            stored,
            false,
        )
    }

    fn rebased(
        &self,
        t: crate::uncompressed::RasterTransform,
        size: (u32, u32),
        rotate: bool,
    ) -> Result<Self> {
        let mut result = self.clone();
        let (mut intrinsic, mut extrinsic) = (false, false);
        if !t.is_identity() || size != t.source_size() {
            for (kind, payload) in &mut result.wire {
                let property = BoxView {
                    kind: *kind,
                    payload,
                    payload_offset: 0,
                };
                if let Some(data) = calibration_payload(property, *b"cmin") {
                    let encoded = rebase_cmin(data, t, size, rotate)?;
                    payload.truncate(payload.len() - data.len());
                    payload.extend(encoded);
                    intrinsic = true;
                } else if let Some(data) =
                    calibration_payload(property, *b"cmex").filter(|_| rotate)
                {
                    let encoded = rotate_cmex(data, t.x[1] as f64)?;
                    payload.truncate(payload.len() - data.len());
                    payload.extend(encoded);
                    extrinsic = true;
                }
            }
        }
        if rotate && !(intrinsic && extrinsic) {
            return Err(Error::Unsupported("incomplete camera calibration"));
        }
        Ok(result)
    }
}

// Evaluate A*K with integer arithmetic in units of 2^-31 pixels. Even a
// 32-bit raster times the largest signed coefficient fits in 95 bits.
// Starting from decoded f64 is exact: each field was i32 / 2^shift.
fn rebase_cmin(
    data: &[u8],
    t: crate::uncompressed::RasterTransform,
    (dw, dh): (u32, u32),
    rotate: bool,
) -> Result<Vec<u8>> {
    const UNSUPPORTED: Error = Error::Unsupported("unrepresentable display calibration");
    const ONE: i128 = 1 << 31;
    let (k, shift, skew_shift) = CameraIntrinsics::from_cmin_with_shifts(data)?;
    let (w, h) = t.source_size();
    let q = |v: f64| (v * ONE as f64) as i128;
    let fx = q(k.focal_length_x) * i128::from(w);
    let fy = k.focal_length_y.map_or(fx, |fy| q(fy) * i128::from(h));
    let cx = q(k.principal_point_x) * i128::from(w);
    let cy = q(k.principal_point_y) * i128::from(h);
    let skew = q(k.skew);
    let [a, b, x] = t.x.map(i128::from);
    let [c, d, y] = t.y.map(i128::from);
    let (new_fx, new_fy, new_skew) = if rotate {
        if skew != 0 || fx <= 0 || fy <= 0 {
            return Err(UNSUPPORTED);
        }
        // B K B^T exchanges fx and fy for a proper quarter-turn B.
        (fy, fx, 0)
    } else {
        if c * fx != 0 {
            return Err(UNSUPPORTED);
        }
        (a * fx, c * skew + d * fy, a * skew + b * fy)
    };
    let full = new_fx != new_fy || new_skew != 0;
    let normalized = |v: i128, n: u32| {
        if v % i128::from(n) != 0 {
            return Err(UNSUPPORTED);
        }
        Ok(v / i128::from(n))
    };
    let values = [
        normalized(new_fx, dw)?,
        normalized(a * cx + b * cy + x * ONE, dw)?,
        normalized(c * cx + d * cy + y * ONE, dh)?,
        if full { normalized(new_fy, dh)? } else { 0 },
    ];
    let precision = |values: &[i128], preferred| {
        std::iter::once(preferred)
            .chain((0..=31u8).rev())
            .find(|bits| {
                let scale = ONE >> bits;
                values
                    .iter()
                    .all(|v| v % scale == 0 && i32::try_from(v / scale).is_ok())
            })
            .ok_or(UNSUPPORTED)
    };
    let bits = precision(&values, shift)?;
    let skew_bits = precision(&[new_skew], skew_shift)?;
    // Only values proven representable in the wire format reach this point.
    let [fx, cx, cy, fy] = values.map(|v| v as f64 / ONE as f64);
    CameraIntrinsics {
        focal_length_x: fx,
        principal_point_x: cx,
        principal_point_y: cy,
        focal_length_y: full.then_some(fy),
        skew: new_skew as f64 / ONE as f64,
    }
    .to_cmin_with_shifts(bits, skew_bits)
}

// For B = [[0,s],[-s,0]], a displayed ray is Bp. Preserve R p + C
// by right-multiplying the camera-to-world rotation by B^T. cmex
// stores only the vector part and requires a nonnegative scalar part.
fn rotate_cmex(data: &[u8], s: f64) -> Result<Vec<u8>> {
    let mut pose = CameraExtrinsics::from_cmex(data)?;
    let [x, y, z] = pose
        .quaternion_xyz
        .ok_or(Error::Unsupported("missing camera orientation"))?;
    let w = (1. - (x * x + y * y + z * z)).sqrt();
    let k = std::f64::consts::FRAC_1_SQRT_2 * if w - s * z < 0. { -1. } else { 1. };
    let r = pose.rotation_matrix()?;
    let q = [(x + s * y) * k, (y - s * x) * k, (z + s * w) * k];
    pose.large_orientation = true;
    pose.quaternion_xyz = Some(q);
    let err = Error::Unsupported("camera rotation precision");
    let encoded = pose.to_cmex().map_err(|_| err)?;
    let quantized = CameraExtrinsics::from_cmex(&encoded)?.rotation_matrix()?;
    for (a, b) in r.chunks_exact(3).zip(quantized.chunks_exact(3)) {
        for (expected, observed) in [s * a[1], -s * a[0], a[2]].into_iter().zip(b) {
            if (expected - observed).abs() > 2e-8 {
                return Err(err);
            }
        }
    }
    Ok(encoded)
}
