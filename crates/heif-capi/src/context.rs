// SPDX-License-Identifier: LGPL-3.0-or-later
use super::{
    ALLOCATION, Error, Failure, NULL,
    decode::{self, Info},
    guarded,
    limits::Budget,
    reader::{Reader, Stream},
    warnings::History,
};
use std::borrow::Cow;
use std::collections::BTreeSet;
use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::ptr;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, AtomicI32, AtomicU32, Ordering},
};

enum Input {
    Owned(Vec<u8>),
    // Keep a minimized original intact when no edits were requested.
    Expanded {
        original: Box<Input>,
        expanded: Vec<u8>,
    },
    // Keep the original Vec allocation, even if a track survives its context.
    // Converting a Vec directly to Arc<[u8]> would copy the whole movie.
    Movie(Arc<Vec<u8>>),
    Stream(Arc<Stream>),
    Borrowed(*const u8, usize),
}

// SAFETY: no-copy input is required to stay live and immutable, including
// across threads, until the last referencing context and handle are freed.
// Stream serializes access to the borrowed reader and its userdata.
unsafe impl Send for Input {}
// SAFETY: all accesses to the shared bytes are read-only under that contract.
unsafe impl Sync for Input {}

impl Input {
    fn bytes(&self) -> &[u8] {
        match self {
            Self::Owned(v) => v,
            Self::Expanded { expanded, .. } => expanded,
            Self::Movie(v) => v,
            Self::Stream(s) => s.metadata(),
            // SAFETY: construction checks null and length; see the no-copy contract.
            Self::Borrowed(p, n) => unsafe { std::slice::from_raw_parts(*p, *n) },
        }
    }
}

struct Document {
    // Internal packet previews keep dimensions available during encoding.
    // They are not file readers and do not own a coded-image decoder.
    writing: bool,
    settings: Arc<crate::container::Settings>,
    completion: Option<Arc<std::sync::OnceLock<HandleState>>>,
    #[cfg(feature = "experimental-images")]
    preview_tiling: Option<crate::relations::Tiling>,
    authored: Option<crate::encode::Collection>,
    input: Input,
    limits: Arc<Budget>,
    history: Box<[History]>,
    // Visible IDs are a strict subset of the images reachable by item ID.
    images: Vec<u32>,
    strings: Mutex<BTreeSet<CString>>,
    // The physical pitm remains authoritative for codec/brand validation.
    // C clients may change their selection without rewriting the input.
    primary: Info,
    selected: AtomicU32,
    ids: Vec<u32>,
    // libheif caches the selected decoder per image, even across multiple
    // handles. A fresh document gets its own bindings and string storage.
    bound: Box<[AtomicBool]>,
    threads: AtomicI32,
}

struct Pending {
    grid: crate::encode::GridDraft,
    preview: Arc<Document>,
}

#[derive(Default)]
struct EarlyItems {
    collection: crate::encode::Collection,
    strings: Mutex<BTreeSet<CString>>,
}

pub(super) struct Context {
    // A failed first open has no document string pool. Keep exactly its last
    // diagnostic in this context, including after the filename is released.
    open_error: Option<CString>,
    early: Option<Box<EarlyItems>>,
    pub(super) settings: Arc<crate::container::Settings>,
    pending: Option<Box<Pending>>,
    pub(super) limits: Arc<Budget>,
    doc: Option<Arc<Document>>,
    threads: c_int,
}

impl Document {
    fn primary_id(&self) -> u32 {
        self.selected.load(Ordering::Relaxed)
    }

    fn handle(self: &Arc<Self>, id: u32) -> Result<Handle, Error> {
        let slot = self
            .images
            .binary_search(&id)
            .map_err(|_| Failure::NoItem)?;
        let info = if id == self.primary.id {
            self.primary.clone()
        } else {
            decode::inspect_id(self.input.bytes(), id)?
        };
        Ok(Handle(HandleState {
            doc: Arc::clone(self),
            slot,
            info,
            profile_cache: Default::default(),
            component_cache: Default::default(),
        }))
    }

    fn item_data(&self, id: u32) -> Result<Vec<u8>, Error> {
        let limit = self.limits.input_limit();
        let data = match &self.input {
            Input::Stream(s) => Cow::Owned(s.load_item(id, limit as u64)?),
            input => Cow::Borrowed(input.bytes()),
        };
        let index = decode::parse_index(&data)?;
        let payload = index.raw_item_data(id, limit).map_err(|err| match err {
            heif_core::ItemError::Missing("primary item data") => {
                super::error(2, 117, c"Missing item data")
            }
            heif_core::ItemError::Missing("item") => Failure::NoItem.into(),
            _ => Failure::from(err).into(),
        })?;
        match payload {
            Cow::Owned(v) => Ok(v),
            Cow::Borrowed(bytes) => {
                let mut copy = Vec::new();
                copy.try_reserve_exact(bytes.len())
                    .map_err(|_| ALLOCATION)?;
                copy.extend_from_slice(bytes);
                Ok(copy)
            }
        }
    }

    // CString owns its allocation. The pointers survive tree rebalancing and
    // stay valid while any handle or context retains this document.
    fn string(&self, bytes: &[u8]) -> *const c_char {
        intern(&self.strings, bytes)
    }
}

