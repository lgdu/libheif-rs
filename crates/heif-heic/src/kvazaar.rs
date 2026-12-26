// SPDX-License-Identifier: LGPL-3.0-or-later
use crate::{EncodeError, EncodeMode, EncoderBackend, PlanarImage, encode_planar_with_backend};
use heif_core::{ItemError, parameters};

/// The two independent fields of libheif's Kvazaar encoder. Turning off
/// lossless coding restores the last quality setting.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct KvazaarParameters {
    quality: u8,
    lossless: bool,
}

impl Default for KvazaarParameters {
    fn default() -> Self {
        Self {
            quality: 50,
            lossless: false,
        }
    }
}

impl KvazaarParameters {
    pub fn get(&self, name: &str) -> Result<String, ItemError> {
        match name {
            "quality" => Ok(self.quality.to_string()),
            "lossless" => Ok(u8::from(self.lossless).to_string()),
            _ => Err(ItemError::Unsupported("Kvazaar parameter")),
        }
    }

    pub fn set(&mut self, name: &str, value: &str) -> Result<(), ItemError> {
        match name {
            "quality" => self.quality = parameters::quality(value)?,
            "lossless" => self.lossless = parameters::boolean(value),
            _ => return Err(ItemError::Unsupported("Kvazaar parameter")),
        }
        Ok(())
    }

    pub fn mode(self) -> EncodeMode {
        if self.lossless {
            EncodeMode::Lossless
        } else {
            EncodeMode::Lossy(self.quality)
        }
    }

    pub fn encode_planar(self, image: &PlanarImage, threads: u32) -> Result<Vec<u8>, EncodeError> {
        encode_planar_with_backend(image, self.mode(), threads, EncoderBackend::Kvazaar.into())
    }
}

#[test]
fn independent_fields() {
    let mut options = KvazaarParameters::default();
    assert_eq!(options.mode(), EncodeMode::Lossy(50));
    options.set("lossless", "true").unwrap();
    options.set("quality", "81").unwrap();
    assert!(options.set("quality", "101").is_err());
    assert_eq!(options.mode(), EncodeMode::Lossless);
    options.set("lossless", "0").unwrap();
    assert_eq!(options.mode(), EncodeMode::Lossy(81));
}
