//! Borrowed ISO Base Media File Format metadata for HEIF and AVIF.
//!
//! The file type box describes compatibility claims. Reading it does not
//! validate any image items, inspect the bitstream, or decode pixels.
//!
//! ```
//! use heif_core::FileType;
//! let data = b"\0\0\0\x18ftypavif\0\0\0\0avifmif1";
//! let info = FileType::parse(data)?;
//! assert_eq!(info.major_brand, *b"avif");
//! assert!(info.compatible_brands().any(|brand| brand == *b"mif1"));
//! # Ok::<(), heif_core::ParseError>(())
//! ```

mod boxes;
mod file_type;
mod item;
mod pair;
mod single;

pub use boxes::{BoxView, Boxes, ItemError};
pub use file_type::{Brand, FileType, MAX_BRANDS, MAX_FTYP_BYTES, ParseError};
pub use item::{ImageIndex, ItemInfo, ItemReference, Nclx, PrimaryItem};
pub use pair::{ImageCollection, mux_alpha, mux_collection, mux_images, mux_thumbnail};
pub use single::{SingleImage, SingleImageWriter};