fn intern(strings: &Mutex<BTreeSet<CString>>, bytes: &[u8]) -> *const c_char {
    let Ok(value) = CString::new(bytes) else {
        return ptr::null();
    };
    let Ok(mut strings) = strings.lock() else {
        return ptr::null();
    };
    if let Some(stored) = strings.get(&value) {
        return stored.as_ptr();
    }
    let ptr = value.as_ptr();
    strings.insert(value);
    ptr
}

#[cfg(test)]
mod upstream;

impl Context {
    pub(super) fn early_items(&self) -> Option<&heif_core::StillEdits> {
        Some(&self.early.as_ref()?.collection.edits)
    }

    pub(super) fn stage_items(&mut self, c: crate::encode::Collection) -> Result<(), Error> {
        c.edits
            .check_draft(self.limits.input_limit())
            .map_err(Failure::from)?;
        self.early.get_or_insert_with(Default::default).collection = c;
        Ok(())
    }

    pub(super) fn begin_grid(
        &mut self,
        grid: crate::encode::GridDraft,
        info: Info,
    ) -> Result<Handle, Error> {
        let id = info.id;
        let preview = Arc::new(Document {
            writing: true,
            settings: self.settings.clone(),
            completion: Some(Arc::default()),
            #[cfg(feature = "experimental-images")]
            preview_tiling: grid.preview_tiling(),
            authored: None,
            input: Input::Owned(Vec::new()),
            limits: self.limits.clone(),
            history: Box::new([History::default()]),
            selected: AtomicU32::new(info.id),
            primary: info,
            bound: Box::new([AtomicBool::new(false)]),
            strings: Mutex::default(),
            ids: vec![id],
            images: vec![id],
            threads: AtomicI32::new(self.threads()),
        });
        let handle = preview.handle(id)?;
        self.pending = Some(Box::new(Pending { grid, preview }));
        Ok(handle)
    }

    pub(super) fn draft(
        &mut self,
        handle: &Handle,
    ) -> Result<&mut crate::encode::GridDraft, Error> {
        self.pending
            .as_mut()
            .filter(|p| Arc::ptr_eq(&p.preview, &handle.doc))
            .map(|p| &mut p.grid)
            .ok_or_else(|| super::error(5, 0, c"Not a pending grid in this context"))
    }

    pub(super) fn complete_grid(&mut self, slot: usize) -> Result<(), Error> {
        let mut p = self.pending.take().ok_or(Failure::Invalid)?;
        match p.grid.finish(self) {
            Ok(handle) => {
                if let Some(done) = &p.preview.completion {
                    let _ = done.set(handle.0);
                }
                Ok(())
            }
            Err(err) => {
                p.grid.rollback(slot);
                self.pending = Some(p);
                Err(err)
            }
        }
    }

    pub(super) fn imported_still(&self) -> bool {
        self.pending.is_none()
            && self
                .doc
                .as_ref()
                .is_some_and(|doc| !doc.writing && doc.primary.id != 0)
    }

    // An edit must not promote the reader's partial header to a file. Once
    // materialized, subsequent reads and updates use an immutable snapshot.
    pub(super) fn prepare_import(&mut self) -> Result<(), Error> {
        if let Some(Input::Stream(stream)) = self.doc.as_ref().map(|d| &d.input) {
            let file = stream.snapshot(self.limits.input_limit())?;
            self.replace_still(file)?;
        }
        Ok(())
    }

