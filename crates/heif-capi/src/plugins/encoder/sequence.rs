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
    display: u32,
    sync: bool,
    bytes: Box<[u8]>,
}

pub(crate) struct Encoding {
    main: Lane,
    alpha: Option<Lane>,
    color: Option<Nclx>,
    premultiplied: bool,
    durations: Vec<u32>,
    total: usize,
    failed: bool,
}

#[derive(Clone, Copy, PartialEq)]
enum Codec {
    Av1,
    Avc,
    Hevc,
    Vvc,
}

// A plugin can buffer different numbers of pictures for the two tracks,
// and it can return them in different decoding orders.
struct Lane {
    session: Option<Arc<Session>>,
    codec: Codec,
    format: heif_pixels::Format,
    params: [Vec<u8>; 5],
    prefix: Vec<u8>,
    seen: Vec<bool>,
    packets: Vec<Packet>,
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
impl Lane {
    fn new(session: &Arc<Session>, format: heif_pixels::Format) -> Result<Self, Error> {
        let codec = match session.table().format {
            1 => Codec::Hevc,
            2 => Codec::Avc,
            4 => Codec::Av1,
            5 => Codec::Vvc,
            _ => return Err(UNSUPPORTED),
        };
        session.callbacks()?;
        let _state = session.state()?;
        if session.active.swap(true, Ordering::AcqRel) {
            return Err(BAD);
        }
        Ok(Self {
            session: Some(session.clone()),
            codec,
            format,
            params: Default::default(),
            prefix: vec![],
            seen: vec![],
            packets: vec![],
        })
    }

    fn push(
        &mut self,
        image: &Image,
        class: i32,
        scale: u32,
        opts: &SequenceOptions,
        total: &mut usize,
    ) -> Result<(), Error> {
        let session = self.session.clone().ok_or(BAD)?;
        let table = session.callbacks()?;
        let state = session.state()?;
        let number = self.seen.len();
        // SAFETY: serialized plugin state. The options, profile and image live
        // through the callbacks, including the first image of each track.
        unsafe {
            if number == 0 {
                check(table.start.ok_or(UNSUPPORTED)?(
                    state.data,
                    image,
                    class,
                    image.extra.duration,
                    scale,
                    opts,
                ))?;
            }
            check(table.frame.ok_or(UNSUPPORTED)?(state.data, image, number))?;
        }
        self.seen.push(false);
        self.receive(table, state.data, total)?;
        Ok(())
    }

    fn rav1e(&self) -> bool {
        self.codec == Codec::Av1
            && self
                .session
                .as_ref()
                .and_then(|s| s.module.encoder.as_ref())
                .is_some_and(|d| d.id.as_ref() == c"rav1e")
    }

    fn finish(&mut self, total: &mut usize) -> Result<(), Error> {
        let Some(session) = self.session.clone() else {
            return Ok(());
        };
        let table = session.callbacks()?;
        let state = session.state()?;
        // The v4 interface can produce just one frame per end call. Require
        // progress until the first empty poll, including a final empty poll.
        loop {
            // SAFETY: same instance as start, exclusively locked for the drain.
            let end = unsafe { table.end.ok_or(UNSUPPORTED)?(state.data) };
            if self.rav1e() {
                // 1.23.7's v4 rav1e adapter queues whole temporal units in one
                // flush. It reports LIMIT_REACHED as the generic codec error
                // *after* the last packet. Accept this only for a complete
                // one-to-one frame map, and never flush the instance twice.
                let terminal = end.code == 8 && end.subcode == 0 && !end.message.is_null()
                    // SAFETY: inspect the callback-owned message before polling.
                    && unsafe { std::ffi::CStr::from_ptr(end.message) } == c"rav1e error";
                if !terminal {
                    check(end)?;
                }
                while self.receive(table, state.data, total)? {}
                if self.packets.len() != self.seen.len() {
                    return Err(if terminal {
                        error(8, 0, c"rav1e error")
                    } else {
                        BAD
                    });
                }
                break;
            }
            check(end)?;
            if self.codec == Codec::Vvc {
                // VVenC completes the drain in one end call, queuing one
                // multipart packet per frame. A second end is invalid.
                while self.receive(table, state.data, total)? {}
                break;
            }
            if !self.receive(table, state.data, total)? {
                break;
            }
        }
        if self.packets.len() != self.seen.len()
            || match self.codec {
                Codec::Av1 => false,
                Codec::Avc => self.params[..2].iter().any(Vec::is_empty) || !self.prefix.is_empty(),
                Codec::Hevc => self.params[..3].iter().any(Vec::is_empty),
                // OPI, DCI and VPS are optional in a single-layer VVC track.
                Codec::Vvc => self.params[3..].iter().any(Vec::is_empty),
            }
        {
            return Err(BAD);
        }
        session.active.store(false, Ordering::Release);
        self.session = None;
        self.seen = vec![];
        Ok(())
    }

