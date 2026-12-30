// SPDX-License-Identifier: LGPL-3.0-or-later
//! One instance per file. JS writes into input, calls prepare, then only reads.
//! Addresses in the little-endian index point into input or retained allocations.
//! Never accept an address from JS and turn it into a Rust reference.
use std::{borrow::Cow, cell::RefCell};

#[derive(Default)]
struct State {
    input: Vec<u8>,
    index: Vec<u32>,
    retained: Vec<Vec<u8>>,
    error: String,
}
thread_local! {
    static STATE: RefCell<State> = RefCell::default();
}

fn span(bytes: &[u8]) -> [u32; 2] {
    [bytes.as_ptr() as u32, bytes.len() as u32]
}

impl State {
    fn prepare(&mut self, movie: bool) -> Result<(), heif_core::ItemError> {
        let plan = super::prepared_plan(&self.input, movie)?;
        self.index.push(plan.segments.len() as u32);
        for segment in plan.segments {
            self.index.extend(span(segment.codec.as_bytes()));
            self.retained.push(segment.codec.into_bytes());
            self.index.extend(span(&segment.description));
            if let Cow::Owned(bytes) = segment.description {
                self.retained.push(bytes);
            }
            let (w, h) = segment.crop.unwrap_or_default();
            self.index.extend([
                segment.width,
                segment.height,
                w,
                h,
                segment.chunks.len() as u32,
            ]);
            for sample in segment.chunks {
                self.index.extend(span(&sample.data));
                if let Cow::Owned(bytes) = sample.data {
                    self.retained.push(bytes);
                }
                self.index.extend([
                    u32::from(sample.key),
                    sample.timestamp as u32,
                    (sample.timestamp >> 32) as u32,
                    sample.duration as u32,
                    (sample.duration >> 32) as u32,
                ]);
            }
        }
        Ok(())
    }
}

// Each symbol is exported once in this standalone cdylib.
#[unsafe(no_mangle)]
pub extern "C" fn heif_input(size: usize) -> *mut u8 {
    STATE.with_borrow_mut(|s| {
        if size == 0
            || size > 256 << 20
            || !s.input.is_empty()
            || s.input.try_reserve_exact(size).is_err()
        {
            return std::ptr::null_mut();
        }
        s.input.resize(size, 0);
        s.input.as_mut_ptr()
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn heif_prepare(movie: u32) -> u32 {
    STATE.with_borrow_mut(|s| {
        if !s.index.is_empty() || !s.error.is_empty() {
            return 1;
        }
        match s.prepare(movie != 0) {
            Ok(()) => 0,
            Err(e) => {
                s.error = e.to_string();
                match e {
                    heif_core::ItemError::Unsupported(_) => 2,
                    heif_core::ItemError::Limit => 3,
                    _ => 1,
                }
            }
        }
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn heif_result() -> *const u8 {
    STATE.with_borrow(|s| {
        if s.error.is_empty() {
            s.index.as_ptr().cast()
        } else {
            s.error.as_ptr()
        }
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn heif_result_size() -> usize {
    STATE.with_borrow(|s| {
        if s.error.is_empty() {
            s.index.len() * 4
        } else {
            s.error.len()
        }
    })
}
