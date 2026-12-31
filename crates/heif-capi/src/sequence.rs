// SPDX-License-Identifier: LGPL-3.0-or-later
//! C track objects retain the movie independently of their originating context.
use crate::{
    Error, Failure, NULL, UNSUPPORTED,
    context::Context,
    error,
    ffi::*,
    guarded,
    image::Image,
    metadata::{ClockInfo, Timestamp},
};
use heif_core::{DecodePackets, SampleMetadata, SequenceMovie, SequencePlays};
use std::{
    ffi::{CString, c_char},
    ptr,
    sync::{Arc, Mutex, MutexGuard},
};
mod plugin;
mod profile;
mod reader;
mod uncv;
pub(crate) use uncv::ReaderTrack;
mod sample;
mod write;
pub(crate) use sample::ImageExtra;
pub(crate) use sample::SequenceOptions;
use sample::{Sample, TrackOptions};

#[derive(Default)]
pub(crate) struct Movie {
    pub(crate) _tables: Option<crate::limits::Reservation>,
    pub(crate) _reader_index: Option<crate::limits::Reservation>,
    pub(crate) unified: bool,
    default_id: Option<u32>,
    scale: u32,
    duration: u64,
    plays: Option<u32>,
    tracks: Vec<Entry>,
    input: Option<Arc<Vec<u8>>>,
}
#[derive(Default)]
struct Cursor {
    emitted: u32,
    plugin: Option<Box<plugin::Playback>>,
    native: Option<Box<reader::Playback>>,
}
#[derive(Default)]
struct Entry {
    id: u32,
    handler: u32,
    entry: u32,
    w: u16,
    h: u16,
    passes: Option<u32>,
    // Handles for the same track share one read position, including raw
    // samples. The per-handle decoder can resume from an absolute index.
    cursor: Arc<Mutex<Cursor>>,
    alpha: bool,
    auxiliary: Option<CString>,
    uri: Option<CString>,
    opts: TrackOptions,
    references: Vec<(u32, u32)>,
    aux_types: Vec<[u32; 2]>,
    samples: Vec<SampleMetadata>,
    invalid_aux: bool,
    created: bool,
    defaults: write::Defaults,
    // Identity only, never dereferenced. Upstream binds an active
    // sequence to one encoder instance until the track is drained.
    encoder_id: Option<usize>,
    frames: Vec<write::Frame>,
    raw_video: Option<Box<uncv::EncoderTrack>>,
    external: Option<crate::plugins::Encoding>,
    encoding: bool,
    packets: Vec<Sample>,
    ended: bool,
}
impl Entry {
    fn first_description(&self) -> u32 {
        if !self.created {
            return self.entry;
        }
        // Uncompressed and all-intra x265 have a description immediately.
        // Buffered encoders publish theirs when the track drains.
        let pending = if self.handler == META {
            self.packets.is_empty()
        } else {
            !self.ended
                && self.raw_video.is_none()
                && (self.entry == u32::from_be_bytes(*b"av01")
                    || self.defaults.sequence.gop_structure != heif_pixels::SequenceGop::IntraOnly)
        };
        if pending { 0 } else { self.entry }
    }
}
type Shared = Arc<crate::container::Settings>;
impl crate::container::Settings {
    pub(crate) fn movie(&self) -> MutexGuard<'_, Movie> {
        self.tracks
            .get_or_init(Default::default)
            .lock()
            .unwrap_or_else(|e| e.into_inner())
    }
}
const PICT: u32 = u32::from_be_bytes(*b"pict");
const VIDE: u32 = u32::from_be_bytes(*b"vide");
const META: u32 = u32::from_be_bytes(*b"meta");
const AUXV: u32 = u32::from_be_bytes(*b"auxv");
fn cs(s: &str) -> Option<CString> {
    CString::new(s).ok()
}
impl Movie {
    pub(crate) fn load(
        &mut self,
        movie: &SequenceMovie<'_>,
        index: Option<&heif_core::ReaderPacketIndex>,
    ) -> Result<(), Error> {
        self.scale = movie.timescale;
        self.duration = movie.duration;
        for t in movie.tracks() {
            let handler = u32::from_be_bytes(t.handler);
            if !matches!(handler, PICT | VIDE | AUXV | META) {
                continue;
            }
            // libheif enumerates by numeric ID but resolves ID zero in
            // file order, before the track map is sorted.
            if matches!(handler, PICT | VIDE) {
                self.default_id.get_or_insert(t.id);
            }
            let types = t.auxiliary_types();
            let mut invalid_aux = types.is_err();
            let auxiliary = types.unwrap_or_default();
            let meta = if auxiliary.is_empty() {
                movie.track_header_metadata(t.id).unwrap_or_default()
            } else {
                let result = movie.track_metadata(t.id);
                invalid_aux |= result.is_err();
                result.unwrap_or_default()
            };
            let entry = t.descriptions().first();
            let mut e = Entry {
                id: t.id,
                handler,
                entry: entry.map_or(0, |a| u32::from_be_bytes(a.kind)),
                w: t.width as u16,
                h: t.height as u16,
                passes: t
                    .libheif_passes(movie.timescale, movie.duration)
                    .map_err(Failure::from)?,
                ended: true,
                uri: entry.and_then(|e| e.uri).and_then(cs),
                opts: TrackOptions {
                    scale: t.timescale,
                    content: meta.content_id.as_deref().and_then(cs),
                    clock: meta.clocks.first().copied().flatten().map(|v| ClockInfo {
                        version: 1,
                        time_uncertainty: v.time_uncertainty,
                        clock_resolution: v.clock_resolution,
                        clock_drift_rate: v.clock_drift_rate,
                        clock_type: v.clock_type,
                    }),
                    ..Default::default()
                },
                references: t
                    .references()
                    .iter()
                    .map(|r| (u32::from_be_bytes(r.kind), r.target))
                    .collect(),
                aux_types: auxiliary
                    .into_iter()
                    .map(|(kind, n)| [u32::from_be_bytes(kind), n])
                    .collect(),
                samples: meta.samples,
                invalid_aux,
                ..Default::default()
            };
            // Dimensions already come from tkhd. Only a related visual
            // group needs the full alignment and auxiliary type checks.
            if handler == AUXV || movie.referring_tracks(t.id, *b"auxl").next().is_some() {
                let visual = match index {
                    Some(index) => index.timing_view(movie, t.id),
                    None => movie.media_track(t.id),
                };
                if let Ok(v) = visual {
                    e.alpha = v.alpha_track().is_some();
                    e.auxiliary = v.auxiliary_urn().and_then(cs);
                }
            }
            self.tracks.push(e)
        }
        self.tracks.sort_by_key(|e| e.id);
        Ok(())
    }
    fn select(&self, id: u32) -> Option<usize> {
        let id = if id == 0 {
            self.default_id.unwrap_or(0)
        } else {
            id
        };
        if id != 0 {
            return self.tracks.iter().position(|e| e.id == id);
        }
        self.tracks
            .iter()
            .position(|e| matches!(e.handler, PICT | VIDE))
            .or((!self.tracks.is_empty()).then_some(0))
    }
}