    fn receive(&mut self, table: &Complete, state: Void, total: &mut usize) -> Result<bool, Error> {
        let get = table.packet2.ok_or(UNSUPPORTED)?;
        let mut display = None;
        let mut sync = false;
        let mut payload = vec![];
        for count in 0..=4096 {
            let (mut data, mut size, mut number, mut key, mut more) =
                (ptr::null_mut(), 0, usize::MAX, 0, 1);
            // SAFETY: the plugin owns the returned bytes until the next call.
            // v4 AV1 signals sync via key, HEVC/VVC via the VCL NAL type.
            unsafe {
                check(get(
                    state,
                    &mut data,
                    &mut size,
                    &mut number,
                    if self.codec == Codec::Av1 {
                        &mut key
                    } else {
                        ptr::null_mut()
                    },
                    if self.codec == Codec::Av1 {
                        ptr::null_mut()
                    } else {
                        &mut more
                    },
                ))?;
            }
            if data.is_null() {
                break;
            }
            if size <= 0 || count == 4096 || size as usize + payload.len() > 256 << 20 {
                return Err(BAD);
            }
            *total += size as usize + 4;
            if *total > 512 << 20 {
                return Err(Failure::Limit.into());
            }
            // SAFETY: non-null data points at size readable bytes per plugin ABI.
            let bytes = unsafe { std::slice::from_raw_parts(data, size as usize) };
            let picture = if self.codec == Codec::Av1 {
                payload.extend_from_slice(bytes);
                if self.rav1e() || bytes[0] >> 3 & 15 == 6 {
                    more = 0;
                }
                // Upstream libaom omits its key bit on packets returned
                // from end_sequence_encoding. The first independent picture
                // carries the sequence header checked at mux time.
                sync |= (table.keys != 0 && key != 0) || (number == 0 && self.packets.is_empty());
                true
            } else {
                if bytes.len() < 2 {
                    return Err(BAD);
                }
                let (kind, parameters, picture, irap) = if self.codec == Codec::Vvc {
                    let kind = bytes[1] >> 3;
                    (kind, 12..=16, kind <= 11, matches!(kind, 7..=9))
                } else if self.codec == Codec::Avc {
                    let kind = bytes[0] & 31;
                    (kind, 7..=8, matches!(kind, 1 | 5), kind == 5)
                } else {
                    let kind = (bytes[0] >> 1) & 63;
                    (kind, 32..=34, kind <= 31, matches!(kind, 16..=21))
                };
                if parameters.contains(&kind) {
                    let dst = &mut self.params[usize::from(kind - parameters.start())];
                    if bytes.len() > 65535 || (!dst.is_empty() && dst != bytes) {
                        return Err(BAD);
                    }
                    if dst.is_empty() {
                        dst.extend_from_slice(bytes);
                    }
                } else {
                    payload.extend_from_slice(&size.to_be_bytes());
                    payload.extend_from_slice(bytes);
                    sync |= irap;
                }
                picture
            };
            if picture {
                if number >= self.seen.len() || display.is_some_and(|i| i != number) {
                    return Err(BAD);
                }
                display = Some(number);
            }
            if more == 0 {
                break;
            }
        }
        if payload.is_empty() {
            return Ok(false);
        }
        if self.codec == Codec::Avc {
            // x264 returns a separate SPS/PPS/SEI header packet. Only the
            // first VCL NAL supplies the frame number for that prefix.
            if !self.prefix.is_empty() {
                self.prefix.extend_from_slice(&payload);
                payload = std::mem::take(&mut self.prefix);
            }
            if display.is_none() {
                self.prefix = payload;
                return Ok(true);
            }
        }
        let display = display.ok_or(BAD)?;
        let seen = self.seen.get_mut(display).ok_or(BAD)?;
        if *seen {
            return Err(BAD);
        }
        *seen = true;
        // Discard spare capacity after assembling a multi-part packet. A
        // display index fits u32 because the input is capped at 1M frames.
        self.packets.push(Packet {
            display: display as u32,
            sync,
            bytes: payload.into_boxed_slice(),
        });
        Ok(true)
    }