    // Stage a complete reader snapshot and all pending annotations without
    // publishing either one. Failed edits leave the same owner usable, so
    // the caller can raise a budget or correct a block ID and retry.
    pub(super) fn metadata_input(&self, cap: usize) -> Result<Cow<'_, [u8]>, Error> {
        let data = match self.doc.as_ref().map(|d| &d.input) {
            Some(Input::Stream(stream)) => Cow::Owned(stream.snapshot(cap)?),
            _ => Cow::Borrowed(self.bytes()),
        };
        Ok(match self.settings.notes().write_mode(&data, Some(cap))? {
            Some(staged) => Cow::Owned(staged),
            None => data,
        })
    }

    // A completed unci still has an owned file, but no packet collection.
    // Incremental encoders snapshot their own tile table at write time and
    // cannot accept edits on the temporary preview.
    pub(super) fn authored_unci(&self) -> Option<u32> {
        let doc = self.doc.as_ref()?;
        (doc.writing
            && doc.authored.is_none()
            && doc.primary.unci
            && doc.primary.coded
            && self.pending.is_none()
            && self.settings.notes().unci.is_none())
        .then_some(doc.primary.id)
    }

    pub(super) fn replace_still(&mut self, bytes: Vec<u8>) -> Result<(), Error> {
        // Validate on a temporary document. Preserve the identity used by
        // handles, pending annotations and property edits on the same file.
        let mut checked = Self {
            settings: Arc::default(),
            open_error: None,
            early: None,
            pending: None,
            limits: Arc::clone(&self.limits),
            threads: self.threads(),
            doc: None,
        };
        checked.read(Input::Owned(bytes))?;
        let mut doc = checked.doc.ok_or(Failure::NoPrimary)?;
        let next = Arc::get_mut(&mut doc).ok_or(Failure::Invalid)?;
        next.settings = self.settings.clone();
        next.writing = self.authored();
        if let Some(previous) = &self.doc {
            let selected = previous.primary_id();
            if selected != 0 && !next.ids.contains(&selected) {
                return Err(Failure::NoItem.into());
            }
            next.selected.store(selected, Ordering::Relaxed);
        }
        self.doc = Some(doc);
        Ok(())
    }

    pub(super) fn collection(&self) -> Result<crate::encode::Collection, Error> {
        if self.pending.is_some() {
            return Err(super::UNSUPPORTED);
        }
        let mut c = match &self.doc {
            Some(doc) => doc.authored.clone().ok_or(super::UNSUPPORTED)?,
            None => self
                .early
                .as_ref()
                .map(|e| e.collection.clone())
                .unwrap_or_default(),
        };
        c.edits
            .set_property_limit(self.limits.snapshot().max_children_per_box);
        self.settings.movie().reserve_item_ids(&mut c)?;
        c.reserve(&self.settings.notes())?;
        Ok(c)
    }

    // Validate the complete new snapshot before publishing it. Handles returned
    // earlier keep their packets alive, even if an edit fails or the context dies.
    pub(super) fn publish(
        &mut self,
        collection: crate::encode::Collection,
        bytes: Vec<u8>,
        primary: u32,
        id: u32,
    ) -> Result<Handle, Error> {
        let mut next = Self {
            settings: Arc::default(),
            open_error: None,
            early: None,
            pending: None,
            limits: Arc::clone(&self.limits),
            threads: self.threads(),
            doc: None,
        };
        next.read(Input::Owned(bytes))?;
        let mut doc = next.doc.ok_or(Failure::NoPrimary)?;
        let selection = collection.primary.clone();
        let current = Arc::get_mut(&mut doc).ok_or(Failure::Invalid)?;
        current.writing = true;
        current.settings = self.settings.clone();
        current.authored = Some(collection);
        let handle = doc.handle(id)?;
        self.settings.notes().last = decode::parse_index(doc.input.bytes())?
            .items()
            .last()
            .map_or(0, |v| v.id);
        selection.store(primary, Ordering::Relaxed);
        self.early = None;
        self.doc = Some(doc);
        Ok(handle)
    }

    pub(super) fn output(&self) -> Result<impl AsRef<[u8]> + use<>, Error> {
        struct Snapshot(Option<Arc<Document>>, Option<Vec<u8>>);
        impl AsRef<[u8]> for Snapshot {
            fn as_ref(&self) -> &[u8] {
                self.1.as_deref().unwrap_or_else(|| {
                    self.0.as_ref().map_or(&[][..], |d| match &d.input {
                        Input::Expanded { original, .. } => original.bytes(),
                        input => input.bytes(),
                    })
                })
            }
        }
        if self.pending.is_some() {
            return Err(super::error(5, 0, c"Missing grid tiles"));
        }
        if self.doc.is_none() {
            if self.early.is_some() {
                return Err(super::error(5, 0, c"Metadata alone is not an image"));
            }
            let movie = self
                .settings
                .finish_movie(None)?
                .ok_or(Failure::NoPrimary)?;
            return Ok(Snapshot(None, Some(movie)));
        }
        let doc = self.doc.as_ref().ok_or(Failure::NoPrimary)?;
        if !doc.writing {
            // Preserve the 1.23.7 read-only contract by default. In particular
            // an unsuccessful write must not enter the user's callback.
            if !cfg!(feature = "imported-writeback") {
                return Err(super::UNSUPPORTED);
            }
            let limit = self.limits.input_limit();
            let loaded = match &doc.input {
                Input::Stream(s) => Some(s.snapshot(limit)?),
                _ => None,
            };
            let data = loaded.as_deref().unwrap_or_else(|| doc.input.bytes());
            if data.len() > limit {
                return Err(Failure::Limit.into());
            }
            if doc.primary.id != 0 {
                decode::parse_index(data)?
                    .validate_item_extents(limit)
                    .map_err(Failure::from)?;
            }
            let edits = doc
                .settings
                .imported(data, doc.primary.id, doc.primary_id(), limit)?;
            if let Some(bytes) = edits.as_deref() {
                if bytes.len() > limit {
                    return Err(Failure::Limit.into());
                }
                self.limits.check_input(bytes)?;
                if doc.primary.id != 0 {
                    if bytes.get(8..12) == Some(b"mif3")
                        && heif_core::Boxes::new(bytes)
                            .nth(1)
                            .and_then(Result::ok)
                            .is_some_and(|b| &b.kind == b"mini")
                    {
                        heif_core::mini::MiniImage::parse(bytes).map_err(Failure::from)?;
                    } else {
                        decode::inspect(bytes)?;
                    }
                }
            }
            return Ok(Snapshot(Some(doc.clone()), edits.or(loaded)));
        }
        if doc.authored.is_some() {
            let index = decode::parse_index(doc.input.bytes())?;
            for item in index.items() {
                match &item.kind {
                    b"iden" => {
                        index
                            .selected_derived_image(item.id)
                            .map_err(Failure::from)?;
                    }
                    b"tmap"
                        if !index
                            .references()
                            .any(|r| r.from == item.id && &r.kind == b"dimg") =>
                    {
                        return Err(Failure::Invalid.into());
                    }
                    _ => {}
                }
            }
        }
        let bytes =
            doc.settings
                .output(doc.authored.as_ref(), doc.input.bytes(), doc.primary.id)?;
        let annotations = self
            .settings
            .notes()
            .write(bytes.as_deref().unwrap_or_else(|| doc.input.bytes()))?;
        let bytes = annotations.or(bytes);
        let movie = self
            .settings
            .finish_movie(Some(bytes.as_deref().unwrap_or_else(|| doc.input.bytes())))?;
        let bytes = movie.or(bytes);
        let compact = if self.settings.notes().mini {
            crate::auxiliary::minimize(bytes.as_deref().unwrap_or_else(|| doc.input.bytes()))
        } else {
            None
        };
        Ok(Snapshot(Some(doc.clone()), compact.or(bytes)))
    }

    pub fn bytes(&self) -> &[u8] {
        self.doc.as_ref().map_or(&[], |d| d.input.bytes())
    }

    // Deleting from a previous revision could accidentally remove an item
    // that reused the same ID. Compare documents, even for borrowed inputs.
    #[cfg(feature = "imported-writeback")]
    pub(super) fn current_owner(&self, owner: &Handle) -> bool {
        self.doc
            .as_ref()
            .is_some_and(|doc| Arc::ptr_eq(doc, &owner.doc))
    }

    pub(super) fn select_read_primary(&self, handle: &Handle) -> Result<(), Error> {
        let doc = self.doc.as_ref().ok_or(super::UNSUPPORTED)?;
        // Never accept an ID from a previous read or a different context.
        if doc.writing
            || !Arc::ptr_eq(&doc.settings, &handle.doc.settings)
            || !doc.ids.contains(&handle.info.id)
        {
            return Err(super::UNSUPPORTED);
        }
        doc.selected.store(handle.info.id, Ordering::Relaxed);
        Ok(())
    }

    pub(super) fn primary_entry(&self) -> Option<heif_core::ItemInfo> {
        self.doc.as_ref()?.primary.entry
    }

    pub(crate) fn track_reader(&self) -> Option<Arc<Stream>> {
        match &self.doc.as_ref()?.input {
            Input::Stream(s) if s.movie.is_some() || s.coded.is_some() => Some(Arc::clone(s)),
            _ => None,
        }
    }

    pub(crate) fn track_input(&self) -> Arc<Vec<u8>> {
        match self.doc.as_ref().map(|doc| &doc.input) {
            Some(Input::Movie(data)) => Arc::clone(data),
            Some(Input::Stream(s)) if s.coded.is_some() => s.header(),
            // Preserve snapshot semantics for borrowed and callback input.
            _ => Arc::new(self.bytes().to_vec()),
        }
    }

    pub(crate) fn authored(&self) -> bool {
        self.doc.as_ref().is_some_and(|doc| doc.writing)
    }

    pub(crate) fn text_item(&self, id: u32) -> Result<heif_core::TextItem, Error> {
        let doc = self.doc.as_ref().ok_or(Failure::NoItem)?;
        let limit = doc.limits.input_limit();
        let index = decode::parse_index(doc.input.bytes())?;
        if !index.item(id).is_some_and(|i| &i.kind == b"mime")
            || !index
                .references()
                .any(|r| r.from == id && &r.kind == b"text")
        {
            return Err(Failure::NoItem.into());
        }
        let value = match &doc.input {
            Input::Stream(s) => {
                let data = s.load_item(id, limit as u64)?;
                decode::parse_index(&data)?.text_item_with_limit(id, limit)
            }
            _ => index.text_item_with_limit(id, limit),
        };
        Ok(value.map_err(Failure::from)?)
    }

    pub fn string(&self, bytes: &[u8]) -> *const c_char {
        if let Some(e) = &self.early {
            return intern(&e.strings, bytes);
        }
        self.doc.as_ref().map_or(ptr::null(), |d| d.string(bytes))
    }

    pub fn item_data(&self, id: u32) -> Result<Vec<u8>, Error> {
        if let Some(e) = self.early_items() {
            return Ok(e.metadata_payload(id).ok_or(Failure::NoItem)?.to_vec());
        }
        self.doc.as_ref().ok_or(Failure::NoItem)?.item_data(id)
    }

    fn threads(&self) -> c_int {
        self.doc
            .as_ref()
            .map_or(self.threads, |d| d.threads.load(Ordering::Relaxed))
    }

    pub(crate) fn install_single(&mut self, data: Vec<u8>) -> Result<Handle, Error> {
        if self.doc.is_some() || self.pending.is_some() || self.early.is_some() {
            return Err(super::UNSUPPORTED);
        }
        self.read(Input::Owned(data))?;
        let doc = self.doc.as_mut().ok_or(Failure::NoPrimary)?;
        Arc::get_mut(doc).ok_or(Failure::Invalid)?.writing = true;
        doc.handle(doc.primary.id)
    }

    fn read(&mut self, input: Input) -> Result<(), Error> {
        // FileLayout::read in libheif 1.23.7 requires room for a complete
        // extended UUID box header before classifying the very first box.
        // Reader callbacks perform their own initial range check.
        if !matches!(input, Input::Stream(_)) && input.bytes().len() < 32 {
            return Err(super::error(
                2,
                0,
                c"Invalid input: Unspecified: File size too small.",
            ));
        }
        let mut tables = self.limits.check_input(input.bytes())?;
        let mut settings = crate::container::Settings::default();
        let input = if input.bytes().get(8..12) == Some(b"mif3")
            && heif_core::Boxes::new(input.bytes())
                .nth(1)
                .and_then(Result::ok)
                .is_some_and(|b| b.kind == *b"mini")
        {
            settings.mini_dump = heif_core::mini::dump(input.bytes()).ok().map(|s| {
                s.replacen("\nBox: mini", "\n\nBox: mini", 1)
                    .into_boxed_str()
            });
            let expanded = crate::auxiliary::expand(input.bytes(), &self.limits, &mut tables)?;
            Input::Expanded {
                original: Box::new(input),
                expanded,
            }
        } else {
            input
        };
        let mut has_movie = false;
        let mut fragmented = false;
        let mut still = false;
        for b in heif_core::Boxes::new(input.bytes()).map_while(Result::ok) {
            match &b.kind {
                b"moov" => has_movie = true,
                b"moof" => fragmented = true,
                b"meta" => still = true,
                _ => {}
            }
        }
        let input = match input {
            Input::Owned(data) if has_movie => Input::Movie(Arc::new(data)),
            other => other,
        };
        let parsed = if fragmented {
            // trun counts accumulate across moofs. Check the combined index
            // against the context budget before publishing even a still cover.
            let limits = heif_core::SequenceLimits {
                max_sequence_frames: self.limits.snapshot().max_sequence_frames,
                max_index_bytes: self.limits.input_limit().max(1) as u64,
            };
            Some(
                heif_core::SequenceMovie::parse_with_limits(input.bytes(), limits)
                    .map_err(Failure::from)?,
            )
        } else if has_movie
            && !still
            && (input.bytes().get(8..12) == Some(b"msf1")
                || matches!(&input, Input::Stream(s) if s.coded.is_some()))
        {
            Some(
                heif_core::SequenceMovie::parse_for_libheif(input.bytes())
                    .map_err(Failure::from)?,
            )
        } else if has_movie {
            heif_core::SequenceMovie::parse(input.bytes()).ok()
        } else {
            None
        };
        let (primary, ids, images) = match decode::inspect(input.bytes()) {
            Ok(info) => info,
            // A movie-only file needs no still primary. A broken picture
            // directory (e.g. a missing pitm) must retain its original error.
            Err(_) if !still && parsed.is_some() => (
                Info::unfinished_grid(0, (0, 0), false),
                Vec::new(),
                Vec::new(),
            ),
            Err(e) => return Err(e.into()),
        };
        // Publish the new document only after every fallible read succeeds.
        // Track handles retain the settings and the table budget together.
        let settings = Arc::new(settings);
        if parsed.is_some() || tables.is_some() {
            let mut movie = settings.movie();
            if let Some(parsed) = parsed.as_ref() {
                let index = match &input {
                    Input::Stream(s) => s.coded.as_ref(),
                    _ => None,
                };
                if let Some(v) = index {
                    movie._reader_index = Some(self.limits.retain(v.allocated_bytes())?);
                }
                movie.load(parsed, index)?;
            }
            movie._tables = tables;
        }
        self.pending = None;
        self.early = None;
        self.settings = settings;
        self.doc = Some(Arc::new(Document {
            writing: false,
            settings: self.settings.clone(),
            completion: None,
            #[cfg(feature = "experimental-images")]
            preview_tiling: None,
            authored: None,
            input,
            limits: Arc::clone(&self.limits),
            history: images.iter().map(|_| History::default()).collect(),
            selected: AtomicU32::new(primary.id),
            primary,
            bound: images.iter().map(|_| AtomicBool::new(false)).collect(),
            strings: Mutex::default(),
            ids,
            images,
            threads: AtomicI32::new(self.threads()),
        }));
        Ok(())
    }
}

