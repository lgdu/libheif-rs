// SPDX-License-Identifier: LGPL-3.0-or-later
//! Depth representation SEI and camera intrinsics. Distances retain the
//! caller's units. Encoded depth has no implicit scale in metres.
use crate::{
    ItemError as Error,
    boxes::{Reader, Result},
};

/// Older stereo files store the same full boxes under the two UUIDs
/// recognized by libheif 1.23.7. Match the entire user type, and retain
/// the original box for raw property enumeration and unedited round trips.
pub(crate) fn calibration_payload(property: crate::BoxView<'_>, kind: [u8; 4]) -> Option<&[u8]> {
    if property.kind == kind {
        return Some(property.payload);
    }
    if &property.kind != b"uuid" {
        return None;
    }
    let user_type = match &kind {
        b"cmin" => 0x22cc04c7_d6d9_4e07_9d90_4eb6ecbaf3a3_u128,
        b"cmex" => 0x4363e914_5b7d_4aab_97ae_bea69803b434_u128,
        _ => return None,
    };
    property.payload.strip_prefix(&user_type.to_be_bytes())
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u8)]
pub enum DepthType {
    UniformInverseZ = 0,
    UniformDisparity = 1,
    UniformZ = 2,
    NonuniformDisparity = 3,
}

/// Optional fields are independent flags in H.265 depth_representation_info.
/// A missing endpoint is not a zero distance.
#[derive(Clone, Debug, PartialEq)]
pub struct DepthRepresentation {
    pub kind: DepthType,
    pub z_near: Option<f64>,
    pub z_far: Option<f64>,
    pub d_min: Option<f64>,
    pub d_max: Option<f64>,
    pub disparity_reference_view: Option<u32>,
    pub nonlinear_model: Vec<u32>,
}

/// Parameters for a rectified stereo pair. Disparity and focal length
/// are in pixels, the output Z uses the same unit as the baseline.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StereoCalibration {
    pub focal_length: f64,
    pub baseline: f64,
    pub disparity_at_infinity: f64,
}

/// Parameters of a static calibration or a single timed update.
#[derive(Clone, Debug, PartialEq)]
pub struct DepthCalibration {
    pub representation: DepthRepresentation,
    pub intrinsics: Option<CameraIntrinsics>,
}

/// `cmin` in the original item coordinate system. Horizontal coordinates
/// are relative to width, vertical coordinates to height. An absent fy
/// denotes equal focal lengths in pixels and zero skew. The file stores
/// signed parameters. Zero focal lengths can be preserved as metadata,
/// but such a singular matrix cannot be used for back-projection.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CameraIntrinsics {
    pub focal_length_x: f64,
    pub focal_length_y: Option<f64>,
    pub principal_point_x: f64,
    pub principal_point_y: f64,
    pub skew: f64,
}

impl CameraIntrinsics {
    fn check(&self) -> Result<()> {
        if !self.focal_length_x.is_finite()
            || self.focal_length_y.is_some_and(|f| !f.is_finite())
            || !self.principal_point_x.is_finite()
            || !self.principal_point_y.is_finite()
            || !self.skew.is_finite()
            || (self.focal_length_y.is_none() && self.skew != 0.)
        {
            return Err(Error::Invalid("camera intrinsics"));
        }
        Ok(())
    }

    /// Row-major 3×3 projection matrix before aperture and orientation.
    pub fn pixel_matrix(&self, width: u32, height: u32) -> Result<[f64; 9]> {
        self.check()?;
        let (w, h) = (f64::from(width), f64::from(height));
        let fx = self.focal_length_x * w;
        let fy = self.focal_length_y.map_or(fx, |y| y * h);
        let k = [
            fx,
            self.skew,
            self.principal_point_x * w,
            0.,
            fy,
            self.principal_point_y * h,
            0.,
            0.,
            1.,
        ];
        if width == 0 || height == 0 || !k.iter().all(|v| v.is_finite()) {
            return Err(Error::Invalid("camera matrix dimensions"));
        }
        Ok(k)
    }

    /// Convert an axial Z to the straight-line camera distance for a pixel.
    pub fn range(&self, size: (u32, u32), xy: (f64, f64), z: f64) -> Result<f64> {
        let k = self.pixel_matrix(size.0, size.1)?;
        if k[0] == 0. || k[4] == 0. {
            return Err(Error::Invalid("singular camera intrinsics"));
        }
        let y = (xy.1 - k[5]) / k[4];
        let x = (xy.0 - k[2] - k[1] * y) / k[0];
        positive(z * x.hypot(y).hypot(1.))
    }

    /// Read the full box payload, excluding box length and FourCC.
    pub fn from_cmin(bytes: &[u8]) -> Result<Self> {
        Ok(Self::from_cmin_with_shifts(bytes)?.0)
    }