// Only this private owner constructs the cursor. It drops the decoder before
// releasing the last possible reference to its immutable, non-moving buffer.
struct Track {
    decoder: Option<heif_sequence::SequenceDecoder<'static>>,
    // The shared ordinal can advance on a different handle. Each reader
    // catches up without rebuilding its index until an actual wraparound.
    raw: Option<(usize, DecodePackets<'static>)>,
    data: Option<Arc<Vec<u8>>>,
    reader: Option<Arc<crate::reader::Stream>>,
    shared: Shared,
    slot: usize,
    limits: crate::limits::Limits,
    budget: Option<Arc<crate::limits::Budget>>,
    cap: u32,
    clock: std::sync::OnceLock<Option<ClockInfo>>,
}
impl Track {
    fn new(shared: Shared, slot: usize, data: Option<Arc<Vec<u8>>>) -> Self {
        Self {
            shared,
            slot,
            data,
            reader: None,
            decoder: None,
            raw: None,
            limits: Default::default(),
            budget: None,
            cap: u32::MAX,
            clock: Default::default(),
        }
    }
    fn read<T>(&self, f: impl FnOnce(&Entry) -> T) -> T {
        f(&self.shared.movie().tracks[self.slot])
    }
    fn position(&self, emitted: u32, count: usize, once: bool) -> Result<usize, Error> {
        self.position_with_passes(emitted, count, once, self.read(|e| e.passes.unwrap_or(1)))
    }
    fn position_with_passes(
        &self,
        emitted: u32,
        count: usize,
        once: bool,
        passes: u32,
    ) -> Result<usize, Error> {
        if count == 0
            || emitted >= self.cap
            || emitted as usize / count >= (if once { passes.min(1) } else { passes }) as usize
        {
            return Err(END);
        }
        Ok(emitted as usize % count)
    }
    fn refs(&self, kind: u32) -> Vec<u32> {
        self.read(|e| {
            e.references
                .iter()
                .filter_map(|&(a, b)| (a == kind).then_some(b))
                .collect()
        })
    }
    fn kinds(&self) -> Vec<u32> {
        self.read(|e| {
            let mut v = Vec::new();
            for &(a, _) in &e.references {
                if !v.contains(&a) {
                    v.push(a)
                }
            }
            v
        })
    }
}
release!(heif_track_release, Track);
get!(heif_context_has_sequence, Context, i32, 0, |ctx| (!ctx
    .settings
    .movie()
    .tracks
    .is_empty())
.into());
get!(
    heif_context_number_of_sequence_tracks,
    Context,
    i32,
    0,
    |ctx| ctx.settings.movie().tracks.len() as i32
);
get!(
    heif_context_get_sequence_timescale,
    Context,
    u32,
    0,
    |ctx| ctx.settings.movie().scale
);
get!(heif_context_get_sequence_duration, Context, u64, 0, |ctx| {
    ctx.settings.movie().duration
});
set!(
    heif_context_set_number_of_sequence_repetitions,
    Context,
    u32,
    |ctx, n| ctx.settings.movie().plays = Some(n)
);
set!(
    heif_context_set_sequence_timescale,
    Context,
    u32,
    |ctx, n| ctx.settings.movie().scale = n
);
#[unsafe(no_mangle)]
unsafe extern "C" fn heif_context_get_track_ids(ctx: Option<&Context>, out: *mut u32) {
    if let Some(c) = ctx {
        let ids: Vec<_> = c.settings.movie().tracks.iter().map(|e| e.id).collect();
        // SAFETY: caller queried the number of tracks before allocating the array.
        unsafe {
            list(out, ids.len(), &ids);
        }
    }
}
#[unsafe(no_mangle)]
extern "C" fn heif_context_get_track(ctx: Option<&Context>, id: u32) -> *mut Track {
    let Some(c) = ctx else { return ptr::null_mut() };
    let mut m = c.settings.movie();
    let Some(i) = m.select(id) else {
        return ptr::null_mut();
    };
    let reader = c.track_reader();
    if reader.as_ref().is_none_or(|s| s.coded.is_some())
        && !m.tracks[i].created
        && !c.bytes().is_empty()
    {
        m.input.get_or_insert_with(|| c.track_input());
    }
    let mut track = Track::new(c.settings.clone(), i, m.input.clone());
    track.reader = reader;
    track.limits = c.limits.snapshot();
    track.budget = Some(c.limits.clone());
    let cap = track.limits.max_sequence_frames;
    if cap != 0 {
        track.cap = cap;
    }
    owned(track)
}
get!(heif_track_get_id, Track, u32, 0, |t| t.read(|e| e.id));
get!(heif_track_get_track_handler_type, Track, u32, 0, |t| t
    .read(|e| if e.created { 0 } else { e.handler }));
get!(heif_track_has_alpha_channel, Track, i32, 0, |t| t
    .read(|e| e.alpha.into()));
get!(heif_track_get_number_of_repetitions, Track, u32, 0, |t| t
    .read(|e| e.passes.unwrap_or(0)));
get!(heif_track_get_timescale, Track, u32, 0, |t| t
    .read(|e| e.opts.scale));
get!(
    heif_track_get_auxiliary_info_type_urn,
    Track,
    *const c_char,
    ptr::null(),
    |t| t.read(|e| crate::metadata::copy_string(e.auxiliary.as_ref()))
);
get!(heif_track_get_auxiliary_info_type, Track, i32, 0, |t| t
    .read(|e| e
        .auxiliary
        .as_ref()
        .is_some_and(|v| matches!(
            v.as_bytes(),
            b"urn:mpeg:mpegB:cicp:systems:auxiliary:alpha"
                | b"urn:mpeg:hevc:2015:auxid:1"
                | b"urn:mpeg:avc:2015:auxid:1"
        ))
        .into()));
get!(
    heif_track_get_gimi_track_content_id,
    Track,
    *const c_char,
    ptr::null(),
    |t| t.read(|e| crate::metadata::copy_string(e.opts.content.as_ref()))
);
get!(
    heif_track_get_sample_entry_type_of_first_cluster,
    Track,
    u32,
    0,
    |t| t.read(Entry::first_description)
);
get!(
    heif_track_get_number_of_sample_aux_infos,
    Track,
    i32,
    0,
    |t| t.read(|e| e.aux_types.len() as i32)
);
get!(
    heif_track_get_number_of_track_reference_types,
    Track,
    usize,
    0,
    |t| t.kinds().len()
);
get!(
    heif_track_get_tai_clock_info_of_first_cluster,
    Track,
    *mut ClockInfo,
    ptr::null_mut(),
    |t| t
        .clock
        .get_or_init(|| t.read(|e| if e.created { None } else { e.opts.clock }))
        .as_ref()
        .map_or(ptr::null_mut(), |c| ptr::from_ref(c).cast_mut())
);
#[unsafe(no_mangle)]
extern "C" fn heif_track_get_image_resolution(
    t: Option<&Track>,
    w: Option<&mut u16>,
    h: Option<&mut u16>,
) -> Error {
    guarded(|| {
        t.ok_or(NULL)?.read(|e| {
            if !matches!(e.handler, PICT | VIDE | AUXV) {
                return Err(BAD);
            }
            let empty = e.created
                && e.handler != AUXV
                && e.frames.is_empty()
                && e.external.is_none()
                && e.raw_video.is_none();
            put(w, if empty { 0 } else { e.w });
            put(h, if empty { 0 } else { e.h });
            Ok(())
        })
    })
}
#[unsafe(no_mangle)]
extern "C" fn heif_track_get_urim_sample_entry_uri_of_first_cluster(
    t: Option<&Track>,
    out: Option<&mut *const c_char>,
) -> Error {
    guarded(|| {
        t.ok_or(NULL)?.read(|e| {
            let empty = e.first_description() == 0;
            if let Some(out) = out {
                *out = if empty {
                    ptr::null()
                } else {
                    crate::metadata::copy_string(e.uri.as_ref())
                };
            }
            if empty {
                return Err(error(2, 0, c"No sample entry"));
            }
            if e.uri.is_none() && e.entry == u32::from_be_bytes(*b"urim") {
                return Err(error(2, 0, c"Missing metadata URI"));
            }
            if e.uri.is_none() {
                return Err(error(5, 0, c"Not a URI metadata sample entry"));
            }
            Ok(())
        })
    })
}
#[unsafe(no_mangle)]
unsafe extern "C" fn heif_track_get_sample_aux_info_types(t: Option<&Track>, out: *mut [u32; 2]) {
    if let Some(t) = t {
        t.read(|e| {
            // SAFETY: the caller queried the auxiliary count.
            unsafe {
                list(out, e.aux_types.len(), &e.aux_types);
            }
        })
    }
}
#[unsafe(no_mangle)]
unsafe extern "C" fn heif_track_get_track_reference_types(t: Option<&Track>, out: *mut u32) {
    if let Some(t) = t {
        let a = t.kinds();
        // SAFETY: the caller queried the number of reference types.
        unsafe {
            list(out, a.len(), &a);
        }
    }
}
#[unsafe(no_mangle)]
extern "C" fn heif_track_get_number_of_track_reference_of_type(
    t: Option<&Track>,
    kind: u32,
) -> usize {
    t.map_or(0, |t| t.refs(kind).len())
}
#[unsafe(no_mangle)]
unsafe extern "C" fn heif_track_get_references_from_track(
    t: Option<&Track>,
    kind: u32,
    out: *mut u32,
) -> usize {
    t.map_or(0, |t| {
        let a = t.refs(kind);
        // SAFETY: the caller queried the number of references for kind.
        unsafe { list(out, a.len(), &a) }
    })
}
#[unsafe(no_mangle)]
unsafe extern "C" fn heif_track_find_referring_tracks(
    t: Option<&Track>,
    kind: u32,
    out: *mut u32,
    n: usize,
) -> usize {
    if n == 0 || out.is_null() {
        return 0;
    }
    t.map_or(0, |t| {
        let m = t.shared.movie();
        let id = m.tracks[t.slot].id;
        let a: Vec<_> = m
            .tracks
            .iter()
            .filter(|e| e.id != id && e.references.contains(&(kind, id)))
            .map(|e| e.id)
            .collect();
        // SAFETY: caller supplies capacity n.
        unsafe { list(out, n, &a) }
    })
}
#[unsafe(no_mangle)]
extern "C" fn heif_track_get_next_raw_sequence_sample(
    t: Option<&mut Track>,
    out: Option<&mut *mut Sample>,
) -> Error {
    guarded(|| {
        let t = t.ok_or(NULL)?;
        let out = out.ok_or(NULL)?;
        *out = ptr::null_mut();
        // Never silently return a packet stripped of invalid side data.
        // This error is repeatable and does not advance either cursor.
        let (invalid, cursor, id, passes, side) = t.read(|e| {
            (
                e.invalid_aux,
                e.cursor.clone(),
                e.id,
                e.passes.unwrap_or(1),
                !e.samples.is_empty(),
            )
        });
        if invalid {
            return Err(Failure::Invalid.into());
        }
        // A plugin may re-enter via a second handle. Avoid waiting on a
        // read that cannot complete until the callback returns.
        let mut locked = cursor
            .try_lock()
            .map_err(|_| error(5, 0, c"Track is busy"))?;
        let emitted = &mut locked.emitted;
        if let Some(reader) = &t.reader {
            let sample = if let Some(map) = &reader.coded {
                let i = t.position(*emitted, map.count(id).map_err(Failure::from)?, false)?;
                let (range, delta) = map.packet(id, i).map_err(Failure::from)?;
                let bytes =
                    reader.read_packet(range, t.budget.as_ref().ok_or(BAD)?.input_limit())?;
                let extra = t.read(|e| ImageExtra::from_sample(delta, e.samples.get(i)));
                Sample { bytes, extra }
            } else {
                t.reader_packet(*emitted, false)?.0
            };
            *out = owned(sample);
            *emitted += 1;
            return Ok(());
        }
        let open = |t: &Track| -> Result<_, Error> {
            let data = t.data.as_deref().ok_or(END)?;
            // SAFETY: the immutable, non-moving Arc allocation is retained
            // for the lifetime of this Track. Its private raw iterator is
            // dropped before data. Only owned packet copies reach callers.
            let bytes = unsafe { std::slice::from_raw_parts(data.as_ptr(), data.len()) };
            let movie = SequenceMovie::parse_for_libheif(bytes).map_err(Failure::from)?;
            let samples = movie.decode_packets(id).map_err(Failure::from)?;
            Ok((samples.len(), samples))
        };
        if t.raw.is_none() {
            t.raw = Some(open(t)?);
        }
        let count = t.raw.as_ref().ok_or(END)?.0;
        let i = t.position_with_passes(*emitted, count, false, passes)?;
        if t.raw.as_ref().is_some_and(|(_, it)| count - it.len() > i) {
            t.raw = None;
            t.raw = Some(open(t)?);
        }
        let (_, samples) = t.raw.as_mut().ok_or(END)?;
        let (packet, delta) = samples.nth(i - (count - samples.len())).ok_or(END)?;
        // Limits are mutable through the owning C context even after
        // acquiring the track. A retry must start at the same packet.
        if t.budget
            .as_ref()
            .is_some_and(|b| packet.len() > b.input_limit())
        {
            t.raw = None;
            return Err(Failure::Limit.into());
        }
        let mut bytes = Vec::new();
        if bytes.try_reserve_exact(packet.len()).is_err() {
            t.raw = None;
            return Err(crate::ALLOCATION);
        }
        bytes.extend_from_slice(packet);
        let extra = if side {
            t.read(|e| ImageExtra::from_sample(delta, e.samples.get(i)))
        } else {
            ImageExtra::from_sample(delta, None)
        };
        *out = owned(Sample { bytes, extra });
        *emitted += 1;
        Ok(())
    })
}
#[unsafe(no_mangle)]
unsafe extern "C" fn heif_track_decode_next_image(
    t: Option<&mut Track>,
    out: Option<&mut *mut Image>,
    space: i32,
    chroma: i32,
    opts: *const crate::options::Options,
) -> Error {
    use crate::decode::output::{Native, render};
    guarded(|| {
        let t = t.ok_or(NULL)?;
        let out = out.ok_or(NULL)?;
        *out = ptr::null_mut();
        let (id, entry, alpha, cursor) = t.read(|e| (e.id, e.entry, e.alpha, e.cursor.clone()));
        let mut locked = cursor
            .try_lock()
            .map_err(|_| error(5, 0, c"Track is busy"))?;
        let Cursor {
            emitted,
            plugin: playback,
            native,
        } = &mut *locked;
        if *emitted >= t.cap {
            return Err(END);
        }
        if playback.is_none() {
            // SAFETY: selection copies descriptor IDs only for supported option versions.
            *playback = unsafe { plugin::Playback::select(t, id, entry, opts) }?.map(Box::new);
        }
        let decoder = if playback.is_some() {
            ""
        } else if entry == u32::from_be_bytes(*b"av01") {
            "dav1d"
        } else {
            "libde265"
        };
        // SAFETY: versioned options and any nested pointers are valid for this call.
        let mut settings =
            unsafe { crate::options::Settings::read(opts, decoder, alpha, playback.is_some())? };
        settings.budget = t.budget.clone();
        // SAFETY: v8 introduced this field. Read only the common prefix.
        let once = unsafe {
            !opts.is_null() && (*opts).version >= 8 && (*opts).ignore_sequence_editlist != 0
        };
        if t.reader.as_ref().is_some_and(|s| s.movie.is_some()) {
            let image = t.reader_frame(*emitted, once, space, chroma, &settings)?;
            *out = owned(image);
            *emitted += 1;
            return Ok(());
        }
        if let Some(state) = playback.as_mut() {
            let next = state.decode(t, *emitted, once, &settings).and_then(
                |(image, mask, prem, profile)| {
                    let extra = image.extra.clone();
                    let mut image = crate::plugins::render_frame(
                        image,
                        mask,
                        None,
                        prem,
                        &settings,
                        (space, chroma),
                    )?;
                    image.extra = extra;
                    profile.apply(&mut image);
                    Ok(image)
                },
            );
            // Neither track can commit until the combined image is ready.
            // A temporary end for ignore_sequence_editlist preserves state.
            let image = next.inspect_err(|err| {
                if (err.code, err.subcode) != (END.code, END.subcode) {
                    state.discard();
                }
            })?;
            *out = owned(image);
            *emitted += 1;
            return Ok(());
        }
        if t.reader.is_some() {
            if native.is_none() {
                *native = Some(Box::new(reader::Playback::new(t, id)?));
            }
        } else if t.decoder.is_none() {
            if !t.read(|e| matches!(e.handler, PICT | VIDE | AUXV)) {
                return Err(BAD);
            }
            let data = t.data.as_deref().ok_or(END)?;
            // SAFETY: Track retains the immutable Arc allocation. Its private decoder
            // is destroyed first. No borrowed frame or decoder escapes this owner.
            let bytes = unsafe { std::slice::from_raw_parts(data.as_ptr(), data.len()) };
            t.decoder = Some(
                heif_sequence::SequenceDecoder::media_for_libheif(bytes, id, 1)
                    .map_err(|_| UNSUPPORTED)?,
            );
        }
        let count = native
            .as_ref()
            .map(|x| &x.decoder)
            .or(t.decoder.as_ref())
            .ok_or(END)?
            .track()
            .frame_count();
        let index = t.position(*emitted, count, once)?;
        let dec = native
            .as_mut()
            .map(|x| &mut x.decoder)
            .or(t.decoder.as_mut())
            .ok_or(END)?;
        let budget = t.budget.as_ref().ok_or(BAD)?;
        let physical = dec.track().frame_timing(index).ok_or(BAD)?.sample_index;
        let (w, h) = dec.track().sample_dimensions(physical).ok_or(BAD)?;
        budget.check_pixels(w, h)?;
        // A filter array (or custom component set) has no matching planar
        // YUV representation. Decode the original packet directly, preserving
        // component references and sample metadata across file and RAM reads.
        if let Some(heif_core::VisualEntry::Uncompressed(entry)) =
            dec.track().sample_entry(physical)
        {
            let layout = &entry.layout;
            if !alpha
                && matches!(
                    crate::image::unci::format(&layout.components, layout.sampling).0,
                    3 | 4
                )
            {
                let track = dec.track();
                let sample = track.samples().get(physical).ok_or(BAD)?;
                let _inputs = uncv::reserve_input(budget, layout, w, h, sample.bytes.len())?;
                let mut raw = layout
                    .decode_packet(w, h, sample.bytes)
                    .map_err(Failure::from)?;
                raw.color = track.sample_color(physical);
                let profile =
                    profile::Frame::read(track, physical, raw.color, &settings, t.limits)?;
                let mut image = crate::image::unci::with_settings(raw, space, chroma, &settings)?;
                let duration = track.samples().get(index).unwrap_or(sample).decode_duration;
                image.extra =
                    t.read(|e| ImageExtra::from_sample(duration, e.samples.get(physical)));
                profile.apply(&mut image);
                image.retain_frame(budget)?;
                *out = owned(image);
                *emitted += 1;
                return Ok(());
            }
        }
        let mut f = match dec.seek_frame(index as u64) {
            Ok(frame) => frame,
            Err(_) => {
                // An earlier lane might already have consumed this picture.
                // Keep the public ordinal and re-prime all lanes on retry.
                let err = native
                    .as_ref()
                    .and_then(|p| p.failure())
                    .unwrap_or_else(|| Failure::Decode.into());
                *native = None;
                return Err(err);
            }
        };
        // Plane buffers owned by this layer stay live while rendering.
        // Decoder-private memory is not visible to the C context.
        let _inputs = budget.retain_frame(
            std::iter::once(&f.image)
                .chain(f.alpha.as_ref())
                .map(|p| Ok(p.bytes.len() as u64)),
        )?;
        // Like Track_Visual::decode_next_image, advance stts by the
        // output slot. The returned picture ID selects auxiliary metadata,
        // not the duration of an earlier/later decode slot for B frames.
        let duration = dec
            .track()
            .samples()
            .get(index)
            .map_or(f.duration, |s| s.decode_duration);
        let profile = profile::Frame::read(
            dec.track(),
            f.sample_index,
            Some(f.image.source_color),
            &settings,
            t.limits,
        )?;
        if let Some(color) = profile.color {
            f.image.source_color = color;
        }
        let main = Native::new(f.image);
        let mask = f.alpha.map(Native::new);
        let mut image = Image::new(render(
            main.view(),
            mask.as_ref().map(Native::view),
            f.premultiplied,
            space,
            chroma,
            &settings,
            false,
        )?)?;
        image.extra = t.read(|e| ImageExtra::from_sample(duration, e.samples.get(f.sample_index)));
        profile.apply(&mut image);
        image.retain_frame(budget)?;
        *out = owned(image);
        *emitted += 1;
        Ok(())
    })
}