    // Derive the declared profile, tier, level and raster for each track
    // from the plugin bitstream with the native muxers' checks.
    fn config(&self, dimensions: (u16, u16)) -> Result<Vec<u8>, Error> {
        if self.codec == Codec::Av1 {
            heif_avif::plugin_sequence_config(&self.packets.first().ok_or(BAD)?.bytes, self.format)
                .map_err(|_| BAD)
        } else {
            if self.codec == Codec::Avc {
                let config = heif_core::avc::configuration(&self.params[0], &self.params[1], 4)
                    .map_err(Failure::from)?;
                let parsed = heif_core::AvcEntry::parse(&config).map_err(Failure::from)?;
                if parsed.dimensions() != (dimensions.0.into(), dimensions.1.into())
                    || parsed.chroma() != self.format.chroma_id()
                    || parsed.bit_depth() != self.format.bit_depth()
                    || parsed.interlaced()
                {
                    return Err(BAD);
                }
                return Ok(config);
            }
            if self.codec == Codec::Vvc {
                let nals: Vec<_> = self
                    .params
                    .iter()
                    .filter(|p| !p.is_empty())
                    .map(Vec::as_slice)
                    .collect();
                let config = heif_core::vvc::configuration(&nals, 4).map_err(Failure::from)?;
                let parsed = heif_core::VvcEntry::parse(&config).map_err(Failure::from)?;
                if parsed.dimensions() != (dimensions.0.into(), dimensions.1.into())
                    || parsed.chroma() != self.format.chroma_id()
                    || parsed.bit_depth() != self.format.bit_depth()
                {
                    return Err(BAD);
                }
                return Ok(config);
            }
            let mut headers = vec![];
            for p in &self.params[..3] {
                headers.extend_from_slice(&(p.len() as u32).to_be_bytes());
                headers.extend_from_slice(p);
            }
            heif_heic::plugin_sequence_config(
                &headers,
                (dimensions.0.into(), dimensions.1.into()),
                self.format,
            )
            .map_err(|_| BAD)
        }
    }
    fn description<'a>(&self, config: &'a [u8]) -> SequenceConfig<'a> {
        match self.codec {
            Codec::Av1 => SequenceConfig::Avif(config),
            Codec::Avc => SequenceConfig::Avc(config),
            Codec::Hevc => SequenceConfig::Heic(config),
            Codec::Vvc => SequenceConfig::Vvc(config),
        }
    }
}
impl Drop for Lane {
    fn drop(&mut self) {
        if let Some(session) = &self.session {
            session.active.store(false, Ordering::Release);
        }
    }
}

impl Encoding {
    pub(crate) fn submit(
        current: &mut Option<Self>,
        session: &Arc<Session>,
        main: (&Image, heif_pixels::Format),
        alpha: Option<(&Image, heif_pixels::Format)>,
        color: Option<Nclx>,
        scale: u32,
        opts: &SequenceOptions,
    ) -> Result<(), Error> {
        let premultiplied = alpha.is_some() && main.0.premultiplied;
        if current.is_none() {
            *current = Some(Self {
                main: Lane::new(session, main.1)?,
                alpha: alpha
                    .map(|(_, format)| Lane::new(&session.auxiliary()?, format))
                    .transpose()?,
                color,
                premultiplied,
                durations: vec![],
                total: 0,
                failed: false,
            });
        }
        let this = current.as_mut().ok_or(BAD)?;
        if this.failed
            || this
                .main
                .session
                .as_ref()
                .is_none_or(|s| !Arc::ptr_eq(s, session))
            || this.main.format != main.1
            || this.alpha.as_ref().map(|a| a.format) != alpha.map(|(_, f)| f)
            || this.premultiplied != premultiplied
        {
            return Err(BAD);
        }
        if this.durations.len() >= 1_000_000 {
            return Err(Failure::Limit.into());
        }
        // Once a callback advances either side, a failure cannot safely be
        // retried. Never emit a movie containing just the surviving track.
        this.failed = true;
        this.main.push(main.0, 1, scale, opts, &mut this.total)?;
        if let (Some(lane), Some((image, _))) = (&mut this.alpha, alpha) {
            lane.push(image, 2, scale, opts, &mut this.total)?;
        }
        this.durations.push(main.0.extra.duration);
        this.failed = false;
        Ok(())
    }

    pub(crate) fn is_failed(&self) -> bool {
        self.failed
    }

    pub(crate) fn has_alpha(&self) -> bool {
        self.alpha.is_some()
    }

