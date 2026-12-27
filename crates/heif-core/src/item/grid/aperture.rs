// SPDX-License-Identifier: LGPL-3.0-or-later
//! Geometry of the clean aperture property in libheif 1.23.7.
use super::{Error, Result};

// Match box.cc's Fraction limits at input and after each arithmetic step.
// Intermediate products of signed 32-bit numerators and positive 31-bit
// denominators, including their sums and differences, fit in i64.
#[derive(Clone, Copy)]
struct Fraction(i64, i64);

impl Fraction {
    fn read(mut n: i64, mut d: i64) -> Result<Self> {
        if i32::try_from(n).is_err() || d <= 0 || d > i64::from(i32::MAX) {
            return Err(Error::Invalid("clap fraction"));
        }
        while d > 65536 || (d > 1 && n.abs() > 65536) {
            n /= 2;
            d /= 2;
        }
        Ok(Self(n, d))
    }

    fn reduced(mut n: i64, mut d: i64) -> Self {
        while i32::try_from(n).is_err() || d > i64::from(i32::MAX) {
            n = (n + n.signum()) / 2;
            d = (d + 1) / 2;
        }
        Self(n, d)
    }

    fn add(self, rhs: Self) -> Self {
        if self.1 == rhs.1 {
            Self::reduced(self.0 + rhs.0, self.1)
        } else {
            Self::reduced(self.0 * rhs.1 + rhs.0 * self.1, self.1 * rhs.1)
        }
    }

    fn round(self) -> i64 {
        (self.0 + self.1 / 2) / self.1
    }
}

fn origin_and_span(frame: u32, size: Fraction, offset: Fraction) -> Result<(Fraction, Fraction)> {
    if frame == 0 || frame > 1 << 31 || size.round() <= 0 {
        return Err(Error::Invalid("clap dimensions"));
    }
    let center = offset.add(Fraction::read(i64::from(frame - 1), 2)?);
    let span = Fraction::reduced(size.0 - size.1, size.1);
    let origin = center.add(Fraction::reduced(-span.0, span.1 * 2));
    Ok((origin, span))
}

fn axis(
    frame: u32,
    size: Fraction,
    offset: Fraction,
    vertical: bool,
    clip: bool,
) -> Result<(i64, u32)> {
    let (origin, span) = origin_and_span(frame, size, offset)?;
    // The horizontal origin truncates toward zero. The vertical origin
    // and both inclusive end points use the reference's nearest rounding.
    let first = if vertical {
        origin.round()
    } else {
        origin.0 / origin.1
    };
    if !clip {
        return Ok((first, size.round() as u32));
    }
    let last = span
        .add(Fraction(first, 1))
        .round()
        .min(i64::from(frame - 1));
    let first = first.max(0);
    if last < first {
        return Err(Error::Invalid("clap outside image"));
    }
    Ok((first, (last - first + 1) as u32))
}

/// Resolve a 32-byte `clap` payload to (left, top, width, height) in pixels.
/// The supplied dimensions are those at the crop's position in association
/// order. Offsets are signed relative to the image centre. Intersect the
/// result with the image bounds and reject an empty intersection.
pub fn grid_crop(width: u32, height: u32, clap: &[u8]) -> Result<(u32, u32, u32, u32)> {
    let (left, top, w, h) = region_crop(width, height, clap, true)?;
    Ok((left as u32, top as u32, w, h))
}

// The libheif region API uses the unclipped origin and rounded nominal size,
// whereas decoded pixels use the intersection with the image.
pub(in crate::item) fn region_crop(
    width: u32,
    height: u32,
    clap: &[u8],
    clip: bool,
) -> Result<(i64, i64, u32, u32)> {
    let [w, h, x, y] = fractions(clap)?;
    let (left, w) = axis(width, w, x, false, clip)?;
    let (top, h) = axis(height, h, y, true, clip)?;
    Ok((left, top, w, h))
}

// Camera getters use the rounded output dimensions as the frame size,
// then subtract the fractional aperture origin, without clipping.
pub(in crate::item) fn camera_crop(clap: &[u8]) -> Result<(f64, f64, u32, u32)> {
    let [w, h, x, y] = fractions(clap)?;
    let axis = |size: Fraction, offset| -> Result<(f64, u32)> {
        let frame = size.round() as u32;
        let (origin, _) = origin_and_span(frame, size, offset)?;
        Ok((origin.0 as f64 / origin.1 as f64, frame))
    };
    let (left, w) = axis(w, x)?;
    let (top, h) = axis(h, y)?;
    Ok((left, top, w, h))
}

fn fractions(clap: &[u8]) -> Result<[Fraction; 4]> {
    if clap.len() != 32 {
        return Err(Error::Invalid("clap size"));
    }
    let word = |i: usize| u32::from_be_bytes(clap[i..i + 4].try_into().unwrap());
    let size = |i| Fraction::read(i64::from(word(i)), i64::from(word(i + 4)));
    let offset = |i| Fraction::read(i64::from(word(i) as i32), i64::from(word(i + 4)));
    Ok([size(0)?, size(8)?, offset(16)?, offset(24)?])
}

#[cfg(test)]
mod upstream_fraction {
    use super::*;

    #[test]
    fn unsigned_fraction_range() {
        let max = i64::from(i32::MAX);
        let f = Fraction::read(max, 2).unwrap();
        assert!((f.0 as f64 / f.1 as f64 - max as f64 / 2.0).abs() < 1.0);
        assert!(Fraction::read(0, 1).is_ok());
        assert!(Fraction::read(max, max).is_ok());
        for (n, d) in [(max + 1, 1), (1, max + 1), (u32::MAX.into(), 2), (1, 0)] {
            assert!(Fraction::read(n, d).is_err());
        }
    }

    #[test]
    fn signed_fraction_range() {
        let (min, max) = (i64::from(i32::MIN), i64::from(i32::MAX));
        let f = Fraction::read(-5, 3).unwrap();
        assert_eq!((f.0, f.1), (-5, 3));
        for (n, d) in [(max, 1), (min, 1), (1, max)] {
            assert!(Fraction::read(n, d).is_ok());
        }
        for (n, d) in [
            (max + 1, 1),
            (min - 1, 1),
            (1, max + 1),
            (1, min - 1),
            (1, 0),
        ] {
            assert!(matches!(
                Fraction::read(n, d),
                Err(Error::Invalid("clap fraction"))
            ));
        }
    }
}
