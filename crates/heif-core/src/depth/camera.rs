// SPDX-License-Identifier: LGPL-3.0-or-later
use super::{CameraIntrinsics, Error, Reader, Result, positive};
use crate::RegionTransform;

/// Version 0 `cmex`. The three coordinates retain their signed micrometre values.
/// Only the vector part of the unit quaternion is stored, w is nonnegative.
/// Optional zeroes are distinguishable from omitted fields.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct CameraExtrinsics {
    pub position: [Option<i32>; 3],
    pub quaternion_xyz: Option<[f64; 3]>,
    pub large_orientation: bool,
    pub world_coordinate_system_id: Option<u32>,
}

impl CameraExtrinsics {
    /// Full box payload without the length or FourCC.
    pub fn from_cmex(bytes: &[u8]) -> Result<Self> {
        let mut r = Reader(bytes);
        let flags = r.uint(4)?;
        if flags & !63 != 0 {
            return Err(Error::Unsupported("cmex version or flags"));
        }
        let mut pose = Self {
            large_orientation: flags & 16 != 0,
            ..Self::default()
        };
        for (i, v) in pose.position.iter_mut().enumerate() {
            if flags & (1 << i) != 0 {
                *v = Some(r.uint(4)? as i32);
            }
        }
        if flags & 8 != 0 {
            let mut q = [0.; 3];
            for x in &mut q {
                *x = if pose.large_orientation {
                    f64::from(r.uint(4)? as i32) / f64::from(1 << 30)
                } else {
                    f64::from(r.uint(2)? as i16) / f64::from(1 << 14)
                };
            }
            pose.quaternion_xyz = Some(q);
            pose.rotation_matrix()?;
        }
        if flags & 32 != 0 {
            pose.world_coordinate_system_id = Some(r.uint(4)? as u32);
        }
        r.end()?;
        Ok(pose)
    }

    /// Encode a quaternion with 14 or 30 fractional bits. Truncate towards
    /// zero so quantization cannot take a half-turn outside the unit sphere.
    pub fn to_cmex(&self) -> Result<Vec<u8>> {
        let mut data = vec![0, 0, 0, u8::from(self.large_orientation) << 4];
        for (i, v) in self.position.iter().enumerate() {
            if let Some(v) = v {
                data[3] |= 1 << i;
                data.extend(v.to_be_bytes());
            }
        }
        if let Some(q) = self.quaternion_xyz {
            self.rotation_matrix()?;
            data[3] |= 8;
            for v in q {
                if self.large_orientation {
                    data.extend(((v * f64::from(1 << 30)) as i32).to_be_bytes());
                } else {
                    data.extend(((v * f64::from(1 << 14)) as i16).to_be_bytes());
                }
            }
        }
        if let Some(id) = self.world_coordinate_system_id {
            data[3] |= 32;
            data.extend(id.to_be_bytes());
        }
        Ok(data)
    }

    /// Row-major rotation as returned by libheif. Identity when omitted.
    pub fn rotation_matrix(&self) -> Result<[f64; 9]> {
        let [x, y, z] = self.quaternion_xyz.unwrap_or_default();
        let sum = x * x + y * y + z * z;
        if !(0.0..=1.0).contains(&sum) {
            return Err(Error::Invalid("cmex quaternion"));
        }
        let w = (1. - sum).sqrt();
        Ok([
            1. - 2. * (y * y + z * z),
            2. * (x * y - z * w),
            2. * (x * z + y * w),
            2. * (x * y + z * w),
            1. - 2. * (x * x + z * z),
            2. * (y * z - x * w),
            2. * (x * z - y * w),
            2. * (y * z + x * w),
            1. - 2. * (x * x + y * y),
        ])
    }

    /// Use the camera-to-world convention P = R p + C. The caller supplies
    /// world units per micrometre (1e-6 for metres). Absent components default to zero.
    pub fn camera_to_world(&self, point: [f64; 3], unit: f64) -> Result<[f64; 3]> {
        self.transform(point, unit, false)
    }

    /// Inverse of [Self::camera_to_world] in the same coordinate system.
    pub fn world_to_camera(&self, point: [f64; 3], unit: f64) -> Result<[f64; 3]> {
        self.transform(point, unit, true)
    }

