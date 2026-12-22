// SPDX-License-Identifier: LGPL-3.0-or-later
use crate::DecodeError::{self, Invalid, Unsupported};
use crate::Format;
use heif_core::PrimaryItem;

#[derive(Clone, Copy, Debug)]
pub(crate) struct Area {
    pub left: u32,
    pub top: u32,
    pub width: u32,
    pub height: u32,
}

// clap offsets are signed fractions relative to the picture centre. Use
// exact arithmetic, including half-pixel offsets for odd output dimensions.
fn axis(frame: u32, size: (u32, u32), offset: (u32, u32)) -> Result<(u32, u32), DecodeError> {
    if size.1 == 0 || offset.1 == 0 || size.0 == 0 {
        return Err(Invalid("clap fraction"));
    }
    if size.0 % size.1 != 0 {
        return Err(Unsupported("fractional aperture"));
    }
    let length = size.0 / size.1;
    let pad = frame.checked_sub(length).ok_or(Invalid("aperture size"))?;
    let numerator = i128::from(pad) * i128::from(offset.1) + 2 * i128::from(offset.0 as i32);
    let denominator = 2 * i128::from(offset.1);
    if numerator < 0 || numerator > i128::from(pad) * denominator {
        return Err(Invalid("aperture position"));
    }
    if numerator % denominator != 0 {
        return Err(Unsupported("fractional aperture"));
    }
    Ok(((numerator / denominator) as u32, length))
}

impl Area {
    pub fn from_item(item: &PrimaryItem<'_>, format: Format) -> Result<Self, DecodeError> {
        let Some(clap) = item.clean_aperture else {
            return Ok(Self {
                left: 0,
                top: 0,
                width: item.width,
                height: item.height,
            });
        };
        if clap.len() != 32 {
            return Err(Invalid("clap size"));
        }
        let word = |at: usize| u32::from_be_bytes(clap[at..at + 4].try_into().unwrap());
        let frac = |at| (word(at), word(at + 4));
        let (left, width) = axis(item.width, frac(0), frac(16))?;
        let (top, height) = axis(item.height, frac(8), frac(24))?;
        // A crop may end between chroma samples, but its origin must
        // coincide with one. 4:2:2 needs only horizontal alignment.
        if left as usize % format.chroma_divisor() != 0
            || top as usize % format.chroma_divisor_y() != 0
        {
            return Err(Unsupported(if format.chroma_divisor_y() == 2 {
                "non-aligned 4:2:0 aperture"
            } else {
                "non-aligned 4:2:2 aperture"
            }));
        }
        Ok(Self {
            left,
            top,
            width,
            height,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn odd_visible_dimensions_and_bounds() {
        assert_eq!(axis(322, (321, 1), ((-1i32) as u32, 2)), Ok((0, 321)));
        assert_eq!(axis(320, (312, 1), (0, 1)), Ok((4, 312)));
        assert!(axis(320, (312, 0), (0, 1)).is_err());
        assert!(axis(320, (312, 1), (5, 1)).is_err());
        assert!(axis(320, (319, 1), (0, 1)).is_err());
        assert_eq!(axis(320, (318, 1), (0, 1)), Ok((1, 318)));
    }
}
