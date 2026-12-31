// SPDX-License-Identifier: LGPL-3.0-or-later
use super::*;
use crate::{
    encode::{options::EncodingOptions, pixels},
    encoder::Encoder,
};
use heif_core::{AuxiliaryOptions, MetadataSample, SequenceMuxer, TrackMetadata, VisualHandler};
use heif_pixels::{EncodeMode, PlanarImage, SequenceContentKind, SequenceGop, SequenceProfile};

const ENCODE: Error = error(8, 0, c"Sequence encoding failed");
#[derive(Clone, Copy, Default)]
pub(super) struct Defaults {
    profile: Option<heif_core::Nclx>,
    alpha: bool,
    pub(super) sequence: SequenceProfile,
    conversion: Option<crate::options::Color>,
}
impl Defaults {
    unsafe fn read(p: *const SequenceOptions) -> Result<Self, Error> {
        let mut o = SequenceOptions::default();
        // SAFETY: copy only supported fields, and resolve the borrowed profile immediately.
        unsafe { sample::heif_sequence_encoding_options_copy(&mut o, p) }
        if !(0..=1_000_000).contains(&o.min)
            || !(0..=1_000_000).contains(&o.max)
            || o.max != 0 && o.min > o.max
        {
            return Err(BAD);
        }
        Ok(Self {
            // SAFETY: the encoding profile is readable for this call.
            profile: unsafe { crate::options::output_profile(o.profile)? },
            alpha: o.alpha != 0,
            // pixels::prepare applies NCLX and subsampling before the native
            // encoder consumes the already converted planar frames.
            sequence: SequenceProfile {
                gop_structure: match o.gop {
                    0 => SequenceGop::IntraOnly,
                    1 => SequenceGop::LowDelay,
                    2 => SequenceGop::Unrestricted,
                    _ => return Err(BAD),
                },
                keyframe_distance_min: o.min as u32,
                keyframe_distance_max: o.max as u32,
                save_alpha_channel: o.alpha != 0,
                content_kind: match o.intent {
                    0 => SequenceContentKind::Auto,
                    1 => SequenceContentKind::ImageSequence,
                    2 => SequenceContentKind::Video,
                    _ => return Err(BAD),
                },
                ..Default::default()
            },
            conversion: Some(o.conversion),
        })
    }
}
pub(super) struct Frame {
    image: PlanarImage,
    alpha: Option<PlanarImage>,
    prem: bool,
    format: i32,
    mode: EncodeMode,
    alpha_mode: EncodeMode,
    quantizers: (u32, u32),
    alpha_quantizers: (u32, u32),
    duration: u32,
}
const AUXL: u32 = u32::from_be_bytes(*b"auxl");
impl crate::container::Settings {
    // A callback can inspect the context or another handle of this track.
    // Keep the entry visible, but reject a recursive write to the same slot.
    fn with_plugin<'a>(
        &'a self,
        mut movie: MutexGuard<'a, Movie>,
        slot: usize,
        call: impl FnOnce(&mut Option<crate::plugins::Encoding>) -> Result<(), Error>,
    ) -> Result<MutexGuard<'a, Movie>, Error> {
        let entry = movie.tracks.get_mut(slot).ok_or(BAD)?;
        if entry.encoding {
            return Err(BAD);
        }
        entry.encoding = true;
        let mut plugin = entry.external.take();
        drop(movie);
        let result = call(&mut plugin);
        let mut movie = self.movie();
        let entry = movie.tracks.get_mut(slot).ok_or(BAD)?;
        entry.external = plugin;
        entry.encoding = false;
        result?;
        Ok(movie)
    }
    fn drain<'a>(
        &'a self,
        movie: MutexGuard<'a, Movie>,
        slot: usize,
    ) -> Result<MutexGuard<'a, Movie>, Error> {
        let mut movie = self.with_plugin(movie, slot, |p| p.as_mut().ok_or(BAD)?.finish())?;
        movie.end_visual(slot);
        Ok(movie)
    }
    pub(crate) fn finish_movie(&self, cover: Option<&[u8]>) -> Result<Option<Vec<u8>>, Error> {
        let mut movie = self.movie();
        // Preflight all tracks before draining any of them. A recursive write
        // or a failed frame on another track must not finalize a live encoder.
        if movie
            .tracks
            .iter()
            .any(|t| t.encoding || t.external.as_ref().is_some_and(|p| p.is_failed()))
        {
            return Err(BAD);
        }
        for slot in 0..movie.tracks.len() {
            let t = &movie.tracks[slot];
            if t.external.is_some() && !t.ended {
                movie = self.drain(movie, slot)?;
            }
        }
        if movie
            .tracks
            .iter()
            .any(|e| e.encoding || (e.external.is_some() && !e.ended))
        {
            return Err(BAD);
        }
        movie.finish(cover)
    }
}
impl Movie {
    fn alpha_track(
        &self,
        last_item: u32,
        e: &Entry,
        d: Defaults,
        w: u16,
        h: u16,
    ) -> Result<Entry, Error> {
        Ok(Entry {
            id: self.next_id(last_item)?,
            handler: AUXV,
            defaults: d,
            w,
            h,
            passes: Some(1),
            created: true,
            references: vec![(AUXL, e.id)],
            opts: TrackOptions {
                scale: e.opts.scale,
                ..Default::default()
            },
            ..Default::default()
        })
    }
    fn end_visual(&mut self, slot: usize) {
        let e = &mut self.tracks[slot];
        e.ended = true;
        if e.alpha {
            let id = e.id;
            for aux in &mut self.tracks {
                if aux.handler == AUXV && aux.references.contains(&(AUXL, id)) {
                    aux.ended = true;
                }
            }
        }
    }
    pub(crate) fn reserve_item_ids(
        &self,
        items: &mut crate::encode::Collection,
    ) -> Result<(), Error> {
        if self.unified {
            items.reserve_tracks(self.tracks.iter().filter(|t| t.created).map(|t| t.id))?;
        }
        Ok(())
    }
    fn next_id(&self, last_item: u32) -> Result<u32, Error> {
        if self.tracks.len() >= 32 {
            return Err(Failure::Limit.into());
        }
        use crate::ids::{Ids, Namespace};
        let mut ids = Ids::new(self.unified);
        ids.mark(Namespace::Item, last_item);
        for track in &self.tracks {
            ids.mark(Namespace::Track, track.id);
        }
        ids.next(Namespace::Track)
    }

