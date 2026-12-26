// SPDX-License-Identifier: LGPL-3.0-or-later
//! HEVC bitstream preparation for the browser WebCodecs API.
mod plan;
pub use plan::*;
#[cfg(target_arch = "wasm32")]
#[allow(unsafe_code)] // #[unsafe(no_mangle)] on the four standalone exports
mod wasm;