// Every handle acquired during incremental encoding shares a one-time
// transition to the immutable finished snapshot. No caller pointer is stored.
pub(super) struct Handle(HandleState);
impl std::ops::Deref for Handle {
    type Target = HandleState;
    fn deref(&self) -> &Self::Target {
        self.0
            .doc
            .completion
            .as_ref()
            .and_then(|c| c.get())
            .unwrap_or(&self.0)
    }
}

pub(super) struct HandleState {
    doc: Arc<Document>,
    slot: usize,
    pub info: Info,
    pub(crate) component_cache: std::sync::OnceLock<Vec<crate::image::components::Field>>,
    pub(crate) profile_cache:
        std::sync::OnceLock<crate::profiles::Profiles<std::ops::Range<usize>>>,
}

impl Handle {
    #[cfg(feature = "experimental-images")]
    pub(crate) fn preview_tiling(&self) -> Option<crate::relations::Tiling> {
        self.doc.preview_tiling
    }

    pub(super) fn writing(&self) -> bool {
        self.doc.writing
    }
    pub(super) fn require_decoder(&self) -> Result<(), Error> {
        if self.writing() && !self.info.mask {
            return Err(super::error(5, 0, c"Encoded handle has no decoder"));
        }
        Ok(())
    }

    pub(super) fn settings(&self) -> &crate::container::Settings {
        &self.doc.settings
    }
    pub(super) fn authored(&self) -> Option<&crate::encode::Collection> {
        self.doc.authored.as_ref()
    }

