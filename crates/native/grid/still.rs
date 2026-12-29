// SPDX-License-Identifier: LGPL-3.0-or-later
//! Stage an independent HEVC picture in the RGB allocation. Keep only the
//! leading strip separate, then expand backwards after the decoder closes.
use super::{Format, Limit, Nclx, Orientation, Output, Planes, PrimaryItem, Result, Transform};
use crate::{aperture::Area, native::Timing, tile_format, with_coded};

pub(crate) fn quarter_turn(
    item: &PrimaryItem<'_>,
    ops: &[Orientation],
) -> Result<Option<Transform>> {
    let layout = Transform::new(ops);
    // Retain ordered planar processing when a crop intervenes, an odd
    // reversal can change chroma phase, or the native format is not I420.
    Ok((layout.transpose
        && item.clean_aperture.is_none()
        && (item.width | item.height) & 1 == 0
        && tile_format(item)? == Format::I420)
        .then_some(layout))
}

pub(crate) fn compact_crop(item: &PrimaryItem<'_>) -> Result<bool> {
    if item.clean_aperture.is_none() {
        return Ok(false);
    }
    let Ok(area) = Area::from_item(item, Format::I420) else {
        return Ok(false);
    };
    // Match the medium-size window used by defer_rgb8 for even surfaces.
    // With an odd aperture the last chroma column or row needs extra space.
    let bytes = (u64::from(area.width) * u64::from(area.height)).saturating_mul(3);
    Ok((area.width | area.height) & 1 != 0
        && (256 * 1024..1024 * 1024).contains(&bytes)
        && tile_format(item)? == Format::I420)
}

pub(crate) fn decode(
    item: PrimaryItem<'_>,
    layout: Transform,
    threads: u32,
    timing: Option<&mut Timing>,
) -> Result<Output> {
    let picture = with_coded(item, threads, timing, |pic| {
        let view = pic.view();
        Staged::new(
            pic,
            view.width() as usize,
            view.height() as usize,
            layout,
            view.source_color(),
        )
    })??;
    picture.expand(false)
}

pub(crate) struct Staged {
    width: usize,
    height: usize,
    rows: usize,
    color: Nclx,
    first: Vec<u8>,
    rgb: Vec<u8>,
}

struct Strip<'a>([(&'a [u8], usize); 3]);

impl Planes for Strip<'_> {
    fn row(&self, plane: usize, row: usize) -> &[u8] {
        let (bytes, pitch) = self.0[plane];
        &bytes[row * pitch..(row + 1) * pitch]
    }
}

impl Staged {
    pub(crate) fn new(
        src: &impl Planes,
        w: usize,
        h: usize,
        layout: Transform,
        color: Nclx,
    ) -> Result<Self> {
        let (width, height) = layout.axes(w, h);
        // An 8x8 transpose needs sixteen luma columns to cover its chroma.
        // Cropped rows only need a copy, so a shorter leading strip suffices.
        let rows = if layout.transpose {
            (64 * 1024 / width).clamp(16, 128) & !15
        } else {
            16
        }
        .min(height);
        let cw = width.div_ceil(2);
        let size = rows * width + 2 * cw * rows.div_ceil(2);
        let mut first = crate::rgba::zeroed_storage(size).ok_or(Limit)?;
        let mut rgb = crate::rgba::zeroed_storage(3 * width * height).ok_or(Limit)?;
        // Only touch the packed prefix while the decoder owns the frame.
        let staged = width * height + 2 * cw * height.div_ceil(2) - size;
        super::stage::populate(&mut rgb[..staged]);
        for y in (0..height).step_by(rows) {
            let n = (height - y).min(rows);
            // One strip of I420 always fits in one strip of RGB, even
            // when its visible width or last row is odd.
            let out = if y == 0 {
                &mut first[..]
            } else {
                let start = (y / rows - 1) * size;
                &mut rgb[start..start + size]
            };
            let (luma, chroma) = out.split_at_mut(width * n);
            let chroma_len = cw * n.div_ceil(2);
            let (u, v) = chroma[..2 * chroma_len].split_at_mut(chroma_len);
            for (plane, dst) in [luma, u, v].into_iter().enumerate() {
                let sub = if plane == 0 { 1 } else { 2 };
                let pitch = width.div_ceil(sub);
                if layout.transpose {
                    let x = (if layout.flip_y { height - y - n } else { y }) / sub;
                    super::rotate::transpose_plane(
                        dst,
                        pitch,
                        0,
                        pitch,
                        layout.flip_x,
                        layout.flip_y,
                        |r| &src.row(plane, r)[x..],
                    );
                } else {
                    for (r, line) in dst.chunks_exact_mut(pitch).enumerate() {
                        line.copy_from_slice(&src.row(plane, y / sub + r)[..pitch]);
                    }
                }
            }
        }
        Ok(Self {
            width,
            height,
            rows,
            color,
            first,
            rgb,
        })
    }

