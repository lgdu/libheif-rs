// SPDX-License-Identifier: LGPL-3.0-or-later
//! Provisional heif_experimental.h objects. These are owned snapshots of a
//! particular association, independent of the normalized image-handle view.
use super::{Context, Error, Failure, MaybeUninit, NULL, Slot, associate, guarded};
use crate::{
    ffi::{BAD, owned, release},
    metadata::property::lookup,
};
use heif_core::{CameraExtrinsics, CameraIntrinsics};

#[unsafe(no_mangle)]
extern "C" fn heif_item_get_property_camera_intrinsic_matrix(
    ctx: Option<&Context>,
    id: u32,
    property: u32,
    out: Option<&mut MaybeUninit<*mut CameraIntrinsics>>,
) -> Error {
    guarded(|| {
        let out = out.ok_or(NULL)?;
        let p = lookup(ctx, id, property, |b| &b.kind == b"cmin")?;
        out.write(owned(
            CameraIntrinsics::from_cmin(p.payload).map_err(Failure::from)?,
        ));
        Ok(())
    })
}

release!(
    heif_property_camera_intrinsic_matrix_release,
    CameraIntrinsics
);

#[unsafe(no_mangle)]
extern "C" fn heif_property_camera_intrinsic_matrix_alloc() -> *mut CameraIntrinsics {
    owned(CameraIntrinsics {
        focal_length_x: 0.,
        focal_length_y: None,
        principal_point_x: 0.,
        principal_point_y: 0.,
        skew: 0.,
    })
}

#[unsafe(no_mangle)]
extern "C" fn heif_property_camera_intrinsic_matrix_set_simple(
    camera: Option<&mut CameraIntrinsics>,
    w: i32,
    h: i32,
    f: f64,
    cx: f64,
    cy: f64,
) {
    heif_property_camera_intrinsic_matrix_set_full(camera, w, h, f, f, cx, cy, 0.);
}

#[unsafe(no_mangle)]
extern "C" fn heif_property_camera_intrinsic_matrix_set_full(
    camera: Option<&mut CameraIntrinsics>,
    w: i32,
    h: i32,
    fx: f64,
    fy: f64,
    cx: f64,
    cy: f64,
    skew: f64,
) {
    let Some(cam) = camera else { return };
    // The 1.23.7 experimental setter divides both focal lengths by
    // width. The getter scales the second by height. Keep this convention
    // local to this ABI. Core CameraIntrinsics uses independent axes.
    let (w, h) = (f64::from(w), f64::from(h));
    *cam = CameraIntrinsics {
        focal_length_x: fx / w,
        focal_length_y: (fx != fy || skew != 0.).then_some(fy / w),
        principal_point_x: cx / w,
        principal_point_y: cy / h,
        skew,
    };
}

fn components(cam: Option<&CameraIntrinsics>, w: i32, h: i32) -> Result<[f64; 9], Error> {
    cam.ok_or(NULL)?
        .pixel_matrix(
            w.try_into().map_err(|_| BAD)?,
            h.try_into().map_err(|_| BAD)?,
        )
        .map_err(|_| BAD)
}

#[unsafe(no_mangle)]
unsafe extern "C" fn heif_property_camera_intrinsic_matrix_get_focal_length(
    camera: Option<&CameraIntrinsics>,
    w: i32,
    h: i32,
    x: *mut f64,
    y: *mut f64,
) -> Error {
    guarded(|| {
        let m = components(camera, w, h)?;
        // SAFETY: each optional output is writable for one double. The
        // two pointers may alias, so write them in the documented order.
        unsafe {
            if !x.is_null() {
                x.write(m[0]);
            }
            if !y.is_null() {
                y.write(m[4]);
            }
        }
        Ok(())
    })
}

#[unsafe(no_mangle)]
unsafe extern "C" fn heif_property_camera_intrinsic_matrix_get_principal_point(
    camera: Option<&CameraIntrinsics>,
    w: i32,
    h: i32,
    x: *mut f64,
    y: *mut f64,
) -> Error {
    guarded(|| {
        let m = components(camera, w, h)?;
        // SAFETY: each non-null output accepts one double, possibly the same slot.
        unsafe {
            if !x.is_null() {
                x.write(m[2]);
            }
            if !y.is_null() {
                y.write(m[5]);
            }
        }
        Ok(())
    })
}

