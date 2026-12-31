// SPDX-License-Identifier: LGPL-3.0-or-later
//! Storage order within one band of a tile. The number of fields that
//! fit in a block depends on the phase of the component cycle, never on
//! the size of the canvas. No table proportional to the width is needed.
use super::*;
use std::ops::Range;

struct Slot {
    plane: usize,
    width: usize,
    // Within a multi-Y group, the repeated luma fields go to adjacent
    // samples in one plane. Every other component advances once per group.
    step: usize,
    within: usize,
}

#[derive(Clone, Copy)]
struct Block {
    count: usize,
    bits: usize,
}

pub(super) struct Row {
    groups: usize,
    slots: Vec<Slot>,
    blocks: Vec<Block>,
}

impl Row {
    pub(super) fn new(
        layout: &Layout,
        planes: Range<usize>,
        width: u32,
        full_width: u32,
    ) -> Result<Self> {
        let (groups, slots) = if layout.interleave == Interleave::MultiY {
            let step = layout.multi_y_order.len() - 2;
            let full = full_width as usize;
            let groups = full.div_ceil(step);
            let mut y = 0;
            let slots = layout
                .field_indices()
                .map(|plane| {
                    if layout.components[plane].is_chroma() {
                        Slot {
                            plane,
                            width: groups,
                            step: 1,
                            within: 0,
                        }
                    } else {
                        let within = y;
                        y += 1;
                        Slot {
                            plane,
                            width: full,
                            step,
                            within,
                        }
                    }
                })
                .collect();
            (groups, slots)
        } else {
            (
                width as usize,
                planes
                    .map(|plane| Slot {
                        plane,
                        width: width as usize,
                        step: 1,
                        within: 0,
                    })
                    .collect::<Vec<_>>(),
            )
        };

        let mut blocks = Vec::new();
        if layout.block_size != 0 {
            let capacity = usize::from(layout.block_size) * 8;
            for first in 0..slots.len() {
                let mut bits = 0;
                let mut count = 0;
                // An explicit pixel stride restarts the next pixel at a
                // block boundary. Otherwise a block may span several pixels.
                while layout.pixel_size == 0 || first + count < slots.len() {
                    let slot = &slots[(first + count) % slots.len()];
                    let depth = usize::from(layout.components[slot.plane].depth);
                    if bits + depth > capacity {
                        break;
                    }
                    bits += depth;
                    count += 1;
                }
                if count == 0 {
                    return Err(BAD);
                }
                blocks.push(Block { count, bits });
            }
        }
        Ok(Self {
            groups,
            slots,
            blocks,
        })
    }

    // Independent pixel compression cannot cut through a shared block.
    pub(super) fn crosses_group(&self) -> bool {
        if self.blocks.is_empty() {
            return false;
        }
        let mut i = 0;
        while i < self.slots.len() {
            i += self.blocks[i].count;
        }
        i != self.slots.len()
    }

    fn block_count(&self, samples: u64) -> u64 {
        let mut visited = vec![None; self.slots.len()];
        let (mut consumed, mut count) = (0u64, 0u64);
        while consumed < samples {
            let phase = (consumed % self.slots.len() as u64) as usize;
            if let Some((prev, blocks)) = visited[phase] {
                let period = consumed - prev;
                let cycles = (samples - consumed) / period;
                count += cycles * (count - blocks);
                consumed += cycles * period;
                if consumed == samples {
                    break;
                }
            } else {
                visited[phase] = Some((consumed, count));
            }
            consumed += self.blocks[phase].count as u64;
            count += 1;
        }
        count
    }

    pub(super) fn size_bits(&self, layout: &Layout) -> Result<u64> {
        let n = self.groups as u64;
        let stride = u64::from(layout.pixel_size) * 8;
        let minimum = if self.blocks.is_empty() {
            let end = |mut pos: u64| {
                for slot in &self.slots {
                    let c = &layout.components[slot.plane];
                    if c.align == 0 {
                        pos += u64::from(c.depth)
                    } else {
                        pos = round(pos, 8) + 8 * u64::from(c.align)
                    }
                }
                pos
            };
            let bits = end(0);
            if stride == 0 {
                // After the first aligned field the phase repeats.
                return Ok(bits + (end(bits) - bits) * (n - 1));
            }
            bits
        } else {
            let capacity = u64::from(layout.block_size) * 8;
            let fields = self.slots.len() as u64;
            if stride == 0 {
                return Ok(self.block_count(fields * n) * capacity);
            }
            self.block_count(fields) * capacity
        };
        if minimum > stride {
            return Err(BAD);
        }
        Ok(stride * n)
    }

    pub(super) fn visit(
        &self,
        layout: &Layout,
        base: usize,
        line: usize,
        sample: &mut impl FnMut(usize, usize, Field<'_>) -> Result<()>,
    ) -> Result<()> {
        let n = self.slots.len();
        let field = |index: usize| &layout.components[self.slots[index % n].plane];
        let mut emit = |index: usize, base: usize, at: usize| {
            let slot = &self.slots[index % n];
            let x = (index / n) * slot.step + slot.within;
            // An incomplete final group still occupies a whole wire group.
            // Ignore its unused Y fields and leave them zero when writing.
            if x >= slot.width {
                return Ok(());
            }
            let c = field(index);
            sample(
                slot.plane,
                (line * slot.width + x) * c.bytes(),
                Field {
                    c,
                    base,
                    at,
                    little: layout.little_endian,
                    reverse: if layout.block_little_endian {
                        usize::from(layout.block_size)
                    } else {
                        0
                    },
                },
            )
        };
        let stride = layout.pixel_size as usize;
        if self.blocks.is_empty() {
            let mut bits = 0;
            for group in 0..self.groups {
                if stride != 0 {
                    bits = group * stride * 8;
                }
                for index in group * n..(group + 1) * n {
                    let c = field(index);
                    let depth = usize::from(c.depth);
                    let at = if c.align == 0 {
                        bits += depth;
                        bits - depth
                    } else {
                        let start = bits.next_multiple_of(8);
                        bits = start + usize::from(c.align) * 8;
                        if layout.little_endian {
                            start
                        } else {
                            bits - depth
                        }
                    };
                    emit(index, base, at)?;
                }
            }
            return Ok(());
        }
        let block_size = usize::from(layout.block_size);
        let mut start = 0;
        let mut offset = 0;
        while start < self.groups * n {
            let block = self.blocks[start % n];
            let count = block.count.min(self.groups * n - start);
            let bits = if count == block.count {
                block.bits
            } else {
                (start..start + count)
                    .map(|i| usize::from(field(i).depth))
                    .sum()
            };
            let mut at = if layout.block_pad_lsb {
                0
            } else {
                block_size * 8 - bits
            };
            for i in 0..count {
                let index = start
                    + if layout.block_reversed {
                        count - i - 1
                    } else {
                        i
                    };
                emit(index, base + offset, at)?;
                at += usize::from(field(index).depth);
            }
            start += count;
            offset += block_size;
            if stride != 0 && start % n == 0 {
                offset = (start / n) * stride;
            }
        }
        Ok(())
    }
}
