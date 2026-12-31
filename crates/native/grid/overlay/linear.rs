// SPDX-License-Identifier: LGPL-3.0-or-later
//! Accumulate signed linear premultiplied RGB in the requested output
//! primaries. A child stays in this space until its parent has blended it.
use super::{OverlayCanvas, OverlayDecoder};
use crate::{
    HdrPrimaries, HdrRgbaImage, IccTarget, WideFormat, WideImage,
    grid::{GridTiling, Invalid, Limit, Result, Transform},
    hdr::overlay::Signal,
};

// Keep the existing linear output on its four-float canvas. The device
// conversion has another nonlinear curve after unassociation, so retain
// binary64 values until the final RGB16 quantization on that path.
trait Component:
    Copy + std::ops::Sub<Output = Self> + std::ops::Mul<Output = Self> + std::ops::Add<Output = Self>
{
    fn channel(n: f64) -> Self;
}
impl Component for f32 {
    fn channel(n: f64) -> Self {
        n as f32
    }
}
impl Component for f64 {
    fn channel(n: f64) -> Self {
        n
    }
}

struct Canvas<'a, T> {
    signal: Signal<'a>,
    // Coordinates from input placement to the visible canvas. The
    // aperture may precede or follow an orientation on the same item.
    transform: Transform,
    axes: (u32, u32),
    visible: (u32, u32, u32, u32),
    pixels: Vec<[T; 4]>,
}

impl<'a, T: Component> Canvas<'a, T> {
    fn new(d: &OverlayDecoder<'a>, first: Signal<'a>, target: HdrPrimaries) -> Result<Self> {
        let meta = &d.image;
        // An ICC-only canvas declares its own space. Do not read the
        // first layer's NCLX as a second, possibly conflicting declaration.
        let signal = match (meta.item.color, meta.icc_profile) {
            (None, None) => first,
            (color, icc) => Signal {
                color: color.unwrap_or(heif_core::Nclx {
                    primaries: 2,
                    transfer: 2,
                    matrix: 0,
                    full_range: true,
                }),
                icc,
            },
        };
        let [r, g, b, a] = meta.background;
        let background = signal.conversion(target)?.map(
            [r, g, b].map(|v| f64::from(v) / 65535.),
            f64::from(a) / 65535.,
            false,
        );
        let size = (meta.item.width, meta.item.height);
        let ops = if d.process {
            &meta.orientation[..]
        } else {
            &[]
        };
        let transform = Transform::new(ops);
        let tiling = GridTiling::from_parts(
            size,
            (1, 1),
            size,
            ops,
            meta.item.clean_aperture.filter(|_| d.process),
            meta.crop_index,
            transform,
        )?;
        let visible = tiling
            .visible_crop(0, 0)
            .ok_or(Invalid("empty overlay aperture"))?;
        let mut pixels = Vec::new();
        let n = (visible.2 as usize)
            .checked_mul(visible.3 as usize)
            .ok_or(Limit)?;
        pixels.try_reserve_exact(n).map_err(|_| Limit)?;
        pixels.resize(n, background.map(T::channel));
        Ok(Self {
            signal,
            transform,
            axes: (tiling.image_width, tiling.image_height),
            visible,
            pixels,
        })
    }

    fn over(&mut self, x: u32, y: u32, src: [T; 4]) {
        let t = self.transform;
        let (mut x, mut y) = if t.transpose { (y, x) } else { (x, y) };
        if t.flip_x {
            x = self.axes.0 - 1 - x;
        }
        if t.flip_y {
            y = self.axes.1 - 1 - y;
        }
        let (left, top, w, h) = self.visible;
        let (x, y) = (x.wrapping_sub(left), y.wrapping_sub(top));
        if x < w && y < h {
            let dst = &mut self.pixels[(y * w + x) as usize];
            for (v, s) in dst.iter_mut().zip(src) {
                *v = s + *v * (T::channel(1.) - src[3]);
            }
        }
    }
}

impl Canvas<'_, f32> {
    fn finish(self, headroom: f32) -> Result<HdrRgbaImage> {
        let (_, _, width, height) = self.visible;
        let mut bytes =
            heif_pixels::reserve_pixels(self.pixels.len().checked_mul(8).ok_or(Limit)?)?;
        for [r, g, b, a] in self.pixels {
            let scale = if a > 0. { 1. / (a * headroom) } else { 0. };
            for v in [r * scale, g * scale, b * scale, a] {
                bytes.extend_from_slice(&((v * 65535. + 0.5) as u16).to_le_bytes());
            }
        }
        Ok(HdrRgbaImage {
            width,
            height,
            headroom,
            rgba16_le: bytes,
        })
    }
}

