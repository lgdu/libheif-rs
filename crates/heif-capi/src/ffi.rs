// SPDX-License-Identifier: LGPL-3.0-or-later
//! Small adapters for the opaque objects and counted output arrays in the C API.
use crate::{Error, Failure, NULL, error};
use std::{
    ffi::{CStr, CString, c_char},
    ptr,
};

pub(crate) const BAD: Error = error(5, 2006, c"Invalid parameter");
pub(crate) const END: Error = error(13, 0, c"End of sequence");
pub(crate) fn owned<T>(value: T) -> *mut T {
    Box::into_raw(Box::new(value))
}
pub(crate) fn put<T>(slot: Option<&mut T>, value: T) {
    if let Some(p) = slot {
        *p = value
    }
}
pub(crate) fn string(s: Option<&CString>) -> *const c_char {
    s.map_or(ptr::null(), |s| s.as_ptr())
}
pub(crate) unsafe fn text(p: *const c_char) -> Option<CString> {
    if p.is_null() {
        return None;
    }
    // SAFETY: caller guarantees a terminated input string for this call.
    Some(unsafe { CStr::from_ptr(p) }.to_owned())
}
pub(crate) unsafe fn array<T: Copy>(p: *const T, n: usize) -> Result<Vec<T>, Error> {
    if n == 0 {
        return Ok(Vec::new());
    }
    if p.is_null() {
        return Err(NULL);
    }
    if n.checked_mul(size_of::<T>()).is_none_or(|s| s > 256 << 20) {
        return Err(Failure::Limit.into());
    }
    // SAFETY: caller supplies n initialized, aligned elements.
    Ok(unsafe { std::slice::from_raw_parts(p, n) }.to_vec())
}
pub(crate) unsafe fn list<T: Copy>(dst: *mut T, cap: usize, values: &[T]) -> usize {
    if dst.is_null() {
        return values.len();
    }
    let n = cap.min(values.len());
    // SAFETY: caller supplies the advertised capacity, disjoint from internal data.
    unsafe { ptr::copy_nonoverlapping(values.as_ptr(), dst, n) }
    n
}
macro_rules! release {
    ($name:ident, $ty:ty) => {
        #[unsafe(no_mangle)]
        unsafe extern "C" fn $name(p: *mut $ty) {
            if !p.is_null() {
                // SAFETY: the API takes ownership of this library's allocation once.
                unsafe { drop(Box::from_raw(p)) }
            }
        }
    };
}
pub(crate) use release;
macro_rules! alloc {
    ($name:ident,$ty:ty) => {
        #[unsafe(no_mangle)]
        extern "C" fn $name() -> *mut $ty {
            crate::ffi::owned(<$ty>::default())
        }
    };
}
pub(crate) use alloc;

macro_rules! get {
    ($name:ident,$ty:ty,$out:ty,$empty:expr,|$v:ident|$body:expr) => {
        #[unsafe(no_mangle)]
        extern "C" fn $name(value: Option<&$ty>) -> $out {
            value.map_or($empty, |$v| $body)
        }
    };
}
pub(crate) use get;
macro_rules! set {
    ($name:ident,$ty:ty,$field:ty,|$v:ident,$value:ident|$body:expr) => {
        #[unsafe(no_mangle)]
        extern "C" fn $name(value: Option<&mut $ty>, $value: $field) {
            if let Some($v) = value {
                $body
            }
        }
    };
}
pub(crate) use set;