    /// Read the matrix and both fractional bit counts. Retain the skew
    /// shift even for an isotropic matrix where it has no numeric effect.
    /// [Self::to_cmin_with_shifts] can then reproduce the original payload.
    pub fn from_cmin_with_shifts(bytes: &[u8]) -> Result<(Self, u8, u8)> {
        let mut r = Reader(bytes);
        let flags = r.uint(4)?;
        if flags & !0x1f1f01 != 0 {
            return Err(Error::Unsupported("cmin version or flags"));
        }
        let full = flags & 1 != 0;
        let shift = ((flags >> 8) & 31) as u8;
        let skew_shift = ((flags >> 16) & 31) as u8;
        let mut fixed = |bits: u8| -> Result<f64> {
            Ok(f64::from(r.uint(4)? as i32) / f64::from(1u32 << bits))
        };
        let v = Self {
            focal_length_x: fixed(shift)?,
            principal_point_x: fixed(shift)?,
            principal_point_y: fixed(shift)?,
            focal_length_y: if full { Some(fixed(shift)?) } else { None },
            skew: if full { fixed(skew_shift)? } else { 0. },
        };
        r.end()?;
        Ok((v, shift, skew_shift))
    }

    /// Encode signed fixed point, choosing the finest common denominator.
    pub fn to_cmin(&self) -> Result<Vec<u8>> {
        self.check()?;
        let fields = [
            self.focal_length_x,
            self.principal_point_x,
            self.principal_point_y,
            self.focal_length_y.unwrap_or_default(),
        ];
        let shift = |values: &[f64]| {
            (0..=31u8)
                .rev()
                .find(|&e| values.iter().all(|&v| fixed_camera_field(v, e).is_ok()))
                .ok_or(Error::Limit)
        };
        let skew_shift = if self.focal_length_y.is_some() {
            shift(&[self.skew])?
        } else {
            0
        };
        self.to_cmin_with_shifts(shift(&fields)?, skew_shift)
    }

    /// Encode a v0 intrinsic matrix with caller-specified fractional bit
    /// counts (0 to 31). Round to nearest and reject overflow or rounding
    /// a nonzero focal length to zero.
    pub fn to_cmin_with_shifts(&self, shift: u8, skew_shift: u8) -> Result<Vec<u8>> {
        self.check()?;
        if shift > 31 || skew_shift > 31 {
            return Err(Error::Invalid("cmin fractional bits"));
        }
        let flags = (u32::from(shift) << 8)
            | (u32::from(skew_shift) << 16)
            | u32::from(self.focal_length_y.is_some());
        let mut data = Vec::with_capacity(if self.focal_length_y.is_some() {
            24
        } else {
            16
        });
        data.extend(flags.to_be_bytes());
        let focal = |v| {
            let n = fixed_camera_field(v, shift)?;
            if v != 0. && n == 0 {
                return Err(Error::Invalid("cmin focal length precision"));
            }
            Ok(n.to_be_bytes())
        };
        data.extend(focal(self.focal_length_x)?);
        data.extend(fixed_camera_field(self.principal_point_x, shift)?.to_be_bytes());
        data.extend(fixed_camera_field(self.principal_point_y, shift)?.to_be_bytes());
        if let Some(fy) = self.focal_length_y {
            data.extend(focal(fy)?);
            data.extend(fixed_camera_field(self.skew, skew_shift)?.to_be_bytes());
        }
        Ok(data)
    }
}

fn fixed_camera_field(value: f64, shift: u8) -> Result<i32> {
    let n = (value * f64::from(1u32 << shift)).round();
    if !(f64::from(i32::MIN)..=f64::from(i32::MAX)).contains(&n) {
        return Err(Error::Limit);
    }
    Ok(n as i32)
}

fn positive(x: f64) -> Result<f64> {
    if x.is_finite() && x > 0. {
        Ok(x)
    } else {
        Err(Error::Invalid("depth calibration"))
    }
}

impl DepthRepresentation {
    /// H.265 G-10, for a full-range nonuniform disparity sample. The signalled
    /// values are deviations, not ordinates. Compute a single LUT entry without
    /// allocating 2^bits entries. Validate the whole curve before returning.
    pub fn linear_disparity_code(&self, code: u16, bits: u8) -> Result<u16> {
        if !(1..=16).contains(&bits) || u32::from(code) >= 1u32 << bits {
            return Err(Error::Invalid("depth code"));
        }
        if self.kind == DepthType::UniformDisparity {
            return Ok(code);
        }
        if self.kind != DepthType::NonuniformDisparity {
            return Err(Error::Invalid("not disparity"));
        }
        let n = self.nonlinear_model.len();
        if !(1..=63).contains(&n) {
            return Err(Error::Invalid("disparity segment count"));
        }
        let max = (1i64 << bits) - 1;
        let x = i64::from(code);
        let (mut x1, mut y1) = (0, 0);
        let mut value = 0;
        for (i, dev) in self.nonlinear_model.iter().copied().chain([0]).enumerate() {
            let pos = max * (i + 1) as i64 / (n + 1) as i64;
            let (x2, y2) = (pos - i64::from(dev), pos + i64::from(dev));
            if dev > 65535 || x2 <= x1 {
                return Err(Error::Invalid("ambiguous disparity curve"));
            }
            if x1 <= x && x <= x2 {
                let span = x2 - x1;
                let num = (x2 - x) * y1 + (x - x1) * y2;
                value = ((num + span / 2) / span).clamp(0, max);
            }
            (x1, y1) = (x2, y2);
        }
        Ok(value as u16)
    }