impl<'a> OverlayDecoder<'a> {
    /// Composite mixed sRGB, DCI-P3, Display P3 and BT.2020 layers in linear light.
    /// The output is straight linear RGBA16 in `target`. A headroom ratio of
    /// 1 represents SDR white at 65535. Use up to 128 for HDR highlights.
    /// RGB is clipped only when writing the final output. An untagged
    /// background uses the first layer's profile. RGB ICC inputs support
    /// matrix/TRC profiles and A2B0 mft1/mft2 or mAB transforms. An A2B0 transform
    /// requires unspecified NCLX primaries and transfer. Unknown primaries
    /// or transfers are rejected. The original libheif arithmetic remains
    /// available via [Self::decode_rgb] and [Self::decode_wide].
    pub fn compose_linear(
        &self,
        target: HdrPrimaries,
        headroom: f32,
        threads: u32,
    ) -> Result<HdrRgbaImage> {
        if !(1..=64).contains(&threads) {
            return Err(Invalid("thread count"));
        }
        if !(1.0..=128.0).contains(&headroom) {
            return Err(Invalid("overlay headroom"));
        }
        self.linear::<f32>(target, threads)?.finish(headroom)
    }

    /// Composite into a display profile without clipping to the working
    /// RGB gamut or quantizing intermediate canvases. The result uses
    /// straight RGBA16, little endian. RGB is in the supplied device space,
    /// so retain its ICC profile with the output. Zero coverage writes
    /// transparent black even if the device black code is nonzero.
    ///
    /// `headroom` is the target peak relative to reference white, in
    /// 1..=128. The final linear values are divided by this peak before
    /// the display transform. No separate tone curve is imposed.
    pub fn compose_icc16(
        &self,
        target: &IccTarget<'_>,
        headroom: f32,
        threads: u32,
    ) -> Result<WideImage> {
        if !(1..=64).contains(&threads) {
            return Err(Invalid("thread count"));
        }
        if !(1.0..=128.0).contains(&headroom) {
            return Err(Invalid("overlay headroom"));
        }
        let canvas = self.linear::<f64>(HdrPrimaries::Bt2020, threads)?;
        let (_, _, width, height) = canvas.visible;
        let mut bytes =
            heif_pixels::reserve_pixels(canvas.pixels.len().checked_mul(8).ok_or(Limit)?)?;
        let encode = target.bt2020_encoder();
        for [r, g, b, a] in canvas.pixels {
            let alpha = (a * 65535.).round() as u16;
            if alpha == 0 {
                bytes.extend_from_slice(&[0; 8]);
                continue;
            }
            let scale = 1. / (a * f64::from(headroom));
            let rgb = encode([r, g, b].map(|v| v * scale));
            for code in rgb.into_iter().chain([alpha]) {
                bytes.extend_from_slice(&code.to_le_bytes());
            }
        }
        Ok(WideImage {
            width,
            height,
            bytes,
            format: WideFormat::RgbaLe,
            bit_depth: 16,
            source_color: heif_core::Nclx {
                primaries: 2,
                transfer: 2,
                matrix: 0,
                full_range: true,
            },
        })
    }

    fn linear<T: Component>(&self, target: HdrPrimaries, threads: u32) -> Result<Canvas<'a, T>> {
        let meta = &self.image;
        let size = (meta.item.width, meta.item.height);
        let mut canvas = None;
        for layer in &meta.layers {
            if let Some(child) = self.nested.get(&layer.id) {
                let child = child.linear::<T>(target, threads)?;
                if canvas.is_none() {
                    canvas = Some(Canvas::new(self, child.signal, target)?);
                }
                let dst = canvas.as_mut().ok_or(Invalid("overlay canvas"))?;
                let w = child.visible.2 as usize;
                for (i, pixel) in child.pixels.into_iter().enumerate() {
                    let x = i64::from(layer.x) + (i % w) as i64;
                    let y = i64::from(layer.y) + (i / w) as i64;
                    if (0..i64::from(size.0)).contains(&x) && (0..i64::from(size.1)).contains(&y) {
                        dst.over(x as u32, y as u32, pixel);
                    }
                }
                continue;
            }
            let src = self.input(layer.id, threads, None, None)?;
            let mask = meta
                .alpha_id(layer.id)
                .map(|id| self.input(id, threads, None, None))
                .transpose()?;
            let node = self
                .derived
                .get(&layer.id)
                .map(|d| d.image().root())
                .or_else(|| meta.node(layer.id))
                .ok_or(Invalid("overlay layer"))?;
            let signal = Signal {
                color: src.source_color,
                icc: node.icc_profile,
            };
            let conversion = signal.conversion(target)?;
            if canvas.is_none() {
                canvas = Some(Canvas::new(self, signal, target)?);
            }
            let dst = canvas.as_mut().ok_or(Invalid("overlay canvas"))?;
            let prem = meta.premultiplied(layer.id);
            OverlayCanvas::visit_rgb(
                size,
                &src,
                mask.as_ref(),
                (layer.x, layer.y),
                |x, y, c, a| {
                    dst.over(x, y, conversion.map(c, a, prem).map(T::channel));
                },
            )?;
        }
        canvas.ok_or(Invalid("empty overlay"))
    }
}
