// SPDX-License-Identifier: LGPL-3.0-or-later
//! v4 sequence plugins own their latency. Retain only the compressed packets,
//! keyed by input frame number, until the muxer knows all presentation times.
use super::*;
use crate::sequence::SequenceOptions;
use heif_core::{
    Nclx, SequenceConfig, SequenceDescriptions, SequenceMuxer, SequencePlays, SequenceWriter,
    VisualHandler,
};
use std::sync::atomic::Ordering;

struct Packet {
    display: usize,
    sync: bool,
    bytes: Vec<u8>,
}

pub(crate) struct Encoding {
    session: Option<Arc<Session>>,
    av1: bool,
    color: Option<Nclx>,
    format: heif_pixels::Format,
    layout: (u8, u8),
    params: [Vec<u8>; 3],
    times: Vec<(u32, bool)>,
    packets: Vec<Packet>,
    total: usize,
    failed: bool,
}

impl Session {
    fn callbacks(&self) -> Result<&Complete, Error> {
        if self.table().version < 4 {
            return Err(UNSUPPORTED);
        }
        // SAFETY: v4 is the first prefix with all four sequence callbacks.
        let table = unsafe { &*self.module.raw.cast::<Complete>() };
        if table.start.is_none()
            || table.frame.is_none()
            || table.end.is_none()
            || table.packet2.is_none()
        {
            return Err(UNSUPPORTED);
        }
        Ok(table)
    }
}
fn layout(image: &Image) -> Result<(u8, u8), Error> {
    let bits = image.plane(0).ok_or(BAD)?.2 as u8;
    Ok((bits, image.chroma as u8))
}
impl Encoding {
    pub(crate) fn start(
        session: &Arc<Session>,
        image: &Image,
        color: Option<Nclx>,
        format: heif_pixels::Format,
        scale: u32,
        opts: &SequenceOptions,
    ) -> Result<Self, Error> {
        let table = session.callbacks()?;
        let layout = layout(image)?;
        let state = session.state()?;
        if session.active.load(Ordering::Acquire) {
            return Err(BAD);
        }
        // SAFETY: the options, including any profile, and image live for this callback.
        unsafe {
            check(table.start.ok_or(UNSUPPORTED)?(
                state.data,
                image,
                1,
                image.extra.duration,
                scale,
                opts,
            ))?;
        }
        session.active.store(true, Ordering::Release);
        Ok(Self {
            session: Some(session.clone()),
            av1: session.table().format == 4,
            color,
            format,
            layout,
            params: Default::default(),
            times: vec![],
            packets: vec![],
            total: 0,
            failed: false,
        })
    }

    pub(crate) fn push(&mut self, session: &Arc<Session>, image: &Image) -> Result<(), Error> {
        if self.failed
            || !self
                .session
                .as_ref()
                .is_some_and(|a| Arc::ptr_eq(a, session))
            || self.layout != layout(image)?
        {
            return Err(BAD);
        }
        if self.times.len() >= 1_000_000 {
            return Err(Failure::Limit.into());
        }
        let table = session.callbacks()?;
        let state = session.state()?;
        self.failed = true;
        let number = self.times.len();
        // SAFETY: serialized plugin state, and a temporary read-only C image.
        unsafe {
            check(table.frame.ok_or(UNSUPPORTED)?(state.data, image, number))?;
        }
        self.times.push((image.extra.duration, false));
        self.receive(table, state.data)?;
        self.failed = false;
        Ok(())
    }

    pub(crate) fn finish(&mut self) -> Result<(), Error> {
        if self.failed {
            return Err(BAD);
        }
        let Some(session) = self.session.clone() else {
            return Ok(());
        };
        let table = session.callbacks()?;
        let state = session.state()?;
        self.failed = true;
        // The v4 interface can produce just one frame per end call. Require
        // progress until the first empty poll, including a final empty poll.
        loop {
            // SAFETY: same instance as start, exclusively locked for the drain.
            unsafe {
                check(table.end.ok_or(UNSUPPORTED)?(state.data))?;
            }
            if !self.receive(table, state.data)? {
                break;
            }
        }
        if self.packets.len() != self.times.len()
            || (!self.av1 && self.params.iter().any(Vec::is_empty))
        {
            return Err(BAD);
        }
        session.active.store(false, Ordering::Release);
        self.session = None;
        self.failed = false;
        Ok(())
    }