    pub fn bytes(&self) -> &[u8] {
        self.doc.input.bytes()
    }

    pub fn related(&self, id: u32) -> Result<Self, Error> {
        self.doc.handle(id)
    }

    pub fn string(&self, bytes: &[u8]) -> *const c_char {
        self.doc.string(bytes)
    }

    pub fn item_data(&self, id: u32) -> Result<Vec<u8>, Error> {
        self.doc.item_data(id)
    }

    pub fn decoder_bound(&self) -> bool {
        self.doc.bound[self.slot].load(Ordering::Relaxed)
    }

    pub fn bind_decoder(&self) {
        self.doc.bound[self.slot].store(true, Ordering::Relaxed);
    }

    pub fn limits(&self) -> &Arc<Budget> {
        &self.doc.limits
    }

    pub fn history(&self) -> &History {
        &self.doc.history[self.slot]
    }

    pub fn grid_threads(&self) -> u32 {
        if cfg!(heif_no_parallel_tiles) {
            return 0;
        }
        self.doc.threads.load(Ordering::Relaxed).clamp(0, 16) as u32
    }

    // Only the selected item's compressed ranges are needed after inspection.
    // Each reader decode owns its snapshot. Callbacks finish before the codec
    // or application progress functions run.
    pub fn decode_data(&self) -> Result<Cow<'_, [u8]>, Error> {
        self.decode_data_for_tile(None)
    }

    pub fn decode_data_for_tile(&self, tile: Option<(u32, u32)>) -> Result<Cow<'_, [u8]>, Error> {
        match &self.doc.input {
            Input::Stream(s) => Ok(Cow::Owned(s.load(
                self.info.id,
                self.limits().input_limit() as u64,
                tile,
            )?)),
            data => Ok(Cow::Borrowed(data.bytes())),
        }
    }

    pub fn threads(&self, codec_threads: i32) -> u32 {
        if cfg!(heif_no_multithreading) {
            return 1;
        }
        // The context setting is a tile scheduling limit. Changing it
        // after acquiring an individual image must not launch a different
        // worker pool for a thumbnail, depth map or other coded item.
        if self.info.coded {
            return codec_threads.clamp(1, 64) as u32;
        }
        let budget = if codec_threads > 0 {
            codec_threads
        } else {
            self.doc.threads.load(Ordering::Relaxed)
        };
        budget.clamp(1, 16) as u32
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn heif_image_handle_get_preferred_decoding_colorspace(
    handle: *const Handle,
    colorspace: *mut c_int,
    chroma: *mut c_int,
) -> Error {
    guarded(|| {
        // SAFETY: caller retains a live handle until this query returns.
        let h = unsafe { handle.as_ref() }.ok_or(NULL)?;
        if colorspace.is_null() || chroma.is_null() {
            return Err(NULL);
        }
        h.require_decoder()?;
        if h.info.invalid_derivation && h.info.preferred == (99, 99) {
            return Err(Failure::MissingReference.into());
        }
        // SAFETY: caller supplies two separate enum output slots.
        unsafe {
            colorspace.write(h.info.preferred.0);
            chroma.write(h.info.preferred.1);
        }
        Ok(())
    })
}

const DEFAULT_THREADS: c_int = if cfg!(heif_no_multithreading) { 0 } else { 4 };

#[unsafe(no_mangle)]
extern "C" fn heif_context_alloc() -> *mut Context {
    crate::plugins::ensure_initialized();
    Box::into_raw(Box::new(Context {
        settings: Arc::default(),
        open_error: None,
        early: None,
        pending: None,
        doc: None,
        limits: Arc::default(),
        threads: DEFAULT_THREADS,
    }))
}

#[unsafe(no_mangle)]
unsafe extern "C" fn heif_context_free(ctx: *mut Context) {
    if !ctx.is_null() {
        // SAFETY: one release per heif_context_alloc result.
        drop(unsafe { Box::from_raw(ctx) });
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn heif_context_set_max_decoding_threads(ctx: *mut Context, n: c_int) {
    // SAFETY: setters require a live, exclusively accessed context.
    if let Some(ctx) = unsafe { ctx.as_mut() } {
        let n = if cfg!(heif_no_multithreading) { 0 } else { n };
        ctx.threads = n;
        if let Some(doc) = &ctx.doc {
            doc.threads.store(n, Ordering::Relaxed);
        }
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn heif_context_get_max_decoding_threads(ctx: *const Context) -> c_int {
    // SAFETY: a non-null context must be live throughout the call.
    unsafe { ctx.as_ref() }.map_or(DEFAULT_THREADS, Context::threads)
}

#[unsafe(no_mangle)]
unsafe extern "C" fn heif_context_read_from_reader(
    ctx: *mut Context,
    reader: *const Reader,
    userdata: *mut c_void,
    _options: *const c_void,
) -> Error {
    guarded(|| {
        // SAFETY: C grants exclusive access during the read. The caller
        // keeps callbacks and userdata valid for the document's lifetime.
        let ctx = unsafe { ctx.as_mut() }.ok_or(NULL)?;
        let limit = ctx.limits.input_limit() as u64;
        // SAFETY: reader is null or readable through its versioned prefix.
        let stream = unsafe {
            Stream::open(
                reader,
                userdata,
                limit,
                ctx.limits.snapshot().max_sequence_frames,
            )
        }?;
        ctx.read(match stream {
            crate::reader::Opened::Sparse(s) => Input::Stream(s),
            crate::reader::Opened::Complete(bytes) => Input::Owned(bytes),
        })
    })
}

#[unsafe(no_mangle)]
unsafe extern "C" fn heif_context_read_from_file(
    ctx: *mut Context,
    path: *const c_char,
    _options: *const c_void,
) -> Error {
    guarded(|| {
        // SAFETY: mutation requires exclusive access to the caller's context.
        let ctx = unsafe { ctx.as_mut() }.ok_or(NULL)?;
        if path.is_null() {
            return Err(NULL);
        }
        // SAFETY: path is a live, NUL-terminated filename during this call.
        let path = unsafe { CStr::from_ptr(path) };
        #[cfg(unix)]
        let path = <std::ffi::OsStr as std::os::unix::ffi::OsStrExt>::from_bytes(path.to_bytes());
        #[cfg(not(unix))]
        let path = path
            .to_str()
            .map_err(|_| super::error(1, 0, c"Invalid path"))?;
        let data = std::fs::read(path).map_err(|err| {
            let fallback = super::error(1, 0, c"Cannot read input file");
            let Some(number) = err.raw_os_error() else {
                return fallback;
            };
            // Match file.cc's strerror(errno) and retain the OS reason in the
            // context. Rust's Display adapter already appends the errno.
            let reason = err.to_string();
            let text = reason
                .strip_suffix(&format!(" (os error {number})"))
                .unwrap_or(&reason);
            let detail = format!(
                "Input file does not exist: Unspecified: Error opening file: {text} ({number})\n"
            );
            ctx.open_error = CString::new(detail).ok();
            let message = ctx.open_error.as_ref().map_or(ptr::null(), |s| s.as_ptr());
            if message.is_null() {
                fallback
            } else {
                Error {
                    message,
                    ..fallback
                }
            }
        })?;
        ctx.read(Input::Owned(data))
    })
}

#[unsafe(no_mangle)]
unsafe extern "C" fn heif_context_read_from_memory(
    ctx: *mut Context,
    data: *const c_void,
    size: usize,
    _options: *const c_void,
) -> Error {
    guarded(|| {
        // SAFETY: the input range does not alias the exclusively borrowed context.
        let ctx = unsafe { ctx.as_mut() }.ok_or(NULL)?;
        if data.is_null() {
            return Err(NULL);
        }
        if size > isize::MAX as usize {
            return Err(ALLOCATION);
        }
        // SAFETY: the caller supplies size readable bytes for this call.
        let src = unsafe { std::slice::from_raw_parts(data.cast::<u8>(), size) };
        let mut copy = Vec::new();
        copy.try_reserve_exact(size).map_err(|_| ALLOCATION)?;
        copy.extend_from_slice(src);
        ctx.read(Input::Owned(copy))
    })
}

#[unsafe(no_mangle)]
unsafe extern "C" fn heif_context_read_from_memory_without_copy(
    ctx: *mut Context,
    data: *const c_void,
    size: usize,
    _options: *const c_void,
) -> Error {
    guarded(|| {
        // SAFETY: the caller retains the separate immutable array for the document lifetime.
        let ctx = unsafe { ctx.as_mut() }.ok_or(NULL)?;
        if data.is_null() {
            return Err(NULL);
        }
        if size > isize::MAX as usize {
            return Err(ALLOCATION);
        }
        ctx.read(Input::Borrowed(data.cast(), size))
    })
}

#[unsafe(no_mangle)]
unsafe extern "C" fn heif_context_get_number_of_top_level_images(ctx: *mut Context) -> c_int {
    // SAFETY: shared query on a live context.
    unsafe { ctx.as_ref() }
        .and_then(|c| c.doc.as_ref())
        .map_or(0, |d| d.ids.len() as c_int)
}

#[unsafe(no_mangle)]
unsafe extern "C" fn heif_context_is_top_level_image_ID(ctx: *mut Context, id: u32) -> c_int {
    // SAFETY: shared query on a live context.
    i32::from(
        unsafe { ctx.as_ref() }
            .and_then(|c| c.doc.as_ref())
            .is_some_and(|d| d.ids.contains(&id)),
    )
}

#[unsafe(no_mangle)]
unsafe extern "C" fn heif_context_get_list_of_top_level_image_IDs(
    ctx: *mut Context,
    ids: *mut u32,
    count: c_int,
) -> c_int {
    if ids.is_null() || count <= 0 {
        return 0;
    }
    // SAFETY: shared query on a live context.
    let Some(doc) = unsafe { ctx.as_ref() }.and_then(|c| c.doc.as_ref()) else {
        return 0;
    };
    let n = doc.ids.len().min(count as usize);
    // SAFETY: caller owns the count-element output array, separate from internal storage.
    unsafe {
        ptr::copy_nonoverlapping(doc.ids.as_ptr(), ids, n);
    }
    n as c_int
}

#[unsafe(no_mangle)]
unsafe extern "C" fn heif_context_get_primary_image_ID(ctx: *mut Context, id: *mut u32) -> Error {
    guarded(|| {
        if id.is_null() {
            return Err(NULL);
        }
        // SAFETY: live context and separate writable output slot.
        let ctx = unsafe { ctx.as_ref() }.ok_or(NULL)?;
        let doc = ctx
            .doc
            .as_ref()
            .or_else(|| ctx.pending.as_ref().map(|p| &p.preview))
            .ok_or(Failure::NoPrimary)?;
        let selected = doc.primary_id();
        if selected == 0 {
            return Err(Failure::NoPrimary.into());
        }
        // SAFETY: id points to a caller-provided heif_item_id.
        unsafe { id.write(selected) };
        Ok(())
    })
}

unsafe fn acquire(ctx: *mut Context, id: Option<u32>, out: *mut *mut Handle) -> Error {
    guarded(|| {
        if out.is_null() {
            return Err(NULL);
        }
        // SAFETY: C caller supplies a distinct writable pointer slot and live context.
        unsafe { out.write(ptr::null_mut()) };
        // SAFETY: queries use only shared context access.
        let ctx = unsafe { ctx.as_ref() }.ok_or(NULL)?;
        let doc = ctx
            .pending
            .as_ref()
            .filter(|p| id == Some(p.preview.primary.id) || (id.is_none() && ctx.doc.is_none()))
            .map(|p| &p.preview)
            .or(ctx.doc.as_ref())
            .ok_or(if id.is_some() {
                Failure::NoItem
            } else {
                Failure::NoPrimary
            })?;
        let handle = Box::new(doc.handle(id.unwrap_or_else(|| doc.primary_id()))?);
        // SAFETY: publish the initialized handle only on success.
        unsafe { out.write(Box::into_raw(handle)) };
        Ok(())
    })
}

#[unsafe(no_mangle)]
unsafe extern "C" fn heif_context_get_image_handle(
    ctx: *mut Context,
    id: u32,
    out: *mut *mut Handle,
) -> Error {
    // SAFETY: same pointer contract as acquire.
    unsafe { acquire(ctx, Some(id), out) }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn heif_context_get_primary_image_handle(
    ctx: *mut Context,
    out: *mut *mut Handle,
) -> Error {
    // SAFETY: same pointer contract as acquire.
    unsafe { acquire(ctx, None, out) }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn heif_image_handle_get_context(handle: *const Handle) -> *mut Context {
    // SAFETY: the caller keeps the handle live until we clone its document.
    let Some(h) = (unsafe { handle.as_ref() }) else {
        return ptr::null_mut();
    };
    if h.doc.completion.is_some() {
        return ptr::null_mut();
    }
    Box::into_raw(Box::new(Context {
        settings: h.doc.settings.clone(),
        open_error: None,
        early: None,
        pending: None,
        doc: Some(Arc::clone(&h.doc)),
        limits: Arc::clone(h.limits()),
        threads: h.doc.threads.load(Ordering::Relaxed),
    }))
}

#[unsafe(no_mangle)]
unsafe extern "C" fn heif_image_handle_release(handle: *const Handle) {
    if !handle.is_null() {
        // SAFETY: release a handle from acquire exactly once.
        drop(unsafe { Box::from_raw(handle.cast_mut()) });
    }
}

macro_rules! query {
    ($name:ident, $ty:ty, $h:ident, $expr:expr) => {
        #[unsafe(no_mangle)]
        unsafe extern "C" fn $name(handle: *const Handle) -> $ty {
            // SAFETY: shared query while the caller retains a live handle.
            unsafe { handle.as_ref() }.map_or(0, |$h| $expr)
        }
    };
}
query!(heif_image_handle_get_item_id, u32, h, h.info.id);
query!(
    heif_image_handle_is_primary_image,
    c_int,
    h,
    i32::from(
        h.info.id
            == h.authored()
                .map_or_else(|| h.doc.primary_id(), |c| c.primary.load(Ordering::Relaxed))
    )
);
query!(
    heif_image_handle_get_width,
    c_int,
    h,
    if h.info.inherited_size {
        0
    } else {
        h.info.width as c_int
    }
);
query!(
    heif_image_handle_get_height,
    c_int,
    h,
    if h.info.inherited_size {
        0
    } else {
        h.info.height as c_int
    }
);
query!(
    heif_image_handle_get_ispe_width,
    c_int,
    h,
    if h.info.inherited_size {
        0
    } else {
        h.info.ispe_width as c_int
    }
);
query!(
    heif_image_handle_get_ispe_height,
    c_int,
    h,
    if h.info.inherited_size {
        0
    } else {
        h.info.ispe_height as c_int
    }
);
query!(
    heif_image_handle_has_alpha_channel,
    c_int,
    h,
    i32::from(h.info.alpha)
);
query!(
    heif_image_handle_is_premultiplied_alpha,
    c_int,
    h,
    i32::from(h.info.premultiplied)
);
query!(
    heif_image_handle_get_luma_bits_per_pixel,
    c_int,
    h,
    if h.require_decoder().is_ok() {
        h.info.luma
    } else {
        -1
    }
);
query!(
    heif_image_handle_get_chroma_bits_per_pixel,
    c_int,
    h,
    if h.require_decoder().is_ok() {
        h.info.chroma
    } else {
        -1
    }
);

#[test]
fn track_input_reuses_owned_movie_and_survives_document_replacement() {
    use heif_core::{MetadataSample, SequenceMuxer};
    let mut mux = SequenceMuxer::metadata_only(1000).unwrap();
    mux.add_uri_track(
        "urn:track",
        1000,
        &[MetadataSample {
            duration: 1,
            bytes: b"packet",
        }],
    )
    .unwrap();
    let bytes = mux.finish().unwrap();
    let original = bytes.as_ptr();
    // SAFETY: take sole ownership of a newly allocated context.
    let mut ctx = unsafe { Box::from_raw(heif_context_alloc()) };
    assert!(ctx.read(Input::Owned(bytes)).is_ok());
    let data = ctx.track_input();
    assert_eq!(original, data.as_ptr());
    assert!(Arc::ptr_eq(&data, &ctx.track_input()));
    let other = data.as_slice().to_vec();
    assert!(
        ctx.read(Input::Borrowed(other.as_ptr(), other.len()))
            .is_ok()
    );
    let snapshot = ctx.track_input();
    assert_ne!(other.as_ptr(), snapshot.as_ptr());
    drop(ctx);
    drop(other);
    assert_eq!(data, snapshot);
    let movie = heif_core::SequenceMovie::parse(&data).unwrap();
    assert_eq!(
        movie.samples(movie.tracks()[0].id).unwrap()[0].bytes,
        b"packet"
    );
}
