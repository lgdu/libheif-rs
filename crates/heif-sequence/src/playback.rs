// SPDX-License-Identifier: LGPL-3.0-or-later
use super::{DecodeError, Result, SequenceDecoder, SequenceFrame};
use heif_pixels::{AlphaMode, PixelError, PlanarImage, PlanarInfo, PlaneView, Planes, RgbaImage};

/// One display-ready, straight-Alpha frame. Times use the decoder's clock.
#[derive(Debug)]
pub struct RgbaFrame {
    pub pts: u64,
    pub duration: u32,
    pub image: RgbaImage,
}

// Adapt packed little-endian decoder output to native-word strided rows.
// Check public, mutable image fields before handing data to the pixel kernels.
struct Packed(PlanarImage);
impl Packed {
    fn new(mut p: PlanarImage, alpha: bool) -> std::result::Result<Self, PixelError> {
        if PlanarInfo::required_bytes(p.width, p.height, p.format) != Some(p.bytes.len())
            || (alpha && p.format.plane_count() != 1)
        {
            return Err(PixelError::Layout);
        }
        let bits = p.format.bit_depth();
        let limited = alpha && !p.source_color.full_range;
        let expand = |code: u16| {
            let min = 16u32 << (bits - 8);
            let max = 235u32 << (bits - 8);
            let v = u32::from(code).clamp(min, max) - min;
            ((v * ((1 << bits) - 1) + (max - min) / 2) / (max - min)) as u16
        };
        if bits > 8 {
            for word in p.bytes.chunks_exact_mut(2) {
                let code = u16::from_le_bytes([word[0], word[1]]);
                if code >= 1 << bits {
                    return Err(PixelError::Layout);
                }
                if limited || cfg!(target_endian = "big") {
                    let value = if limited { expand(code) } else { code };
                    word.copy_from_slice(&value.to_ne_bytes());
                }
            }
        } else if limited {
            for b in &mut p.bytes {
                *b = expand(u16::from(*b)) as u8;
            }
        }
        if alpha {
            p.source_color.full_range = true;
        }
        Ok(Self(p))
    }

    fn view(&self) -> PlaneView<'_> {
        let p = &self.0;
        PlaneView::new(self, p.width, p.height, p.source_color, p.format)
    }
}
impl Planes for Packed {
    fn row(&self, plane: usize, row: usize) -> &[u8] {
        let p = &self.0;
        let (w, h) = (p.width as usize, p.height as usize);
        let (base, stride) = if plane == 0 {
            (0, w)
        } else {
            let pitch = w.div_ceil(p.format.chroma_divisor());
            (
                w * h + (plane - 1) * pitch * h.div_ceil(p.format.chroma_divisor_y()),
                pitch,
            )
        };
        let size = p.format.bytes_per_sample();
        let offset = (base + stride * row) * size;
        &p.bytes[offset..offset + stride * size]
    }
}

impl SequenceFrame {
    /// Merge the synchronized Alpha plane into straight RGBA8. Missing
    /// coverage means opaque. Never substitute depth for coverage. This is
    /// an SDR pixel conversion, with no display profile or tone mapping.
    pub fn into_rgba8(self) -> std::result::Result<RgbaFrame, PixelError> {
        let color = Packed::new(self.image, false)?;
        let alpha = self.alpha.map(|a| Packed::new(a, true)).transpose()?;
        let mut image = color.view().to_rgba8(
            alpha.as_ref().map(Packed::view).as_ref(),
            self.premultiplied,
        )?;
        image.convert_alpha(AlphaMode::Straight)?;
        Ok(RgbaFrame {
            pts: self.pts,
            duration: self.duration,
            image,
        })
    }
}

impl SequenceDecoder<'_> {
    /// Automatic coverage for players accepting a single interleaved stream.
    /// Consume the current playback position. Seek before calling, or use
    /// [SequenceFrame::into_rgba8] on individual seek results.
    pub fn into_rgba8(self) -> impl Iterator<Item = Result<RgbaFrame>> {
        self.map(|frame| frame?.into_rgba8().map_err(DecodeError::Pixels))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use heif_pixels::{ENCODE_COLOR, Format};
    fn frame(premultiplied: bool) -> SequenceFrame {
        let mono = |bytes| PlanarImage {
            width: 3,
            height: 1,
            format: Format::I400,
            bytes,
            source_color: ENCODE_COLOR,
        };
        SequenceFrame {
            index: 0,
            play_index: 0,
            sample_index: 0,
            pts: 13,
            duration: 9,
            image: mono(vec![0, 64, 255]),
            premultiplied,
            alpha: Some(mono(vec![0, 128, 255])),
            depth: Some(mono(vec![9, 8, 7])),
        }
    }
    #[test]
    fn association_is_removed_once_and_depth_is_never_alpha() {
        let x = frame(true).into_rgba8().unwrap();
        assert_eq!((x.pts, x.duration), (13, 9));
        assert_eq!(
            x.image.rgba,
            [0, 0, 0, 0, 128, 128, 128, 128, 255, 255, 255, 255]
        );
        assert!(!x.image.premultiplied);
        let mut f = frame(false);
        f.alpha = None;
        let x = f.into_rgba8().unwrap();
        assert_eq!(
            x.image.rgba,
            [0, 0, 0, 255, 64, 64, 64, 255, 255, 255, 255, 255]
        );
    }
    #[test]
    fn limited_range_and_invalid_layout() {
        let mut f = frame(false);
        let a = f.alpha.as_mut().unwrap();
        a.source_color.full_range = false;
        a.bytes = vec![16, 126, 235];
        let x = f.into_rgba8().unwrap();
        assert_eq!(
            x.image.rgba,
            [0, 0, 0, 0, 64, 64, 64, 128, 255, 255, 255, 255]
        );
        let mut f = frame(false);
        f.image.bytes.pop();
        assert!(f.into_rgba8().is_err());
    }
}
