// SPDX-License-Identifier: LGPL-3.0-or-later
//! Quantize nonlinear BT.2020 RGB to limited-range 10-bit Y'CbCr.
use super::EncodeError;
use crate::{DecodeError, HdrImage, HdrPrimaries, HdrTransfer};

// Y' = (2627 R' + 6780 G' + 593 B') / 10000. Average the four
// unrounded differences before projecting to Cb and Cr. All numerators
// include their positive range offset, so half steps round up exactly.
#[inline]
fn chroma(sum: i64, divisor: i64) -> u16 {
    let den = 4 * 1023 * divisor;
    ((512 * den + 896 * sum + den / 2) / den) as u16
}

pub(super) fn convert(
    image: &HdrImage,
    source: HdrPrimaries,
    transfer: HdrTransfer,
    associate: Option<super::IsoAlphaInput<'_>>,
    padded_width: u32,
    padded_height: u32,
) -> Result<Vec<u8>, EncodeError> {
    let render = image
        .signal_encoder(source, transfer)
        .map_err(|e| match e {
            DecodeError::Limit => EncodeError::Limit,
            _ => EncodeError::Invalid("linear HDR image"),
        })?;
    let (width, height) = (image.width as usize, image.height as usize);
    let (w, h) = (padded_width as usize, padded_height as usize);
    // The adapter already checked both axes, the even padded
    // dimensions and MAX_PIXELS. Both codecs read native-endian, aligned words.
    let len = 3 * w * h;
    let mut frame = heif_pixels::reserve_pixels(len).map_err(|_| EncodeError::Limit)?;
    if frame.as_ptr().align_offset(2) != 0 {
        return Err(EncodeError::Invalid("planar input alignment"));
    }
    frame.resize(len, 0);
    let (y, uv) = frame.split_at_mut(2 * w * h);
    let (cb, cr) = uv.split_at_mut(w * h / 2);
    let put = |plane: &mut [u8], index: usize, word: u16| {
        plane[2 * index..2 * index + 2].copy_from_slice(&word.to_ne_bytes());
    };
    // One chroma row consumes at most two RGB10 rows. No full-size
    // nonlinear intermediate is retained alongside the x265 input.
    let mut rgb = Vec::new();
    rgb.try_reserve_exact(12 * width)
        .map_err(|_| EncodeError::Limit)?;
    for top in (0..height).step_by(2) {
        rgb.clear();
        rgb.extend_from_slice(&image.rgb16_le[6 * top * width..6 * (top + 2).min(height) * width]);
        render(&mut rgb);
        // Associate the PQ/HLG codes, before chroma averaging. The decoder
        // divides by the same coverage before applying its inverse transfer.
        if let Some(mask) = associate {
            mask.associate::<true>(top * width, &mut rgb);
        }
        for left in (0..width).step_by(2) {
            let (mut sum_cb, mut sum_cr) = (0, 0);
            for row in [top, top + 1] {
                for col in [left, left + 1] {
                    // A partial chroma block repeats the last visible
                    // pixel on each odd axis before subsampling.
                    let src = 6 * ((row.min(height - 1) - top) * width + col.min(width - 1));
                    let [r, g, b] = std::array::from_fn(|c| {
                        let at = src + 2 * c;
                        i64::from(u16::from_le_bytes([rgb[at], rgb[at + 1]]))
                    });
                    let luma = 2627 * r + 6780 * g + 593 * b;
                    let code = 64 + (876 * luma + 5_115_000) / 10_230_000;
                    put(y, row * w + col, code as u16);
                    sum_cb += 10000 * b - luma;
                    sum_cr += 10000 * r - luma;
                }
            }
            let dest = (top / 2) * (w / 2) + left / 2;
            put(cb, dest, chroma(sum_cb, 18814));
            put(cr, dest, chroma(sum_cr, 14746));
        }
    }
    // x265 also requires a minimum storage extent. Replicate the last
    // sample of each *plane* into any additional padding.
    if width < 63 || height < 63 {
        for (plane, sub) in [(y, 1), (cb, 2), (cr, 2)] {
            let pitch = 2 * (w / sub);
            let rows = height.div_ceil(sub);
            let used = 2 * width.div_ceil(sub);
            for row in plane.chunks_exact_mut(pitch).take(rows) {
                let edge = [row[used - 2], row[used - 1]];
                for word in row[used..].chunks_exact_mut(2) {
                    word.copy_from_slice(&edge);
                }
            }
            let last = (rows - 1) * pitch;
            for line in rows..h / sub {
                plane.copy_within(last..last + pitch, line * pitch);
            }
        }
    }
    Ok(frame)
}