#[unsafe(no_mangle)]
extern "C" fn heif_property_camera_intrinsic_matrix_get_skew(
    camera: Option<&CameraIntrinsics>,
    out: Option<&mut MaybeUninit<f64>>,
) -> Error {
    guarded(|| {
        out.ok_or(NULL)?.write(camera.ok_or(NULL)?.skew);
        Ok(())
    })
}

// The original writer truncates fixed-point fields toward zero. Pick the
// largest common denominator that keeps the signed magnitude representable.
fn cmin(cam: &CameraIntrinsics) -> Result<Vec<u8>, Error> {
    fn scale(values: &[f64]) -> Result<u8, Error> {
        (0..=31)
            .rev()
            .find(|&e| {
                values
                    .iter()
                    .all(|v| v.abs() * f64::from(1u32 << e) < 2147483648.)
            })
            .ok_or(BAD)
    }
    let shift = scale(&[
        cam.focal_length_x,
        cam.focal_length_y.unwrap_or_default(),
        cam.principal_point_x,
        cam.principal_point_y,
    ])?;
    let skew = if cam.focal_length_y.is_some() {
        scale(&[cam.skew])?
    } else {
        0
    };
    let truncate = |v: f64, exp: u8| {
        let d = f64::from(1u32 << exp);
        (v * d).trunc() / d
    };
    let value = CameraIntrinsics {
        focal_length_x: truncate(cam.focal_length_x, shift),
        focal_length_y: cam.focal_length_y.map(|v| truncate(v, shift)),
        principal_point_x: truncate(cam.principal_point_x, shift),
        principal_point_y: truncate(cam.principal_point_y, shift),
        skew: truncate(cam.skew, skew),
    };
    if (cam.focal_length_x != 0. && value.focal_length_x == 0.)
        || (cam.focal_length_y != Some(0.) && value.focal_length_y == Some(0.))
    {
        return Err(BAD);
    }
    value.to_cmin_with_shifts(shift, skew).map_err(|_| BAD)
}

#[unsafe(no_mangle)]
extern "C" fn heif_item_add_property_camera_intrinsic_matrix(
    ctx: Option<&mut Context>,
    id: u32,
    camera: Option<&CameraIntrinsics>,
    out: Slot<'_>,
) -> Error {
    guarded(|| {
        associate(
            ctx.ok_or(NULL)?,
            id,
            *b"cmin",
            cmin(camera.ok_or(NULL)?)?,
            false,
            out,
        )
    })
}

#[unsafe(no_mangle)]
extern "C" fn heif_item_get_property_camera_extrinsic_matrix(
    ctx: Option<&Context>,
    id: u32,
    property: u32,
    out: Option<&mut MaybeUninit<*mut CameraExtrinsics>>,
) -> Error {
    guarded(|| {
        let out = out.ok_or(NULL)?;
        let p = lookup(ctx, id, property, |b| &b.kind == b"cmex")?;
        out.write(owned(
            CameraExtrinsics::from_cmex(p.payload).map_err(Failure::from)?,
        ));
        Ok(())
    })
}

release!(
    heif_property_camera_extrinsic_matrix_release,
    CameraExtrinsics
);

#[unsafe(no_mangle)]
extern "C" fn heif_property_camera_extrinsic_matrix_get_rotation_matrix(
    camera: Option<&CameraExtrinsics>,
    out: Option<&mut MaybeUninit<[f64; 9]>>,
) -> Error {
    guarded(|| {
        out.ok_or(NULL)?.write(
            camera
                .ok_or(NULL)?
                .rotation_matrix()
                .map_err(Failure::from)?,
        );
        Ok(())
    })
}

#[unsafe(no_mangle)]
extern "C" fn heif_property_camera_extrinsic_matrix_get_position_vector(
    camera: Option<&CameraExtrinsics>,
    out: Option<&mut MaybeUninit<[i32; 3]>>,
) -> Error {
    guarded(|| {
        out.ok_or(NULL)?
            .write(camera.ok_or(NULL)?.position.map(Option::unwrap_or_default));
        Ok(())
    })
}

#[unsafe(no_mangle)]
extern "C" fn heif_property_camera_extrinsic_matrix_get_world_coordinate_system_id(
    camera: Option<&CameraExtrinsics>,
    out: Slot<'_>,
) -> Error {
    guarded(|| {
        out.ok_or(NULL)?.write(
            camera
                .ok_or(NULL)?
                .world_coordinate_system_id
                .unwrap_or_default(),
        );
        Ok(())
    })
}