    pub(crate) fn finish(&mut self) -> Result<(), Error> {
        if self.failed {
            return Err(BAD);
        }
        self.failed = true;
        self.main.finish(&mut self.total)?;
        if let Some(alpha) = &mut self.alpha {
            alpha.finish(&mut self.total)?;
        }
        self.failed = false;
        Ok(())
    }

    pub(crate) fn order(&self) -> impl Iterator<Item = usize> + '_ {
        self.main.packets.iter().map(|p| p.display as usize)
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
        for p in &self.main.packets {
            writer
                .push_sample_at(
                    &p.bytes,
                    self.durations[p.display as usize],
                    p.sync,
                    p.display as usize,
                )
                .map_err(Failure::from)?;
        }
        writer.set_premultiplied(self.premultiplied);
        let config = self.main.config(dimensions)?;
        let description = self.main.description(&config);
        let aux_config;
        let alpha_description = if let Some(alpha) = &self.alpha {
            for p in &alpha.packets {
                writer
                    .push_alpha_at(&p.bytes, p.sync, p.display as usize)
                    .map_err(Failure::from)?;
            }
            aux_config = alpha.config(dimensions)?;
            Some(alpha.description(&aux_config))
        } else {
            None
        };
        Ok(writer
            .finish_into(
                mux,
                handler,
                SequenceDescriptions::single(&description),
                alpha_description.as_ref().map(SequenceDescriptions::single),
                None,
            )
            .map_err(Failure::from)?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use heif_core::SequenceMovie;
    use heif_pixels::Format;

    fn track(format: Format, order: [usize; 4]) -> Lane {
        // libaom 64x64 black frames, stripped of the temporal delimiter.
        // A padding OBU carries the display ordinal outside the coded frame.
        let frame: &[u8] = match format {
            Format::I420 => &[
                10, 10, 0, 0, 0, 2, 175, 255, 155, 95, 48, 8, 50, 14, 16, 0, 192, 0, 0, 2, 128, 0,
                0, 10, 5, 119, 100, 128,
            ],
            Format::I400p10 => &[
                10, 10, 0, 0, 0, 2, 175, 255, 155, 95, 61, 64, 50, 12, 16, 0, 192, 0, 0, 10, 0, 0,
                14, 82, 187, 13,
            ],
            _ => unreachable!(),
        };
        assert_eq!(heif_core::av1::coded_pixels(&[], frame).unwrap(), 64 * 64);
        Lane {
            session: None,
            codec: Codec::Av1,
            format,
            params: Default::default(),
            prefix: vec![],
            seen: vec![],
            packets: order
                .into_iter()
                .map(|display| Packet {
                    display: display as u32,
                    sync: display == 0,
                    bytes: [frame, &[0x7a, 1, display as u8]].concat().into(),
                })
                .collect(),
        }
    }

    #[test]
    fn incomplete_sequence_dimensions_are_rejected() {
        let mut lane = track(Format::I420, [0, 3, 1, 2]);
        lane.packets[0].bytes = vec![0x0a, 4, 0, 0, 0, 0, 0x32, 1, 0].into();
        assert!(lane.config((64, 64)).is_err());
    }

    #[test]
    fn independent_orders_share_presentation_intervals() {
        let color = [0, 3, 1, 2];
        let alpha = [0, 2, 1, 3];
        let encoder = Encoding {
            main: track(Format::I420, color),
            alpha: Some(track(Format::I400p10, alpha)),
            color: None,
            premultiplied: true,
            durations: (40..44).collect(),
            total: 0,
            failed: false,
        };
        assert!(encoder.order().eq(color));
        let mut mux = SequenceMuxer::new(1000).unwrap();
        let id = encoder
            .write(
                &mut mux,
                (64, 64),
                1000,
                SequencePlays::Finite(2),
                VisualHandler::Picture,
                None,
            )
            .map_err(|e| e.code)
            .unwrap();
        let file = mux.finish().unwrap();
        let movie = SequenceMovie::parse(&file).unwrap();
        assert!(movie.visual_track(id).unwrap().is_premultiplied());
        for (track, order) in [(id, color), (id + 1, alpha)] {
            let samples = movie.samples(track).unwrap();
            assert_eq!(samples.len(), order.len());
            for (sample, display) in samples.iter().zip(order) {
                assert_eq!(sample.bytes.last(), Some(&(display as u8)));
                assert_eq!(sample.pts, [0, 40, 81, 123][display]);
                assert_eq!(sample.duration, 40 + display as u32);
            }
        }
    }
}
