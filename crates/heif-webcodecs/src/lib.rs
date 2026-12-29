// SPDX-License-Identifier: LGPL-3.0-or-later
//! HEVC bitstream preparation for the browser WebCodecs API.
mod plan;
pub use plan::*;
#[cfg(target_arch = "wasm32")]
#[allow(unsafe_code)] // #[unsafe(no_mangle)] on the four standalone exports
mod wasm;

// Exercise the optional standalone module's pure color code on the host.
#[cfg(test)]
#[path = "software/color.rs"]
mod color;
#[cfg(test)]
#[path = "software/edits.rs"]
mod edits;
