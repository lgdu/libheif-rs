// SPDX-License-Identifier: LGPL-3.0-or-later
use super::{
    EncodeError, EncodeMode, MAX_PIXELS, encode_lossless_with_threads, encode_with_threads, encoder,
};
use heif_core::{ItemError, mux_alpha};

/// Encode packed RGBA8 as a color picture plus an 8-bit monochrome auxiliary
/// picture. The same quality or lossless setting applies to both. A lossy
/// alpha plane may change even fully transparent or opaque values.
///
/// Match libheif's separate alpha encoder. Color uses one thread. AVIF
/// alpha inherits that budget, while HEIC alpha uses x265's automatic
/// thread settings. Use [`encode_rgba_with_threads`] to bound both passes.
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
    encode_pair(rgba, width, height, mode, premultiplied, None)
}

/// Like [`encode_rgba`] with a budget of 1 to 64 threads for each of the
/// two sequential passes. Explicit HEIC thread settings may change the
/// alpha bitstream because x265 can disable wavefront parallel processing.
pub fn encode_rgba_with_threads(
    rgba: &[u8],
    width: u32,
    height: u32,
    mode: EncodeMode,
    premultiplied: bool,
    threads: u32,
) -> Result<Vec<u8>, EncodeError> {
    if !(1..=64).contains(&threads) {
        return Err(EncodeError::Invalid("thread count"));
    }
    encode_pair(rgba, width, height, mode, premultiplied, Some(threads))
}

fn encode_pair(
    rgba: &[u8],
    width: u32,
    height: u32,
    mode: EncodeMode,
    premultiplied: bool,
    threads: Option<u32>,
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
    let color_threads = threads.unwrap_or(1);
    let color = match mode {
        EncodeMode::Lossy(q) => encode_with_threads(&samples, width, height, q, color_threads),
        EncodeMode::Lossless => {
            encode_lossless_with_threads(&samples, width, height, color_threads)
        }
    }?;
    samples.clear();
    samples.extend(rgba.chunks_exact(4).map(|p| p[3]));
    let alpha = encoder::encode_alpha(&samples, width, height, mode, threads)?;
    drop(samples);
    mux_alpha(&color, &alpha, premultiplied).map_err(|err| match err {
        ItemError::Limit => Limit,
        _ => Packet,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{decode_rgba, decode_rgba_with_threads, encode_lossless};

    #[test]
    fn rejects_bad_rgba_before_encoding() {
        for (width, height, q) in [(0, 1, 80), (1, 1, 101), (2, 1, 80), (u32::MAX, 2, 80)] {
            assert!(encode_rgba(&[1; 4], width, height, EncodeMode::Lossy(q), false).is_err());
        }
        for n in [0, 65] {
            assert!(decode_rgba_with_threads(&[], n).is_err());
            assert_eq!(
                encode_rgba_with_threads(&[0; 4], 1, 1, EncodeMode::Lossless, false, n),
                Err(EncodeError::Invalid("thread count"))
            );
        }
    }

    #[test]
    fn explicit_rgba_budgets_keep_color_and_alpha_lossless() {
        // Three CTU columns and two rows allow WPP when a pool is active.
        let input: Vec<u8> = (0..129 * 97 * 4).map(|n| (n * 23) as u8).collect();
        for threads in [1, 2] {
            let file =
                encode_rgba_with_threads(&input, 129, 97, EncodeMode::Lossless, false, threads)
                    .unwrap();
            let decoded = decode_rgba(&file).unwrap();
            assert!(!decoded.premultiplied);
            assert!(decoded.rgba == input);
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
