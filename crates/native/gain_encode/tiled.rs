// SPDX-License-Identifier: LGPL-3.0-or-later
//! Independent base and gain grids. Each worker gathers just its current tile.
use super::*;
use heif_core::{DerivedItem, mux_derived_with_graphs};

type Size = (u32, u32);

#[derive(Clone, Copy)]
pub(super) struct Layout {
    width: usize,
    cols: usize,
    pub count: u32,
    tile: Size,
}

impl Layout {
    pub fn new((w, h): Size, (tw, th): Size) -> Result<Self, EncodeError> {
        if tw < 64 || th < 64 || tw % 2 != 0 || th % 2 != 0 || w % tw != 0 || h % th != 0 {
            return Err(Invalid("ISO tile size"));
        }
        let (cols, rows) = (w / tw, h / th);
        if cols > 256 || rows > 256 || cols * rows > 997 {
            return Err(Limit);
        }
        Ok(Self {
            width: w as usize,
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
        let n = tw as usize * bpp;
        let start = id / self.cols * th as usize * self.width * bpp + id % self.cols * n;
        buf.clear();
        buf.try_reserve_exact(n * th as usize).map_err(|_| Limit)?;
        for row in bytes[start..].chunks(self.width * bpp).take(th as usize) {
            buf.extend_from_slice(&row[..n]);
        }
        Ok(())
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
        opts: IsoEncodeOptions,
        workers: u32,
    ) -> Result<Vec<Vec<u8>>, EncodeError> {
        let (w, h) = self.tile;
        super::super::grid::schedule(self.count, opts.threads, workers, |id, buf, budget| {
            self.gather(id, input.samples, input.metadata.channels as usize, buf)?;
            let tex = if input.metadata.channels == 1 {
                Input::Planar(buf, Format::I400)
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
    tiled: bool,
) -> Vec<DerivedItem<'a>> {
    let mut graph = Vec::with_capacity(packets.len() + 1);
    if tiled {
        graph.push(DerivedItem::Grid {
            size,
            inputs: ids,
            transforms: &[],
        });
    }
    graph.extend(packets.iter().map(|p| DerivedItem::Coded(p)));
    graph
}

pub(super) fn mux(
    base: &[Vec<u8>],
    size: Size,
    gain: &[Vec<u8>],
    input: IsoGainInput<'_>,
    alpha: Option<(&[u8], bool)>,
    opts: IsoEncodeOptions,
) -> Result<Vec<u8>, EncodeError> {
    let ids = |n: usize| (2..n as u32 + 2).collect::<Vec<_>>();
    let base_ids = ids(base.len());
    let gain_ids = ids(gain.len());
    let base = graph(base, &base_ids, size, opts.tile_size.is_some());
    let gain = graph(gain, &gain_ids, (input.width, input.height), true);
    let alpha = alpha.map(|(bytes, prem)| ([DerivedItem::Coded(bytes)], prem));
    mux_derived_with_graphs(
        &base,
        alpha
            .as_ref()
            .map(|(items, prem)| (items.as_slice(), *prem)),
        Some((&gain, &input.metadata, opts.alternate)),
    )
    .map_err(container_error)
}