    /// Use ITU-T H.265 (09/2023), Table G.3, including far-to-near
    /// uniform Z. [Self::distance] retains the original near-to-far convention.
    pub fn distance_h265(
        &self,
        code: u16,
        bits: u8,
        stereo: Option<StereoCalibration>,
    ) -> Result<f64> {
        let code = if self.kind == DepthType::UniformZ {
            if !(1..=16).contains(&bits) || u32::from(code) >= 1u32 << bits {
                return Err(Error::Invalid("depth code"));
            }
            ((1u32 << bits) - 1) as u16 - code
        } else {
            code
        };
        self.distance(code, bits, stereo)
    }

    /// Empty value of the selected representation type.
    pub fn new(kind: DepthType) -> Self {
        Self {
            kind,
            z_near: None,
            z_far: None,
            d_min: None,
            d_max: None,
            disparity_reference_view: None,
            nonlinear_model: Vec::new(),
        }
    }

    /// Full-range code to axial Z. Uniform Z increases near to far, inverse
    /// Z increases far to near. Both disparity types map from d_min to
    /// d_max and require rectified stereo calibration. Supply a normalized
    /// full-range code if the source uses another quantization convention.
    pub fn distance(&self, code: u16, bits: u8, stereo: Option<StereoCalibration>) -> Result<f64> {
        if !(1..=16).contains(&bits) || u32::from(code) >= (1u32 << bits) {
            return Err(Error::Invalid("depth code"));
        }
        let t = f64::from(code) / f64::from((1u32 << bits) - 1);
        let endpoints = |a: Option<f64>, b: Option<f64>| match (a, b) {
            (Some(a), Some(b)) if a.is_finite() && b.is_finite() && a < b => Ok((a, b)),
            (None, _) | (_, None) => Err(Error::Missing("depth endpoints")),
            _ => Err(Error::Invalid("depth endpoints")),
        };
        match self.kind {
            DepthType::UniformZ | DepthType::UniformInverseZ => {
                let (a, b) = endpoints(self.z_near, self.z_far)?;
                positive(a)?;
                if self.kind == DepthType::UniformZ {
                    positive((1. - t) * a + t * b)
                } else {
                    positive(((1. - t) / b + t / a).recip())
                }
            }
            DepthType::UniformDisparity | DepthType::NonuniformDisparity => {
                let t = f64::from(self.linear_disparity_code(code, bits)?)
                    / f64::from((1u32 << bits) - 1);
                let s = stereo.ok_or(Error::Missing("stereo calibration"))?;
                let (a, b) = endpoints(self.d_min, self.d_max)?;
                positive(
                    positive(s.focal_length)? * positive(s.baseline)?
                        / positive((1. - t) * a + t * b - s.disparity_at_infinity)?,
                )
            }
        }
    }
}

mod camera;
mod sei;
pub use camera::{CameraExtrinsics, CameraProjection};

/// Project-defined sample format carried by a standard URI metadata track.
/// One auxC followed by an optional cmin, constant over the entire depth track.
pub const DEPTH_CALIBRATION_URI: &str =
    "https://github.com/lgdu/libheif-rs/blob/main/docs/sequence-depth.zh-CN.md#calibration-v1";
const DEPTH_HEADER: &[u8] = b"\0\0\0\0urn:mpeg:mpegB:cicp:systems:auxiliary:depth\0";

impl DepthCalibration {
    /// Encode one calibration sample for [crate::SequenceMuxer::add_depth_calibration].
    pub fn to_sample(&self) -> Result<Vec<u8>> {
        let mut w = crate::writer::Writer(Vec::new());
        let start = w.start(b"auxC");
        w.0.extend_from_slice(DEPTH_HEADER);
        w.0.extend_from_slice(&self.representation.to_aux_subtype()?);
        w.end(start);
        if let Some(cam) = self.intrinsics {
            w.leaf(b"cmin", &cam.to_cmin()?);
        }
        Ok(w.0)
    }

    /// Parse one sample identified by [DEPTH_CALIBRATION_URI].
    pub fn from_sample(bytes: &[u8]) -> Result<Self> {
        let mut boxes = crate::Boxes::new(bytes);
        let aux = boxes.next().ok_or(Error::Missing("depth calibration"))??;
        if &aux.kind != b"auxC" {
            return Err(Error::Invalid("depth sample"));
        }
        let body = aux
            .payload
            .strip_prefix(DEPTH_HEADER)
            .ok_or(Error::Invalid("depth sample header"))?;
        let representation =
            DepthRepresentation::from_aux_subtype(body)?.ok_or(Error::Missing("depth SEI"))?;
        let intrinsics = if let Some(b) = boxes.next() {
            let b = b?;
            if &b.kind != b"cmin" || boxes.next().is_some() {
                return Err(Error::Invalid("depth sample boxes"));
            }
            Some(CameraIntrinsics::from_cmin(b.payload)?)
        } else {
            None
        };
        Ok(Self {
            representation,
            intrinsics,
        })
    }
}