    fn receive(&mut self, table: &Complete, state: Void) -> Result<bool, Error> {
        let get = table.packet2.ok_or(UNSUPPORTED)?;
        let mut packet = Packet {
            display: usize::MAX,
            sync: false,
            bytes: vec![],
        };
        for count in 0..=4096 {
            let (mut data, mut size, mut number, mut key, mut more) =
                (ptr::null_mut(), 0, usize::MAX, 0, 1);
            // SAFETY: the plugin owns the returned bytes until the next call.
            // v4 AV1 signals sync via key, HEVC via the VCL NAL type.
            unsafe {
                check(get(
                    state,
                    &mut data,
                    &mut size,
                    &mut number,
                    if self.av1 { &mut key } else { ptr::null_mut() },
                    if self.av1 { ptr::null_mut() } else { &mut more },
                ))?;
            }
            if data.is_null() {
                break;
            }
            if size <= 0 || count == 4096 || size as usize + packet.bytes.len() > 256 << 20 {
                return Err(BAD);
            }
            self.total += size as usize + 4;
            if self.total > 512 << 20 {
                return Err(Failure::Limit.into());
            }
            // SAFETY: non-null data points at size readable bytes per plugin ABI.
            let bytes = unsafe { std::slice::from_raw_parts(data, size as usize) };
            let picture = if self.av1 {
                packet.bytes.extend_from_slice(bytes);
                if bytes[0] >> 3 & 15 == 6 {
                    more = 0;
                }
                // Upstream libaom omits its key bit on packets returned
                // from end_sequence_encoding. The first independent picture
                // carries the sequence header checked at mux time.
                packet.sync |=
                    (table.keys != 0 && key != 0) || (number == 0 && self.packets.is_empty());
                true
            } else {
                if bytes.len() < 2 {
                    return Err(BAD);
                }
                let kind = (bytes[0] >> 1) & 63;
                if (32..=34).contains(&kind) {
                    let dst = &mut self.params[usize::from(kind - 32)];
                    if bytes.len() > 65535 || (!dst.is_empty() && dst != bytes) {
                        return Err(BAD);
                    }
                    if dst.is_empty() {
                        dst.extend_from_slice(bytes);
                    }
                } else {
                    packet.bytes.extend_from_slice(&size.to_be_bytes());
                    packet.bytes.extend_from_slice(bytes);
                    packet.sync |= matches!(kind, 16..=21);
                }
                kind <= 31
            };
            if picture {
                if number >= self.times.len()
                    || (packet.display != usize::MAX && packet.display != number)
                {
                    return Err(BAD);
                }
                packet.display = number;
            }
            if more == 0 {
                break;
            }
        }
        if packet.bytes.is_empty() {
            return Ok(false);
        }
        let (_, seen) = self.times.get_mut(packet.display).ok_or(BAD)?;
        if *seen {
            return Err(BAD);
        }
        *seen = true;
        self.packets.push(packet);
        Ok(true)
    }

    pub(crate) fn order(&self) -> impl Iterator<Item = usize> + '_ {
        self.packets.iter().map(|p| p.display)
    }

    pub(crate) fn write(
        &self,
        mux: &mut SequenceMuxer,
        dimensions: (u16, u16),
        scale: u32,
        plays: SequencePlays,
        handler: VisualHandler,
        cover: Option<&[u8]>,
    ) -> Result<u32, Error> {
        let mut writer = SequenceWriter::with_optional_color(
            dimensions.0,
            dimensions.1,
            scale,
            plays,
            self.color,
        )
        .map_err(Failure::from)?;
        if let Some(bytes) = cover {
            writer.set_cover(bytes).map_err(Failure::from)?;
        }
        for p in &self.packets {
            writer
                .push_sample_at(&p.bytes, self.times[p.display].0, p.sync, p.display)
                .map_err(Failure::from)?;
        }
        // Derive the declared profile, tier, level and raster from the
        // plugin bitstream through the same checks used by the native muxers.
        let config;
        let description = if self.av1 {
            config = heif_avif::plugin_sequence_config(
                &self.packets.first().ok_or(BAD)?.bytes,
                self.format,
            )
            .map_err(|_| BAD)?;
            SequenceConfig::Avif(&config)
        } else {
            let mut headers = vec![];
            for p in &self.params {
                headers.extend_from_slice(&(p.len() as u32).to_be_bytes());
                headers.extend_from_slice(p);
            }
            config = heif_heic::plugin_sequence_config(
                &headers,
                (dimensions.0.into(), dimensions.1.into()),
                self.format,
            )
            .map_err(|_| BAD)?;
            SequenceConfig::Heic(&config)
        };
        Ok(writer
            .finish_into(
                mux,
                handler,
                SequenceDescriptions::single(&description),
                None,
                None,
            )
            .map_err(Failure::from)?)
    }
}
impl Drop for Encoding {
    fn drop(&mut self) {
        if let Some(session) = &self.session {
            session.active.store(false, Ordering::Release);
        }
    }
}