    fn finish(&mut self, cover: Option<&[u8]>) -> Result<Option<Vec<u8>>, Error> {
        if !self.tracks.iter().any(|t| t.created) {
            return Ok(None);
        }
        let first = self.tracks.first().ok_or(BAD)?;
        let scale = if self.scale == 0 {
            first.opts.scale
        } else {
            self.scale
        };
        if self.unified {
            if let Some(data) = cover {
                // Adding a still after allocating a conflicting track ID
                // cannot silently change the handle's externally visible ID.
                let index = crate::decode::parse_index(data)?;
                let groups = index.pyramids().map_err(Failure::from)?;
                if groups
                    .iter()
                    .any(|g| g.id == 0 || index.item(g.id).is_some())
                    || self
                        .tracks
                        .iter()
                        .any(|t| index.item(t.id).is_some() || groups.iter().any(|g| g.id == t.id))
                {
                    return Err(BAD);
                }
            }
        }
        let visual = self
            .tracks
            .iter()
            .filter(|t| matches!(t.handler, PICT | VIDE));
        let mut mux = if visual.clone().next().is_none() {
            SequenceMuxer::metadata_only(scale)
        } else {
            SequenceMuxer::new(scale)
        }
        .map_err(Failure::from)?;
        let plays = match self.plays {
            Some(0) => SequencePlays::Infinite,
            n => SequencePlays::Finite(n.unwrap_or(1).into()),
        };
        let mut map = std::collections::BTreeMap::new();
        // The muxer accepts the cover only with its first visual track.
        // Translate its private contiguous IDs back on final serialization.
        for t in visual.chain(self.tracks.iter().filter(|t| t.handler == META)) {
            let id = if let Some(uri) = &t.uri {
                let samples: Vec<_> = t
                    .packets
                    .iter()
                    .map(|s| MetadataSample {
                        bytes: &s.bytes,
                        duration: s.extra.duration,
                    })
                    .collect();
                mux.add_uri_track_with_plays(
                    uri.to_str().map_err(|_| BAD)?,
                    t.opts.scale,
                    &samples,
                    plays,
                )
                .map_err(Failure::from)?
            } else if let Some(raw) = &t.raw_video {
                raw.write(
                    &mut mux,
                    t,
                    plays,
                    if map.is_empty() { cover } else { None },
                )?
            } else if let Some(plugin) = &t.external {
                let handler = if t.handler == VIDE {
                    VisualHandler::Video
                } else {
                    VisualHandler::Picture
                };
                plugin.write(
                    &mut mux,
                    (t.w, t.h),
                    t.opts.scale,
                    plays,
                    handler,
                    if map.is_empty() { cover } else { None },
                )?
            } else {
                let f = t.frames.first().ok_or(BAD)?;
                // heif_track_encode_end_of_sequence is optional. We retain the
                // prepared frames and encoder settings, so output can also
                // drain a live track without borrowing the caller's encoder.
                let handler = if t.handler == VIDE {
                    VisualHandler::Video
                } else {
                    VisualHandler::Picture
                };
                macro_rules! write_visual {
                    ($codec:ident $(, $bounds:ident)?) => {{
                        let opts = $codec::SequenceEncodingOptions {
                            timescale: t.opts.scale,
                            plays,
                            color: f.mode,
                            alpha: f.alpha_mode,
                            // with_profile applies the resolved GOP parameters.
                            keyframe_interval: 1,
                            threads: 1,
                        };
                        let mut enc = $codec::SequenceEncoder::with_profile(
                            opts,
                            handler,
                            Some(&t.defaults.sequence),
                        )
                        .map_err(|_| ENCODE)?;
                        $(enc.$bounds(f.quantizers, f.alpha_quantizers).map_err(|_| ENCODE)?;)?
                        if map.is_empty() {
                            if let Some(file) = cover {
                                enc.set_encoded_cover(file).map_err(|_| ENCODE)?
                            }
                        }
                        if f.prem {
                            enc.set_premultiplied(true).map_err(|_| ENCODE)?
                        }
                        for frame in &t.frames {
                            enc.push_frame(&frame.image, frame.alpha.as_ref(), frame.duration)
                                .map_err(|_| ENCODE)?;
                        }
                        enc.finish_into(&mut mux, handler).map_err(|_| ENCODE)?
                    }};
                }
                if f.format == 1 {
                    write_visual!(heif_heic)
                } else {
                    write_visual!(heif_avif, set_aom_quantizers)
                }
            };
            map.insert(t.id, id);
            if t.alpha {
                let aux = self
                    .tracks
                    .iter()
                    .find(|a| a.handler == AUXV && a.references.contains(&(AUXL, t.id)))
                    .ok_or(BAD)?;
                map.insert(aux.id, id + 1);
            }
            let o = &t.opts;
            if o.content.is_some() || o.gimi != 0 || o.timestamps != 0 {
                let meta = TrackMetadata {
                    content_id: o.content.as_ref().map(|s| s.to_string_lossy().into_owned()),
                    clocks: vec![o.clock.map(|c| heif_core::TaiClockInfo {
                        time_uncertainty: c.time_uncertainty,
                        clock_resolution: c.clock_resolution,
                        clock_drift_rate: c.clock_drift_rate,
                        clock_type: c.clock_type,
                    })],
                    samples: if t.samples.is_empty() {
                        vec![]
                    } else if let Some(plugin) = &t.external {
                        plugin.order().map(|i| t.samples[i].clone()).collect()
                    } else {
                        t.samples.clone()
                    },
                    extra: Vec::new(),
                };
                mux.set_track_metadata(
                    id,
                    &meta,
                    AuxiliaryOptions {
                        require_timestamps: o.timestamps == 2,
                        require_content_ids: o.gimi == 2,
                        interleaved: o.interleaved,
                    },
                )
                .map_err(Failure::from)?;
            }
        }
        let mut ids = vec![0; self.tracks.len()];
        for t in &self.tracks {
            let from = *map.get(&t.id).ok_or(BAD)?;
            ids[from as usize - 1] = t.id;
            for &(kind, to) in &t.references {
                if t.handler == AUXV && kind == AUXL {
                    continue; // the visual group already supplied this edge
                }
                mux.add_reference(from, kind.to_be_bytes(), *map.get(&to).ok_or(BAD)?)
                    .map_err(Failure::from)?;
            }
        }
        let duration = mux.movie_duration().ok_or(BAD)?;
        let bytes = mux
            .finish_with_track_ids(&ids, self.unified)
            .map_err(Failure::from)?;
        // Keep mvhd observable on the authoring context after finalization.
        self.scale = scale;
        self.duration = duration;
        for track in &mut self.tracks {
            track.ended = true;
        }
        Ok(Some(bytes))
    }
}
fn add(
    c: Option<&Context>,
    o: Option<&TrackOptions>,
    mut t: Entry,
    out: Option<&mut *mut Track>,
) -> Result<(), Error> {
    let c = c.ok_or(NULL)?;
    let mut out = out;
    put(out.as_deref_mut(), ptr::null_mut());
    t.opts = o.cloned().unwrap_or_default();
    t.opts.content = t.opts.content.filter(|s| !s.is_empty());
    if t.opts.scale == 0 {
        return Err(BAD);
    }
    let last_item = c.settings.notes().last;
    let mut m = c.settings.movie();
    if m.tracks.iter().any(|e| !e.created) {
        return Err(BAD);
    }
    let i = m.tracks.len();
    t.id = m.next_id(last_item)?;
    t.created = true;
    t.passes = Some(1);
    m.tracks.push(t);
    if let Some(out) = out {
        let mut handle = Track::new(c.settings.clone(), i, None);
        handle.budget = Some(c.limits.clone());
        *out = owned(handle);
    }
    Ok(())
}
#[unsafe(no_mangle)]
unsafe extern "C" fn heif_context_add_uri_metadata_sequence_track(
    c: Option<&Context>,
    uri: *const c_char,
    o: Option<&TrackOptions>,
    out: Option<&mut *mut Track>,
) -> Error {
    guarded(|| {
        // SAFETY: URI is a terminated string valid for this call.
        let uri = unsafe { text(uri) }.filter(|s| !s.is_empty()).ok_or(BAD)?;
        add(
            c,
            o,
            Entry {
                handler: META,
                uri: Some(uri),
                entry: u32::from_be_bytes(*b"urim"),
                ..Default::default()
            },
            out,
        )
    })
}
#[unsafe(no_mangle)]
unsafe extern "C" fn heif_context_add_visual_sequence_track(
    c: Option<&Context>,
    w: u16,
    h: u16,
    handler: u32,
    o: Option<&TrackOptions>,
    opts: *const SequenceOptions,
    out: Option<&mut *mut Track>,
) -> Error {
    guarded(|| {
        if !matches!(handler, PICT | VIDE) {
            return Err(BAD);
        }
        // SAFETY: the caller supplies null or a valid versioned options prefix.
        let defaults = unsafe { Defaults::read(opts)? };
        add(
            c,
            o,
            Entry {
                handler,
                w,
                h,
                defaults,
                ..Default::default()
            },
            out,
        )
    })
}
#[unsafe(no_mangle)]
extern "C" fn heif_track_add_reference_to_track(
    t: Option<&Track>,
    kind: u32,
    target: Option<&Track>,
) {
    if let (Some(t), Some(target)) = (t, target) {
        // The reference carries a numeric ID only. Resolve the other handle
        // before locking this movie, including for cross-context calls.
        let to = target.read(|e| e.id);
        let mut m = t.shared.movie();
        if m.tracks[t.slot].id != to && m.tracks.iter().any(|e| e.id == to) {
            let e = &mut m.tracks[t.slot];
            if e.created && e.references.len() < 1024 && !(kind == AUXL && e.handler == AUXV) {
                e.references.push((kind, to))
            }
        }
    }
}
#[unsafe(no_mangle)]
extern "C" fn heif_track_add_raw_sequence_sample(t: Option<&Track>, s: Option<&Sample>) -> Error {
    guarded(|| {
        let t = t.ok_or(NULL)?;
        let s = s.ok_or(NULL)?;
        let mut m = t.shared.movie();
        let e = &mut m.tracks[t.slot];
        if !e.created || e.handler != META || s.extra.duration == 0 || e.packets.len() >= 1_000_000
        {
            return Err(BAD);
        }
        e.samples.push(s.extra.metadata(&e.opts)?);
        e.packets.push(Sample {
            bytes: s.bytes.clone(),
            extra: s.extra.clone(),
        });
        Ok(())
    })
}
#[unsafe(no_mangle)]
unsafe extern "C" fn heif_track_encode_sequence_image(
    t: Option<&Track>,
    image: Option<&Image>,
    encoder: Option<&Encoder>,
    o: *const SequenceOptions,
) -> Error {
    guarded(|| {
        let t = t.ok_or(NULL)?;
        let image = image.ok_or(NULL)?;
        let enc = encoder.ok_or(NULL)?;
        let last_item = t.shared.notes().last;
        let mut m = t.shared.movie();
        let e = &m.tracks[t.slot];
        if !e.created
            || e.encoding
            || e.external.as_ref().is_some_and(|p| p.is_failed())
            || !matches!(e.handler, PICT | VIDE)
            || e.ended
            || image.extra.duration == 0
        {
            return Err(BAD);
        }
        let encoder_id = ptr::from_ref(enc).addr();
        if e.encoder_id.is_some_and(|id| id != encoder_id) {
            return Err(error(5, 0, c"Cannot change encoder during a sequence"));
        }
        if !matches!(enc.format, 1 | 4 | 8)
            && !(matches!(enc.format, 2 | 5) && enc.session.is_some())
        {
            return Err(UNSUPPORTED);
        }
        // The first picture supplies the actual geometry. Both native
        // backends reject resolution changes once encoding has started.
        let size_error = error(
            2,
            0,
            c"All frames of a sequence must have the size of the first frame",
        );
        let w = u16::try_from(image.width).map_err(|_| size_error)?;
        let h = u16::try_from(image.height).map_err(|_| size_error)?;
        if (!e.frames.is_empty() || e.external.is_some() || e.raw_video.is_some())
            && (w, h) != (e.w, e.h)
        {
            return Err(size_error);
        }
        crate::encode::check_hevc_input(image, enc)?;
        let d = if o.is_null() {
            e.defaults
        } else {
            // SAFETY: the options are valid until the end of this function.
            unsafe { Defaults::read(o)? }
        };
        if enc.format == 8 && enc.session.is_none() {
            if !e.frames.is_empty() || e.external.is_some() {
                return Err(BAD);
            }
            let e = &mut m.tracks[t.slot];
            uncv::EncoderTrack::append(e, image, d.profile, t.budget.as_ref().ok_or(BAD)?)?;
            e.encoder_id = Some(encoder_id);
            e.defaults = d;
            e.w = w;
            e.h = h;
            e.entry = u32::from_be_bytes(*b"uncv");
            return Ok(());
        }
        if e.raw_video.is_some() {
            return Err(BAD);
        }
        let options = EncodingOptions {
            save_alpha: d.alpha.into(),
            color_conversion_options: d.conversion.unwrap_or(crate::options::COLOR),
            ..Default::default()
        };
        if let Some(session) = &enc.session {
            if !e.frames.is_empty() {
                return Err(BAD);
            }
            // Avoid an empty SampleMetadata for every frame of a long
            // unannotated stream. Track-wide content IDs need no sample data.
            let extra = (e.opts.gimi != 0 || e.opts.timestamps != 0)
                .then(|| image.extra.metadata(&e.opts))
                .transpose()?;
            let (video, scale) = (e.handler == VIDE, e.opts.scale);
            let first = e.external.is_none();
            let available = m.next_id(last_item);
            let mut last_item = last_item;
            let mut m = t.shared.with_plugin(m, t.slot, |plugin| {
                let mut negotiated = enc.clone();
                negotiated.chroma = session.input_chroma(image)?;
                let (main, alpha) = pixels::prepare(image, &negotiated, &options, d.profile)?;
                if first && alpha.is_some() {
                    // Check capacity before submitting either track.
                    available?;
                }
                let alpha = alpha
                    .map(|plane| {
                        let format = plane.format;
                        crate::plugins::Session::prepare_image(plane, true, image, false)
                            .map(|image| (image, format))
                    })
                    .transpose()?;
                let format = main.format;

                let img = crate::plugins::Session::prepare_image(
                    main,
                    false,
                    image,
                    d.profile.is_some(),
                )?;

                let profile = d.profile.map(|p| crate::options::Profile {
                    color_primaries: p.primaries.into(),
                    transfer_characteristics: p.transfer.into(),
                    matrix_coefficients: p.matrix.into(),
                    full_range_flag: p.full_range.into(),
                    ..Default::default()
                });
                let options = SequenceOptions {
                    profile: profile.as_ref().map_or(ptr::null(), ptr::from_ref),
                    conversion: options.color_conversion_options,
                    gop: d.sequence.gop_structure as i32,
                    min: d.sequence.keyframe_distance_min as i32,
                    max: d.sequence.keyframe_distance_max as i32,
                    alpha: d.alpha.into(),
                    intent: match d.sequence.content_kind {
                        SequenceContentKind::Auto if video => 2,
                        SequenceContentKind::Auto => 1,
                        other => other as i32,
                    },
                    ..Default::default()
                };
                crate::plugins::Encoding::submit(
                    plugin,
                    session,
                    (&img, format),
                    alpha.as_ref().map(|(image, format)| (image, *format)),
                    d.profile.or(image.profiles.nclx),
                    scale,
                    &options,
                )?;
                if first && alpha.is_some() {
                    last_item = t.shared.notes().last;
                }
                Ok(())
            })?;
            let e = &m.tracks[t.slot];
            let aux = if first && e.external.as_ref().is_some_and(|p| p.has_alpha()) {
                // Allocate after callbacks in case one added a different track.
                match m.alpha_track(last_item, e, d, w, h) {
                    Ok(aux) => Some(aux),
                    Err(err) => {
                        // Release both encoders without holding the movie lock.
                        let plugin = m.tracks[t.slot].external.take();
                        drop(m);
                        drop(plugin);
                        return Err(err);
                    }
                }
            } else {
                None
            };
            let e = &mut m.tracks[t.slot];
            if first {
                e.alpha = aux.is_some();
                e.encoder_id = Some(encoder_id);
                e.defaults = d;
                e.w = w;
                e.h = h;
                e.entry = u32::from_be_bytes(match enc.format {
                    1 => *b"hvc1",
                    2 => *b"avc1",
                    5 => *b"vvc1",
                    _ => *b"av01",
                });
            }
            if let Some(extra) = extra {
                e.samples.push(extra);
            }
            if let Some(mut aux) = aux {
                aux.entry = e.entry;
                m.tracks.push(aux);
            }
            return Ok(());
        }
        if e.external.is_some() {
            return Err(BAD);
        }
        let (main, alpha) = pixels::prepare(image, enc, &options, d.profile)?;
        if e.frames
            .first()
            .is_some_and(|f| f.format != enc.format || f.alpha.is_some() != alpha.is_some())
        {
            return Err(error(5, 0, c"Cannot change the sequence pixel layout"));
        }
        if e.frames.first().is_some_and(|f| {
            f.image.format.bit_depth() != main.format.bit_depth()
                || f.alpha
                    .as_ref()
                    .zip(alpha.as_ref())
                    .is_some_and(|(a, b)| a.format.bit_depth() != b.format.bit_depth())
        }) {
            return Err(error(
                8,
                4000,
                c"All frames of a sequence must have the bit depth of the first frame",
            ));
        }
        let size = main.bytes.len() + alpha.as_ref().map_or(0, |a| a.bytes.len());
        if size.saturating_mul(e.frames.len() + 1) > 512 << 20 {
            return Err(Failure::Limit.into());
        }
        let extra = image.extra.metadata(&e.opts)?;
        let aux = if e.frames.is_empty() && alpha.is_some() {
            Some(m.alpha_track(last_item, e, d, w, h)?)
        } else {
            None
        };
        let e = &mut m.tracks[t.slot];
        if e.frames.is_empty() {
            e.defaults = d;
        }
        e.encoder_id = Some(encoder_id);
        e.w = w;
        e.h = h;
        e.samples.push(extra);
        e.alpha = alpha.is_some();
        e.entry = u32::from_be_bytes(if enc.format == 1 { *b"hvc1" } else { *b"av01" });
        e.frames.push(Frame {
            image: main,
            alpha,
            prem: e.alpha && image.premultiplied,
            format: enc.format,
            mode: enc.encode_mode(false),
            alpha_mode: enc.encode_mode(true),
            quantizers: enc.quantizers(false),
            alpha_quantizers: enc.quantizers(true),
            duration: image.extra.duration,
        });
        if let Some(mut aux) = aux {
            aux.entry = e.entry;
            m.tracks.push(aux);
        }
        Ok(())
    })
}
#[unsafe(no_mangle)]
extern "C" fn heif_track_encode_end_of_sequence(
    t: Option<&Track>,
    encoder: Option<&Encoder>,
) -> Error {
    guarded(|| {
        let t = t.ok_or(NULL)?;
        let mut m = t.shared.movie();
        let e = &mut m.tracks[t.slot];
        if e.raw_video.is_some() {
            let enc = encoder.ok_or(NULL)?;
            if e.encoder_id != Some(ptr::from_ref(enc).addr()) || enc.format != 8 {
                return Err(BAD);
            }
            m.end_visual(t.slot);
            return Ok(());
        }
        if e.external.is_some() {
            let enc = encoder.ok_or(NULL)?;
            if e.encoder_id != Some(ptr::from_ref(enc).addr()) {
                return Err(BAD);
            }
            drop(t.shared.drain(m, t.slot)?);
            return Ok(());
        }
        if !e.created
            || e.frames
                .first()
                .is_none_or(|f| encoder.is_none_or(|a| a.format != f.format))
        {
            return Err(BAD);
        }
        m.end_visual(t.slot);
        Ok(())
    })
}