    pub(crate) fn expand(self, avif_matrix: bool) -> Result<Output> {
        let Self {
            width,
            height,
            rows,
            color,
            first,
            mut rgb,
        } = self;
        let stride = 3 * width;
        let cw = width.div_ceil(2);
        // The decoder has now released its planes. Fault in the remaining
        // RGB pages in bulk, then expand without overwriting unread input.
        let staged = width * height + 2 * cw * height.div_ceil(2) - first.len();
        super::stage::populate(&mut rgb[staged..]);
        for y in (0..height).step_by(rows).rev() {
            let n = (height - y).min(rows);
            let (prefix, tail) = rgb.split_at_mut(y * stride);
            let dst = &mut tail[..n * stride];
            let src = if y == 0 {
                &first[..]
            } else {
                &prefix[(y / rows - 1) * first.len()..]
            };
            let (luma, chroma) = src.split_at(width * n);
            let (u, v) = chroma.split_at(cw * n.div_ceil(2));
            let strip = Strip([(luma, width), (u, cw), (v, cw)]);
            let view = crate::PlaneView::new(&strip, width as u32, n as u32, color, Format::I420);
            if avif_matrix && matches!(color.matrix, 10 | 12) {
                dst.copy_from_slice(&view.to_avif_rgb8()?.rgb);
                continue;
            }
            #[cfg(any(
                target_arch = "x86_64",
                all(target_arch = "aarch64", target_endian = "little")
            ))]
            if view.try_write_rgb8_tile(dst, stride)? {
                continue;
            }
            let out = heif_pixels::render(&strip, width as u32, n as u32, color, false)?;
            dst.copy_from_slice(&out.bytes);
        }
        Ok(Output {
            width: width as u32,
            height: height as u32,
            format: Format::I420,
            color,
            bytes: rgb,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use heif_pixels::PlaneView;

    #[test]
    fn quarter_turns_cover_the_last_partial_strip_and_large_strides() {
        for (w, h) in [(18, 46), (802, 1200), (34, 4608)] {
            let size = w * h;
            let data = (0..size * 3 / 2)
                .map(|i| (i * 17 + i / 23) as u8)
                .collect::<Vec<_>>();
            let src = Strip([
                (&data[..size], w),
                (&data[size..], w / 2),
                (&data[size + size / 4..], w / 2),
            ]);
            for full_range in [true, false] {
                let color = Nclx {
                    full_range,
                    ..heif_pixels::ENCODE_COLOR
                };
                let direct = heif_pixels::render(&src, w as u32, h as u32, color, false).unwrap();
                for (flip_x, flip_y) in [(true, false), (false, true), (true, true), (false, false)]
                {
                    let layout = Transform {
                        transpose: true,
                        flip_x,
                        flip_y,
                    };
                    let staged = Staged::new(&src, w, h, layout, color).unwrap();
                    let ptr = staged.rgb.as_ptr();
                    let out = staged.expand(false).unwrap();
                    assert_eq!(out.bytes.as_ptr(), ptr);
                    assert_eq!((out.width, out.height), (h as u32, w as u32));
                    for (i, pixel) in direct.bytes.chunks_exact(3).enumerate() {
                        let (x, y) = (i / w, i % w);
                        let x = if flip_x { h - 1 - x } else { x };
                        let y = if flip_y { w - 1 - y } else { y };
                        let start = 3 * (y * h + x);
                        assert_eq!(pixel, &out.bytes[start..start + 3]);
                    }
                }
            }
        }
    }

    #[test]
    fn staged_prefix_preserves_odd_tails_and_padded_rows() {
        for (w, h) in [
            (1, 1),
            (1, 257),
            (33, 1),
            (451, 461),
            (512, 513),
            (2049, 193),
        ] {
            let pitch = w + 13;
            let pixels: Vec<_> = (0..pitch * h * 3)
                .map(|i| (i * 71 + i / 11) as u8)
                .collect();
            let src = Strip([
                (&pixels, pitch),
                (&pixels[pitch * h..], pitch),
                (&pixels[2 * pitch * h..], pitch),
            ]);
            struct Padded<'a>(&'a Strip<'a>, usize);
            impl Planes for Padded<'_> {
                fn row(&self, plane: usize, row: usize) -> &[u8] {
                    let width = if plane == 0 {
                        self.1
                    } else {
                        self.1.div_ceil(2)
                    };
                    &self.0.row(plane, row)[..width]
                }
            }
            let visible = Padded(&src, w);
            for (primaries, matrix, full_range) in
                [(1, 6, true), (1, 1, false), (9, 10, true), (12, 12, false)]
            {
                let color = Nclx {
                    primaries,
                    transfer: 13,
                    matrix,
                    full_range,
                };
                let expected = PlaneView::new(&visible, w as u32, h as u32, color, Format::I420)
                    .to_avif_rgb8()
                    .unwrap();
                let staged = Staged::new(&visible, w, h, Transform::default(), color).unwrap();
                let ptr = staged.rgb.as_ptr();
                let out = staged.expand(true).unwrap();
                assert_eq!(out.bytes.as_ptr(), ptr);
                assert_eq!((out.width, out.height), (w as u32, h as u32));
                assert!(out.bytes == expected.rgb, "{w}x{h}, {color:?}");
            }
        }
    }
}
