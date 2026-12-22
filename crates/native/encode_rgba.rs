// SPDX-License-Identifier: LGPL-3.0-or-later
use super::{EncodeError, EncodeMode, MAX_PIXELS, encode, encode_lossless, encoder};
use heif_core::{ItemError, mux_alpha};

/// Encode packed RGBA8 as a color picture plus an 8-bit monochrome auxiliary
/// picture. The same quality or lossless setting applies to both. Each codec
/// runs sequentially with a budget of one thread. A lossy alpha plane may
/// change even fully transparent or opaque values.
///
/// Set `premultiplied` only if RGB has already been multiplied by alpha.
/// The flag is stored in the file without changing the input samples.
pub fn encode_rgba(
    rgba: &[u8],
    width: u32,
    height: u32,
    mode: EncodeMode,
    premultiplied: bool,
) -> Result<Vec<u8>, EncodeError> {
    use EncodeError::*;
    if width == 0 || height == 0 {
        return Err(Invalid("dimensions"));
    }
    if width > 65535 || height > 65535 || width * height > MAX_PIXELS {
        return Err(Limit);
    }
    if matches!(mode, EncodeMode::Lossy(101..)) {
        return Err(Invalid("quality"));
    }
    let count = (width * height) as usize;
    if rgba.len() != count * 4 {
        return Err(Invalid("RGBA8 buffer length"));
    }

    // Reuse the packed RGB allocation for the alpha plane after color coding.
    let mut samples = Vec::new();
    samples.try_reserve_exact(count * 3).map_err(|_| Limit)?;
    for pixel in rgba.chunks_exact(4) {
        samples.extend_from_slice(&pixel[..3]);
    }
    let color = match mode {
        EncodeMode::Lossy(q) => encode(&samples, width, height, q),
        EncodeMode::Lossless => encode_lossless(&samples, width, height),
    }?;
    samples.clear();
    samples.extend(rgba.chunks_exact(4).map(|p| p[3]));
    let alpha = encoder::encode_alpha(&samples, width, height, mode)?;
    drop(samples);
    mux_alpha(&color, &alpha, premultiplied).map_err(|err| match err {
        ItemError::Limit => Limit,
        _ => Packet,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{decode_rgba, decode_rgba_with_threads};

    #[test]
    fn rejects_bad_rgba_before_encoding() {
        for (width, height, q) in [(0, 1, 80), (1, 1, 101), (2, 1, 80), (u32::MAX, 2, 80)] {
            assert!(encode_rgba(&[1; 4], width, height, EncodeMode::Lossy(q), false).is_err());
        }
        for n in [0, 65] {
            assert!(decode_rgba_with_threads(&[], n).is_err());
        }
    }

    #[test]
    fn opaque_and_transparent_lossless_round_trip() {
        let input: Vec<_> = (0..65 * 67)
            .flat_map(|i| [0, (i % 97) as u8, 0, (i % 159 + 97) as u8])
            .collect();
        let rgb: Vec<_> = input
            .chunks_exact(4)
            .flat_map(|p| p[..3].iter().copied())
            .collect();
        let opaque = encode_lossless(&rgb, 65, 67).unwrap();
        let image = decode_rgba(&opaque).unwrap();
        assert!(!image.premultiplied);
        assert!(
            image
                .rgba
                .chunks_exact(4)
                .zip(input.chunks_exact(4))
                .all(|(p, q)| p[..3] == q[..3] && p[3] == 255)
        );
        let mut data = encode_rgba(&input, 65, 67, EncodeMode::Lossless, true).unwrap();
        let image = decode_rgba_with_threads(&data, 2).unwrap();
        assert!(image.premultiplied);
        assert!(input == image.rgba);
        let pos = data.windows(4).position(|b| b == b"auxC").unwrap();
        data[pos + 8] ^= 1;
        assert!(decode_rgba(&data).is_err());
    }
}
