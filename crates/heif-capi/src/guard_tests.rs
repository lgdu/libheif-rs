// SPDX-License-Identifier: LGPL-3.0-or-later
//! Rust equivalents of libheif 1.23.7 tests/exception_guard.cc.
use super::*;

#[test]
fn guard_passthrough() {
    assert_eq!(guarded(|| Ok(())).code, 0);
    let e = guarded(|| Err(error(2, 100, c"boom")));
    assert_eq!((e.code, e.subcode), (2, 100));
}
#[test]
fn guard_allocation_error() {
    // Rust allocation failure is handled through fallible reservations.
    let e = guarded(|| {
        Vec::<u8>::new()
            .try_reserve_exact(usize::MAX)
            .map_err(|_| ALLOCATION)
    });
    assert_eq!(e.code, 6);
    assert!(!e.message.is_null());
    // SAFETY: guard errors use static NUL-terminated messages.
    assert!(!unsafe { CStr::from_ptr(e.message) }.is_empty());
}
#[test]
fn guard_length_error() {
    let e = guarded(|| {
        std::panic::panic_any(std::alloc::Layout::array::<u64>(usize::MAX).unwrap_err())
    });
    assert_eq!(e.code, 6);
}
#[test]
fn guard_unexpected_error() {
    let e = guarded(|| panic!("unexpected"));
    assert_eq!(e.code, 5);
    assert!(!e.message.is_null());
}
#[test]
fn guard_non_string_payload() {
    assert_eq!(guarded(|| std::panic::panic_any(42)).code, 5);
}
