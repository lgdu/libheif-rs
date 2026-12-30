// SPDX-License-Identifier: LGPL-3.0-or-later
//! Independent base and gain grids. Each worker gathers just its current tile.
use super::*;
use heif_core::{DerivedItem, mux_derived_with_presentation};

type Size = (u32, u32);

#[derive(Clone, Copy)]
pub(super) struct Layout {
    canvas: Size,
    cols: usize,
    pub count: u32,
    tile: Size,
}

impl Layout {
    pub fn new((w, h): Size, (tw, th): Size) -> Result<Self, EncodeError> {
        if tw < 64 || th < 64 || tw % 2 != 0 || th % 2 != 0 {
            return Err(Invalid("ISO tile size"));
        }
        storage_dimensions(tw, th)?;
        let (cols, rows) = (w.div_ceil(tw), h.div_ceil(th));
        if cols > 256 || rows > 256 || cols * rows > 997 {
            return Err(Limit);
        }
        Ok(Self {
            canvas: (w, h),
            cols: cols as usize,
            count: cols * rows,
            tile: (tw, th),
        })
    }

    fn gather(
        &self,
        id: usize,
        bytes: &[u8],
        bpp: usize,
        buf: &mut Vec<u8>,
    ) -> Result<(), EncodeError> {
        let (tw, th) = self.tile;
        let origin = ((id % self.cols) as u32 * tw, (id / self.cols) as u32 * th);
        buf.clear();
        buf.try_reserve_exact(tw as usize * th as usize * bpp)
            .map_err(|_| Limit)?;
        super::super::grid::append_rect(buf, bytes, self.canvas, origin, self.tile, bpp);
        Ok(())
    }

    pub fn coverage(
        self,
        input: IsoAlphaInput<'_>,
        format: Format,
        opts: AlphaOptions,
        workers: u32,
    ) -> Result<Vec<Vec<u8>>, EncodeError> {
        let (w, h) = self.tile;
        super::super::grid::schedule(
            self.count,
            opts.threads.unwrap_or(1),
            workers,
            |id, buf, budget| {
                self.gather(id, input.samples, format.bytes_per_sample(), buf)?;
                super::super::encode_alpha(
                    buf,
                    w,
                    h,
                    format,
                    AlphaOptions {
                        threads: Some(budget),
                        ..opts
                    },
                    None,
                )
            },
        )
    }

    pub fn hdr(
        self,
        image: &HdrImage,
        signal: (HdrPrimaries, HdrTransfer),
        mask: Option<IsoAlphaInput<'_>>,
        opts: IsoEncodeOptions,
        workers: u32,
    ) -> Result<Vec<Vec<u8>>, EncodeError> {
        let (width, height) = self.tile;
        if image.rgb16_le.len() != 6 * image.width as usize * image.height as usize {
            return Err(Invalid("linear HDR image"));
        }
        super::super::grid::schedule(self.count, opts.threads, workers, |id, buf, budget| {
            self.gather(id, &image.rgb16_le, 6, buf)?;
            let mut samples = Vec::new();
            let mask = if let Some(a) = mask {
                self.gather(
                    id,
                    a.samples,
                    if a.bit_depth == 8 { 1 } else { 2 },
                    &mut samples,
                )?;
                Some(IsoAlphaInput {
                    samples: &samples,
                    ..a
                })
            } else {
                None
            };
            let tile = HdrImage {
                width,
                height,
                headroom: image.headroom,
                rgb16_le: std::mem::take(buf),
            };
            let packet = encode_input(
                Input::Hdr(&tile, signal.0, signal.1, mask),
                width,
                height,
                opts.base,
                budget,
                None,
            );
            *buf = tile.rgb16_le;
            packet
        })
    }

    pub fn gain(
        self,
        input: IsoGainInput<'_>,
        wide: bool,
        opts: IsoEncodeOptions,
        workers: u32,
    ) -> Result<Vec<Vec<u8>>, EncodeError> {
        let (w, h) = self.tile;
        super::super::grid::schedule(self.count, opts.threads, workers, |id, buf, budget| {
            let bpp = if wide {
                6
            } else {
                input.metadata.channels as usize
            };
            self.gather(id, input.samples, bpp, buf)?;
            let planar;
            let tex = if wide {
                Input::Rgb10(buf)
            } else if input.metadata.channels == 1 {
                Input::Planar(buf, Format::I400)
            } else if super::super::grid::requires_444(self.canvas)
                && matches!(opts.gain, EncodeMode::Lossy(_))
            {
                planar = heif_pixels::packed_to_i444(buf, w, h, false).map_err(|_| Limit)?;
                Input::Planar(&planar, Format::I444)
            } else {
                Input::Rgb(buf)
            };
            encode_input(tex, w, h, opts.gain, budget, None)
        })
    }
}

fn graph<'a>(
    packets: &'a [Vec<u8>],
    ids: &'a [u32],
    size: Size,
    transforms: Option<&'a [GridTransform]>,
) -> Vec<DerivedItem<'a>> {
    let mut graph = Vec::with_capacity(packets.len() + 1);
    if let Some(transforms) = transforms {
        graph.push(DerivedItem::Grid {
            size,
            inputs: ids,
            transforms,
        });
    }
    graph.extend(packets.iter().map(|p| DerivedItem::Coded(p)));
    graph
}

pub(super) struct Mask<'a> {
    pub packets: &'a [Vec<u8>],
    pub size: Size,
    pub transforms: Option<&'a [GridTransform]>,
    pub premultiplied: bool,
}

pub(super) fn mux(
    base: &[Vec<u8>],
    size: Size,
    gain: &[Vec<u8>],
    input: IsoGainInput<'_>,
    alpha: Option<Mask<'_>>,
    (opts, grids): (IsoEncodeOptions, IsoGridOptions<'_>),
    presentation: IsoPresentation<'_>,
) -> Result<Vec<u8>, EncodeError> {
    let ids = |n: usize| (2..n as u32 + 2).collect::<Vec<_>>();
    let base_ids = ids(base.len());
    let gain_ids = ids(gain.len());
    let alpha_ids = ids(alpha.as_ref().map_or(0, |a| a.packets.len()));
    let base = graph(
        base,
        &base_ids,
        size,
        opts.tile_size.map(|_| grids.base_transforms),
    );
    let gain = graph(
        gain,
        &gain_ids,
        (input.width, input.height),
        Some(grids.gain_transforms),
    );
    let alpha = alpha.map(|a| {
        (
            graph(a.packets, &alpha_ids, a.size, a.transforms),
            a.premultiplied,
            size != a.size || a.transforms.unwrap_or_default() != grids.base_transforms,
        )
    });
    if let Some((items, prem, true)) = &alpha {
        return heif_core::mux_derived_with_scaled_alpha(
            &base,
            (items, *prem),
            (&gain, &input.metadata, opts.alternate),
            presentation,
        )
        .map_err(container_error);
    }
    mux_derived_with_presentation(
        &base,
        alpha
            .as_ref()
            .map(|(items, prem, _)| (items.as_slice(), *prem)),
        (&gain, &input.metadata, opts.alternate),
        presentation,
    )
    .map_err(container_error)
}
