// SPDX-License-Identifier: LGPL-3.0-or-later
//! Route order and costs follow libheif 1.23.7 color-conversion/*.cc
//! (Copyright 2020–2026 Dirk Farin and contributors). Equal-cost routes
//! can quantize at different points. Preserve operation and queue tie order.
use super::{
    ChromaDownsampling as Down, ChromaUpsampling as Up, ColorLayout::*, ColorState as State,
    SequenceColorOptions,
};

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Step {
    Layout,
    Depth,
    ToRgb,
    FromRgb,
    Gray420,
    Bilinear,
    Average,
    #[cfg(heif_sharpyuv)]
    Sharp,
}

#[derive(Clone, Copy)]
struct Node {
    state: State,
    cost: u16,
    prev: Option<usize>,
    step: Step,
}

fn canonical(mut s: State) -> State {
    if s.rgb() || s.layout == Monochrome {
        s.matrix = 6;
        s.full_range = true;
    } else if s.matrix == 2 {
        s.matrix = 6;
    }
    s
}

pub(super) fn plan(
    src: State,
    dst: State,
    opts: SequenceColorOptions,
    allow_wide_depth: bool,
) -> Option<Vec<(Step, State)>> {
    let dst = canonical(dst);
    let mut queue = vec![Node {
        state: canonical(src),
        cost: 0,
        prev: None,
        step: Step::Layout,
    }];
    let mut done = Vec::<Node>::new();
    while let Some((i, _)) = queue.iter().enumerate().min_by_key(|(_, v)| v.cost) {
        let current = queue.swap_remove(i);
        if current.state == dst {
            let mut result = Vec::new();
            let mut node = current;
            while let Some(parent) = node.prev {
                result.push((node.step, node.state));
                node = done[parent];
            }
            result.reverse();
            return Some(result);
        }
        let idx = done.len();
        done.push(current);
        edges(current.state, dst, opts, |state, step, cost| {
            if !allow_wide_depth
                && step == Step::Depth
                && current.state.bit_depth > 8
                && state.bit_depth > 8
            {
                return;
            }
            if done.iter().any(|v| v.state == state) {
                return;
            }
            let next = Node {
                state,
                cost: current.cost + cost,
                prev: Some(idx),
                step,
            };
            if let Some(other) = queue.iter_mut().find(|v| v.state == state) {
                if next.cost < other.cost {
                    *other = next;
                }
            } else {
                queue.push(next);
            }
        });
    }
    None
}

fn edges(s: State, t: State, o: SequenceColorOptions, mut push: impl FnMut(State, Step, u16)) {
    use Step::*;
    let strict = o.only_use_preferred_chroma_algorithm;
    let up = !strict || o.upsampling == Up::Nearest;
    let down = !strict || o.downsampling == Down::Nearest;
    let eight = s.bit_depth == 8;
    let packed = matches!(s.layout, RgbLe | RgbBe);
    let sampled = matches!(s.layout, Ycbcr420 | Ycbcr422);
    let rgb = |layout, alpha| State {
        layout,
        alpha,
        matrix: 6,
        full_range: true,
        ..s
    };
    // Planar RGB and packed RGB. Packing changes which colour operators
    // are available, even if the samples themselves are unchanged.
    if s.layout == PlanarRgb && eight {
        push(rgb(RgbLe, true), Layout, 11);
        push(rgb(RgbLe, false), Layout, 11);
    }
    if s.layout == RgbLe && eight {
        push(rgb(PlanarRgb, t.alpha), Layout, 11);
    }
    if s.layout == Ycbcr444 || sampled && up {
        push(rgb(PlanarRgb, s.alpha), ToRgb, 11);
        if s.layout == Ycbcr420 && s.matrix != 0 {
            if eight && s.full_range {
                if !s.alpha {
                    push(rgb(RgbLe, false), ToRgb, 11);
                }
                push(rgb(RgbLe, true), ToRgb, 11);
            } else if !eight {
                push(rgb(RgbLe, s.alpha), ToRgb, 11);
                push(rgb(RgbBe, s.alpha), ToRgb, 11);
            }
        }
    }
    if s.layout == PlanarRgb && !eight {
        if !s.alpha {
            push(rgb(RgbBe, false), Layout, 11);
        }
        push(rgb(RgbBe, true), Layout, 11);
    }
    if s.layout == Monochrome {
        // Upstream's intermediate neutral 420 has unspecified NCLX.
        push(
            State {
                layout: Ycbcr420,
                matrix: 2,
                ..s
            },
            Gray420,
            6,
        );
        if eight {
            if !s.alpha {
                push(rgb(RgbLe, false), ToRgb, 11);
            }
            push(rgb(RgbLe, true), ToRgb, 11);
        }
    }
    if packed && !eight {
        push(
            rgb(if s.layout == RgbLe { RgbBe } else { RgbLe }, s.alpha),
            Layout,
            11,
        );
        if s.layout == RgbBe {
            push(rgb(PlanarRgb, t.alpha), Layout, 11);
        }
    }
    let output = State {
        bit_depth: s.bit_depth,
        ..t
    };
    let yuv = State {
        layout: if t.layout == PlanarRgb {
            Ycbcr444
        } else {
            t.layout
        },
        ..output
    };
    if matches!(yuv.layout, Ycbcr420 | Ycbcr422 | Ycbcr444) {
        if packed && eight && (yuv.layout == Ycbcr444 || down) && t.matrix != 0 {
            push(yuv, FromRgb, 11);
        }
        if s.layout == PlanarRgb {
            push(
                State {
                    layout: if down { yuv.layout } else { Ycbcr444 },
                    alpha: s.alpha,
                    ..yuv
                },
                FromRgb,
                11,
            );
        }
        if packed && !eight && down && t.layout == Ycbcr420 && t.matrix != 0 && t.full_range {
            push(
                State {
                    alpha: s.alpha,
                    ..yuv
                },
                FromRgb,
                11,
            );
        }
    }
    if packed && eight && t.matrix == 0 && t.full_range {
        push(
            State {
                layout: Ycbcr444,
                ..output
            },
            FromRgb,
            11,
        );
    }
    if !packed {
        if s.alpha && !t.alpha {
            push(State { alpha: false, ..s }, Layout, 1);
        }
        if s.bit_depth != t.bit_depth {
            push(
                State {
                    bit_depth: t.bit_depth,
                    ..s
                },
                Depth,
                11,
            );
        }
    }
    if sampled && s.matrix != 0 && o.upsampling == Up::Bilinear {
        push(
            State {
                layout: Ycbcr444,
                ..s
            },
            Bilinear,
            11,
        );
    }
    if s.layout == Ycbcr444
        && s.matrix != 0
        && matches!(t.layout, Ycbcr420 | Ycbcr422)
        && o.downsampling == Down::Average
    {
        push(
            State {
                layout: t.layout,
                ..s
            },
            Average,
            11,
        );
    }
    #[cfg(heif_sharpyuv)]
    if s.rgb()
        && (eight || !packed || (s.layout == RgbLe) == cfg!(target_endian = "little"))
        && t.layout == Ycbcr420
        && t.matrix != 0
        && (!strict || o.downsampling == Down::SharpYuv)
    {
        push(t, Sharp, 16);
    }
}
