// SPDX-License-Identifier: LGPL-3.0-or-later
use crate::{AlphaImage, PixelError, PlanarImage, PlanarInfo};
use heif_core::uncompressed::components::Components;

impl PlanarImage {
    /// Describe the visible planes without scanning or copying samples.
    pub fn component_descriptions(&self) -> Result<Components, PixelError> {
        self.descriptions(None)
    }

    fn descriptions(&self, alpha: Option<u8>) -> Result<Components, PixelError> {
        let len = PlanarInfo::required_bytes(self.width, self.height, self.format)
            .ok_or(PixelError::Limit)?;
        if len != self.bytes.len() {
            return Err(PixelError::Layout);
        }
        Components::planar(
            self.width,
            self.height,
            self.format.chroma_id(),
            self.format.bit_depth(),
            alpha,
        )
        .map_err(|_| PixelError::Layout)
    }
}

impl AlphaImage {
    /// Include the auxiliary alpha plane after the colour planes, retaining
    /// its own bit depth even when different from the main image.
    pub fn component_descriptions(&self) -> Result<Components, PixelError> {
        let descriptions = self.color.descriptions(Some(self.alpha_bit_depth))?;
        let bytes = match self.alpha_bit_depth {
            8 => 1,
            10 | 12 => 2,
            _ => return Err(PixelError::Layout),
        };
        if self.alpha.len() != self.color.width as usize * self.color.height as usize * bytes {
            return Err(PixelError::Layout);
        }
        Ok(descriptions)
    }
}
