// SPDX-License-Identifier: LGPL-3.0-or-later
use super::*;

impl ClockInfo {
    fn parse(data: &[u8]) -> Option<Self> {
        Some(Self {
            version: 1,
            time_uncertainty: u64::from_be_bytes(data.get(4..12)?.try_into().ok()?),
            clock_resolution: u32::from_be_bytes(data.get(12..16)?.try_into().ok()?),
            clock_drift_rate: i32::from_be_bytes(data.get(16..20)?.try_into().ok()?),
            clock_type: data.get(20)? >> 6,
        })
    }
}

impl Timestamp {
    fn parse(data: &[u8]) -> Option<Self> {
        let ts = heif_core::TaiTimestamp::from_packet(data.get(4..13)?).ok()?;
        Some(Self {
            version: 1,
            tai_timestamp: ts.tai_timestamp,
            synchronization_state: ts.synchronization_state.into(),
            timestamp_generation_failure: ts.timestamp_generation_failure.into(),
            timestamp_is_modified: ts.timestamp_is_modified.into(),
        })
    }
}

macro_rules! tai {
    ($ty:ident,$box:literal,$alloc:ident,$release:ident,$copy:ident,$get:ident, $($field:ident),+) => {
        #[unsafe(no_mangle)]
        extern "C" fn $alloc() -> *mut $ty {
            Box::into_raw(Box::<$ty>::default())
        }
        #[unsafe(no_mangle)]
        unsafe extern "C" fn $release(p: *mut $ty) {
            if !p.is_null() {
                // SAFETY: allocated by this library and still exclusively owned.
                unsafe {
                    drop(Box::from_raw(p));
                }
            }
        }
        #[unsafe(no_mangle)]
        unsafe extern "C" fn $copy(dst: *mut $ty, src: *const $ty) {
            if dst.is_null() || src.is_null() {
                return;
            }
            // SAFETY: read version bytes before accessing any v1 field.
            // A local copy also supports self-assignment.
            unsafe {
                let version = (*dst).version;
                if version >= 1 && (*src).version >= 1 {
                    let copy = src.read();
                    // Leave the destination version and any future fields
                    // that reuse v1 tail padding untouched.
                    $((*dst).$field = copy.$field;)+
                }
            }
        }
        #[unsafe(no_mangle)]
        unsafe extern "C" fn $get(ctx: Option<&Context>, id: u32, out: *mut *mut $ty) -> Error {
            guarded(|| {
                let ctx = ctx.ok_or(NULL)?;
                if out.is_null() {
                    return Err(NULL);
                }
                // SAFETY: caller supplies one writable output slot.
                unsafe {
                    out.write(ptr::null_mut());
                }
                let index = index(ctx)?;
                if index.item(id).is_none() {
                    return Err(error(1, 2006, c"Item ID does not exist"));
                }
                let all = index.associated_properties(id).map_err(Failure::from)?;
                if let Some(b) = all.iter().find(|b| &b.kind == $box) {
                    let value = $ty::parse(b.payload).ok_or(Failure::Truncated)?;
                    // SAFETY: the output receives its own releasable allocation.
                    unsafe {
                        out.write(Box::into_raw(Box::new(value)));
                    }
                }
                Ok(())
            })
        }
    };
}

tai!(
    ClockInfo,
    b"taic",
    heif_tai_clock_info_alloc,
    heif_tai_clock_info_release,
    heif_tai_clock_info_copy,
    heif_item_get_property_tai_clock_info,
    time_uncertainty,
    clock_resolution,
    clock_drift_rate,
    clock_type
);
tai!(
    Timestamp,
    b"itai",
    heif_tai_timestamp_packet_alloc,
    heif_tai_timestamp_packet_release,
    heif_tai_timestamp_packet_copy,
    heif_item_get_property_tai_timestamp,
    tai_timestamp,
    synchronization_state,
    timestamp_generation_failure,
    timestamp_is_modified
);

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn copies_preserve_version_and_skip_absent_prefix() {
        let mut src = ClockInfo {
            clock_type: 3,
            ..ClockInfo::default()
        };
        let mut dst = ClockInfo {
            version: 2,
            ..ClockInfo::default()
        };
        // SAFETY: both structs are valid and live.
        unsafe {
            heif_tai_clock_info_copy(&mut dst, &src);
        }
        assert_eq!((dst.version, dst.clock_type), (2, 3));
        src.version = 0;
        src.clock_type = 1;
        // SAFETY: v0 supplies the only byte needed.
        unsafe {
            heif_tai_clock_info_copy(&mut dst, &src);
        }
        assert_eq!((dst.version, dst.clock_type), (2, 3));
    }
}
