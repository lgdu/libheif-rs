// SPDX-License-Identifier: LGPL-3.0-or-later
use crate::{ENCODE_COLOR, Format, PixelError, PlanarImage, PlanarInfo};
use heif_core::uncompressed::{Image, SampleFormat, Sampling, kind};

impl TryFrom<&Image> for PlanarImage {
    type Error = PixelError;

    /// Pack a native unci/uncv image without changing its sample values.
    /// Accept only uniform unsigned 8/10/12-bit monochrome, YCbCr or RGB
    /// (as GBR with matrix 0). Never silently discard extra components.
    fn try_from(image: &Image) -> Result<Self, PixelError> {
        let layout = &image.layout;
        let depth = layout.components.first().ok_or(PixelError::Layout)?.depth;
        let d = match depth {
            8 => 0,
            10 => 1,
            12 => 2,
            _ => return Err(PixelError::Layout),
        };
        let mono = layout.is_monochrome();
        let rgb = layout.components.iter().any(|c| c.kind == kind::RED);
        let order: &[u16] = if mono {
            &[kind::MONO]
        } else if rgb {
            &[kind::GREEN, kind::BLUE, kind::RED]
        } else {
            &[kind::Y, kind::CB, kind::CR]
        };
        if order.len() != layout.components.len()
            || order.len() != image.planes.len()
            || layout
                .components
                .iter()
                .any(|c| c.depth != depth || c.format != SampleFormat::Unsigned)
            || ((mono || rgb) && layout.sampling != Sampling::Full)
        {
            return Err(PixelError::Layout);
        }
        let format = if mono {
            [Format::I400, Format::I400p10, Format::I400p12]
        } else {
            match layout.sampling {
                Sampling::Full => [Format::I444, Format::I444p10, Format::I444p12],
                Sampling::Yuv420 => [Format::I420, Format::I420p10, Format::I420p12],
                Sampling::Yuv422 => [Format::I422, Format::I422p10, Format::I422p12],
                Sampling::Yuv411 => return Err(PixelError::Layout),
            }
        }[d];
        let mut source_color = image.color.unwrap_or(ENCODE_COLOR);
        if rgb {
            source_color.matrix = 0;
        }
        let (width, height) = (image.width, image.height);
        let size = PlanarInfo::required_bytes(width, height, format).ok_or(PixelError::Limit)?;
        let mut planes = [&[][..]; 3];
        for (dst, k) in planes.iter_mut().zip(order) {
            let i = layout
                .components
                .iter()
                .position(|c| c.kind == *k)
                .ok_or(PixelError::Layout)?;
            let (w, h) = layout
                .dimensions(i, width, height)
                .map_err(|_| PixelError::Layout)?;
            if image.planes[i].len() != w as usize * h as usize * format.bytes_per_sample() {
                return Err(PixelError::Layout);
            }
            *dst = image.planes[i].as_slice();
        }
        let mut bytes = Vec::new();
        bytes
            .try_reserve_exact(size)
            .map_err(|_| PixelError::Limit)?;
        for plane in planes {
            bytes.extend_from_slice(plane);
        }
        let packed = Self {
            width,
            height,
            source_color,
            format,
            bytes,
        };
        packed.validate()?;
        Ok(packed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use heif_core::uncompressed::Layout;

    #[test]
    fn conversion_validates_each_component_before_packing() {
        let mut image = Layout::yuv(10, Sampling::Yuv420).blank(8, 8).unwrap();
        assert_eq!(
            PlanarImage::try_from(&image).unwrap().format,
            Format::I420p10
        );
        image.planes[2][1] = 4;
        assert!(PlanarImage::try_from(&image).is_err());
        image.planes[2][1] = 0;
        image.planes[0].truncate(126);
        image.planes[1].extend_from_slice(&[0, 0]);
        assert!(PlanarImage::try_from(&image).is_err());
        image.layout.components.clear();
        assert!(PlanarImage::try_from(&image).is_err());
    }

    #[test]
    fn conversion_preserves_rgb_and_refuses_alpha() {
        let image = Image::from_rgb8(1, 1, false, 3, &[1, 2, 3]).unwrap();
        let packed = PlanarImage::try_from(&image).unwrap();
        assert_eq!(packed.bytes, [2, 3, 1]);
        assert_eq!(packed.source_color.matrix, 0);
        let rgba = Layout::rgb(8, true).blank(1, 1).unwrap();
        assert!(PlanarImage::try_from(&rgba).is_err());
    }
}