    fn transform(&self, mut p: [f64; 3], unit: f64, inverse: bool) -> Result<[f64; 3]> {
        positive(unit)?;
        let r = self.rotation_matrix()?;
        let c = self.position.map(|v| f64::from(v.unwrap_or(0)) * unit);
        let mut result = [0.; 3];
        if inverse {
            for i in 0..3 {
                p[i] -= c[i];
            }
        } else {
            result = c;
        }
        for i in 0..3 {
            for j in 0..3 {
                result[i] += p[j] * r[if inverse { j * 3 + i } else { i * 3 + j }];
            }
            if !result[i].is_finite() {
                return Err(Error::Invalid("world point"));
            }
        }
        Ok(result)
    }
}

/// Projection onto the displayed raster. Pixel centres start at (0,0).
/// A rotated or mirrored projection need not be upper triangular.
#[derive(Clone, Copy, Debug)]
pub struct CameraProjection {
    intrinsic: [f64; 9],
    axes: [[f64; 3]; 2],
    size: (u32, u32),
}

impl CameraIntrinsics {
    /// Apply a crop and/or orientation in presentation order to an original
    /// raster. Use this for frames whose dimensions may change mid-track.
    pub fn projection(
        &self,
        size: (u32, u32),
        operations: &[crate::GridTransform],
    ) -> Result<CameraProjection> {
        self.projected(size, RegionTransform::camera_operations(size, operations)?)
    }

    pub(crate) fn projected(
        &self,
        size: (u32, u32),
        transform: RegionTransform,
    ) -> Result<CameraProjection> {
        let intrinsic = self.pixel_matrix(size.0, size.1)?;
        let p = transform.point((0, 0));
        let x = transform.point((1, 0));
        let y = transform.point((0, 1));
        let camera = CameraProjection {
            intrinsic,
            axes: [[x.0 - p.0, y.0 - p.0, p.0], [x.1 - p.1, y.1 - p.1, p.1]],
            size: transform.display_size(),
        };
        if !camera.pixel_matrix().iter().all(|x| x.is_finite()) {
            return Err(Error::Invalid("display matrix"));
        }
        Ok(camera)
    }
}

impl CameraProjection {
    pub fn display_size(&self) -> (u32, u32) {
        self.size
    }

    /// A K, including the translation from the aperture origin and the signs
    /// and off-diagonal elements introduced by a reflection or quarter-turn.
    pub fn pixel_matrix(&self) -> [f64; 9] {
        let mut k = self.intrinsic;
        for (row, [a, b, c]) in k.chunks_exact_mut(3).zip(self.axes) {
            row[0] = a * self.intrinsic[0];
            row[1] = a * self.intrinsic[1] + b * self.intrinsic[4];
            row[2] = a * self.intrinsic[2] + b * self.intrinsic[5] + c;
        }
        k
    }

    /// Coordinates are not clipped. A principal point may lie outside the crop.
    pub fn to_display(&self, (x, y): (f64, f64)) -> (f64, f64) {
        let [u, v] = self.axes.map(|[a, b, c]| a * x + b * y + c);
        (u, v)
    }

    /// Invert the unit-scale signed permutation, retaining fractional pixels.
    pub fn to_original(&self, (u, v): (f64, f64)) -> (f64, f64) {
        let [x, y] = self.axes;
        let (u, v) = (u - x[2], v - y[2]);
        (u * x[0] + v * y[0], u * x[1] + v * y[1])
    }

    /// Back-project an axial depth in original camera axes.
    pub fn unproject(&self, pixel: (f64, f64), z: f64) -> Result<[f64; 3]> {
        positive(z)?;
        let k = self.intrinsic;
        if k[0] == 0. || k[4] == 0. {
            return Err(Error::Invalid("singular camera intrinsics"));
        }
        let (u, v) = self.to_original(pixel);
        let y = (v - k[5]) / k[4];
        let x = (u - k[2] - k[1] * y) / k[0];
        if !(x * z).is_finite() || !(y * z).is_finite() {
            return Err(Error::Invalid("camera point"));
        }
        Ok([x * z, y * z, z])
    }

    pub fn range(&self, pixel: (f64, f64), z: f64) -> Result<f64> {
        let [x, y, z] = self.unproject(pixel, z)?;
        positive(x.hypot(y).hypot(z))
    }
}
