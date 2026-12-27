// SPDX-License-Identifier: LGPL-3.0-or-later
use super::{AudioSample, Packets, Writer};

/// Record the space for the final sample tables while validating packets.
/// Even a long track needs no separate chunk, duration or description arrays.
#[derive(Default)]
pub(super) struct Layout {
    durations: usize,
    descriptions: usize,
    sync: usize,
}

impl Layout {
    pub(super) fn observe(&mut self, previous: Option<AudioSample<'_>>, packet: AudioSample<'_>) {
        self.durations += usize::from(previous.is_none_or(|s| s.duration != packet.duration));
        self.descriptions +=
            usize::from(previous.is_none_or(|s| s.description_index != packet.description_index));
        self.sync += usize::from(packet.is_sync);
    }

    // Header bytes are already accounted for in the track overhead.
    pub(super) fn table_bytes(&self, count: usize) -> usize {
        8 * self.durations
            + 12 * self.descriptions
            + 8 * count
            + if self.sync == count { 0 } else { 4 * self.sync }
    }

    /// Each packet forms a single chunk. Reserve the final boxes once,
    /// then fill them together as packets are copied to the media payload.
    pub(super) fn write(
        &self,
        tables: &mut Writer,
        data: &mut Writer,
        packets: &Packets<'_>,
    ) -> usize {
        let count = packets.len();
        let mut timing = reserve(tables, b"stts", self.durations, 8);
        let mut description = reserve(tables, b"stsc", self.descriptions, 12);
        let sizes = reserve(tables, b"stsz", count, 4);
        let stco = tables.0.len();
        let offsets = reserve(tables, b"stco", count, 4);
        let mut sync = (self.sync != count).then(|| reserve(tables, b"stss", self.sync, 4));

        let mut run_start = 0;
        let mut duration = 0;
        let mut index = 0;
        for (i, packet) in packets.iter().enumerate() {
            if duration != packet.duration {
                if i != 0 {
                    tables.patch(timing, i - run_start);
                    timing += 8;
                }
                run_start = i;
                duration = packet.duration;
                tables.patch(timing + 4, duration as usize);
            }
            if index != packet.description_index {
                index = packet.description_index;
                tables.patch(description, i + 1);
                tables.patch(description + 4, 1);
                tables.patch(description + 8, index as usize);
                description += 12;
            }
            tables.patch(sizes + 4 * i, packet.bytes.len());
            tables.patch(offsets + 4 * i, data.0.len());
            if let Some(at) = &mut sync {
                if packet.is_sync {
                    tables.patch(*at, i + 1);
                    *at += 4;
                }
            }
            data.0.extend_from_slice(packet.bytes);
        }
        tables.patch(timing, count - run_start);
        stco
    }
}

fn reserve(out: &mut Writer, kind: &[u8; 4], count: usize, stride: usize) -> usize {
    let start = out.start(kind);
    out.u32(0);
    if kind == b"stsz" {
        out.u32(0); // Explicit sample sizes.
    }
    out.u32(count as u32);
    let offset = out.0.len();
    out.0.resize(offset + count * stride, 0);
    out.end(start);
    offset
}
