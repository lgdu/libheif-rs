// SPDX-License-Identifier: LGPL-3.0-or-later
use super::{Error, Result};

/// Image and first tile origins in the full-resolution SIZ reference grid.
/// The dimensions exposed by Codestream exclude the leading offset.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct ReferenceGrid {
    pub image: (u32, u32),
    pub tile: (u32, u32),
}

/// Half-open component rectangle, in that component's sample units.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ComponentRect {
    pub origin: (u32, u32),
    pub width: u32,
    pub height: u32,
}

type Size = (u32, u32);

impl ReferenceGrid {
    /// Read just the image and tile origins from SIZ. Use Codestream::parse
    /// to check the complete main header and coding parameters.
    pub fn parse(packet: &[u8]) -> Result<Self> {
        let mut size = super::main_header::siz(&mut super::Reader(packet))?;
        size.take(2)?;
        Ok(Self::read(&mut size)?.0)
    }

    pub(super) fn read(siz: &mut super::Reader<'_>) -> Result<(Self, Size, Size)> {
        let mut point = || Ok::<_, Error>((siz.uint(4)? as u32, siz.uint(4)? as u32));
        let end = point()?;
        let image = point()?;
        let tile_size = point()?;
        let tile = point()?;
        let grid = Self { image, tile };
        if end.0 <= image.0 || end.1 <= image.1 {
            return Err(Error::Invalid("JPEG 2000 dimensions"));
        }
        let size = (end.0 - image.0, end.1 - image.1);
        if grid.tiles(size, tile_size)? > 4096 || u64::from(end.0) * u64::from(end.1) > 64 << 20 {
            return Err(Error::Limit);
        }
        Ok((grid, size, tile_size))
    }

    /// Check that the image starts inside tile (0, 0), including when
    /// the first and last tiles are both only partially populated.
    pub fn tiles(self, size: (u32, u32), tile: (u32, u32)) -> Result<u64> {
        fn count(start: u32, len: u32, first: u32, step: u32) -> Result<u32> {
            if len == 0 || first > start || start - first >= step {
                return Err(Error::Invalid("JPEG 2000 tile geometry"));
            }
            let end = start.checked_add(len).ok_or(Error::Limit)?;
            if step.max(end) > 1 << 20 {
                return Err(Error::Limit);
            }
            Ok((end - first).div_ceil(step))
        }
        let cols = count(self.image.0, size.0, self.tile.0, tile.0)?;
        let rows = count(self.image.1, size.1, self.tile.1, tile.1)?;
        Ok(u64::from(cols) * u64::from(rows))
    }

    /// Map both endpoints separately. Rounding the width alone loses the
    /// sampling phase when the image does not start on a sample boundary.
    pub fn component(
        self,
        size: (u32, u32),
        spacing: (u8, u8),
        discard: u8,
    ) -> Result<ComponentRect> {
        fn axis(start: u32, len: u32, step: u8, discard: u8) -> Result<(u32, u32)> {
            if step == 0 || discard > 32 {
                return Err(Error::Invalid("JPEG 2000 component sampling"));
            }
            let end = start.checked_add(len).ok_or(Error::Limit)?;
            let scale = u64::from(step) << discard;
            let lo = u64::from(start).div_ceil(scale);
            let hi = u64::from(end).div_ceil(scale);
            Ok((lo as u32, (hi - lo) as u32))
        }
        let (x, width) = axis(self.image.0, size.0, spacing.0, discard)?;
        let (y, height) = axis(self.image.1, size.1, spacing.1, discard)?;
        Ok(ComponentRect {
            origin: (x, y),
            width,
            height,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn offset_tiles_and_phase() {
        let grid = ReferenceGrid {
            image: (13, 21),
            tile: (9, 8),
        };
        assert_eq!(grid.tiles((64, 64), (32, 32)), Ok(9));
        assert!(grid.tiles((64, 64), (4, 32)).is_err());
        assert!(grid.tiles((u32::MAX, 64), (32, 32)).is_err());
        let crop = grid.component((65, 63), (2, 2), 0).unwrap();
        assert_eq!((crop.origin, crop.width, crop.height), ((7, 11), 32, 31));
        let half = grid.component((65, 63), (2, 1), 1).unwrap();
        assert_eq!((half.origin, half.width, half.height), ((4, 11), 16, 31));
        assert!(grid.component((65, 63), (0, 1), 0).is_err());
        assert_eq!(grid.component((65, 63), (2, 1), 32).unwrap().width, 0);
        assert!(grid.component((65, 63), (2, 1), 33).is_err());
    }
}
