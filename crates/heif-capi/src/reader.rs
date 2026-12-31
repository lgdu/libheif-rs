// SPDX-License-Identifier: LGPL-3.0-or-later
//! Adapter for the libheif 1.23.7 callback reader. Only ftyp, meta and the
//! descriptors for derived images are needed to open a document. Keep an
//! immutable index for queries. Materialize the selected image on demand,
//! dropping the callback lock before starting any codec or progress callback.
use super::{ALLOCATION, Error, Failure, NULL, error};
use heif_core::{ImageIndex, ItemError};
use std::collections::{BTreeMap, BTreeSet};
use std::ffi::{c_char, c_int, c_uint, c_void};
use std::ops::Range;
use std::sync::{Arc, Mutex};

type Result<T> = std::result::Result<T, Error>;
type Hint = Option<unsafe extern "C" fn(u64, u64, *mut c_void)>;

// Use an integer for the C enum so an unknown status remains representable.
#[repr(C)]
pub(super) struct RangeResult {
    pub(super) status: c_uint,
    pub(super) range_end: u64,
    pub(super) reader_error_code: c_int,
    pub(super) reader_error_msg: *const c_char,
}

impl Default for RangeResult {
    fn default() -> Self {
        Self {
            status: 0,
            range_end: 0,
            reader_error_code: 0,
            reader_error_msg: std::ptr::null(),
        }
    }
}

#[repr(C)]
#[derive(Default)]
pub(super) struct Reader {
    pub(super) reader_api_version: c_int,
    pub(super) get_position: Option<unsafe extern "C" fn(*mut c_void) -> i64>,
    pub(super) read: Option<unsafe extern "C" fn(*mut c_void, usize, *mut c_void) -> c_int>,
    pub(super) seek: Option<unsafe extern "C" fn(i64, *mut c_void) -> c_int>,
    pub(super) wait_for_file_size: Option<unsafe extern "C" fn(i64, *mut c_void) -> c_uint>,
    pub(super) request_range: Option<unsafe extern "C" fn(u64, u64, *mut c_void) -> RangeResult>,
    pub(super) preload_range_hint: Hint,
    pub(super) release_file_range: Hint,
    pub(super) release_error_msg: Option<unsafe extern "C" fn(*const c_char)>,
}

const INITIAL: u64 = 1024;
const HEADER: u64 = 32;
const MAX_POS: u64 = i64::MAX as u64;
// The in-memory parser applies the same 256 MiB ceiling per coded item.
// Bound the entire compact snapshot too, even with disabled C limits.
const MAX_BYTES: usize = 256 << 20;
const BAD_STREAM: Error = error(2, 0, c"Input reader failed");
const BAD_META: Error = error(2, 104, c"Incomplete metadata box");

// A single coded item may live inside the metadata box. Preserve its
// logical span so the same bounds checks apply before and after loading.
struct Idat {
    id: u32,
    start: u64,
    dst: Range<usize>,
}

enum Layout {
    Still,
    Flat(Range<u64>),
    Complete,
}

pub(super) enum Opened {
    Sparse(Arc<Stream>),
    Complete(Vec<u8>),
}

struct Source {
    idat: Option<Idat>,
    table: Reader,
    user: *mut c_void,
    media: Vec<Range<u64>>,
    next: u64,
    covered: u64,
    headers: usize,
}

// SAFETY: Stream::open requires callbacks and userdata valid on each
// decoding caller's thread. Stream serializes their use under a mutex.
unsafe impl Send for Source {}

impl Source {
    unsafe fn new(table: *const Reader, user: *mut c_void) -> Result<Self> {
        if table.is_null() {
            return Err(NULL);
        }
        // SAFETY: The caller provides the prefix for the declared version.
        // A version 1 table may end directly after wait_for_file_size. Do not
        // create a reference to a whole v2 object in that case.
        let table = unsafe {
            let version = (*table).reader_api_version;
            if version < 1 {
                return Err(BAD_STREAM);
            }
            let mut r = Reader {
                reader_api_version: version,
                get_position: (*table).get_position,
                read: (*table).read,
                seek: (*table).seek,
                wait_for_file_size: (*table).wait_for_file_size,
                ..Reader::default()
            };
            if version >= 2 {
                r.request_range = (*table).request_range;
                r.release_error_msg = (*table).release_error_msg;
            }
            r
        };
        if table.get_position.is_none()
            || table.read.is_none()
            || table.seek.is_none()
            || (table.wait_for_file_size.is_none() && table.request_range.is_none())
        {
            return Err(NULL);
        }
        Ok(Self {
            idat: None,
            table,
            user,
            media: Vec::new(),
            next: 0,
            covered: 0,
            headers: 0,
        })
    }

    fn reached(&self, end: u64) -> Result<bool> {
        let wait = self.table.wait_for_file_size.ok_or(NULL)?;
        let end = i64::try_from(end).map_err(|_| BAD_STREAM)?;
        // SAFETY: The reader and userdata are live, and callbacks on this
        // stream are serialized during construction or by Stream::source.
        match unsafe { wait(end, self.user) } {
            0 => Ok(true),
            // A timeout, like EOF, may still leave a usable prefix. Probe
            // smaller header ranges, but reject unavailable payloads.
            1 | 2 => Ok(false),
            _ => Err(BAD_STREAM),
        }
    }

    // FileLayout requests 1 KiB initially. A shorter document is legitimate.
    // A v1 callback has no length output, so find EOF with bounded bisection.
    fn request(&self, start: u64, end: u64) -> Result<u64> {
        if let Some(request) = self.table.request_range {
            // SAFETY: The common reader lifetime and serialization contract
            // applies. Both endpoints denote a checked half-open interval.
            let r = unsafe { request(start, end, self.user) };
            if !r.reader_error_msg.is_null() {
                if let Some(release) = self.table.release_error_msg {
                    // SAFETY: Release this callback-owned message exactly
                    // once. No pointer from it escapes into the Rust error.
                    unsafe { release(r.reader_error_msg) };
                }
            }
            return match r.status {
                0 => Ok(end),
                2 => Ok(r.range_end.min(end)),
                _ => Err(BAD_STREAM),
            };
        }
        let mut hi = end.min(MAX_POS);
        if self.reached(hi)? {
            return Ok(hi);
        }
        let mut lo = start;
        while hi > lo + 1 {
            let mid = lo + (hi - lo) / 2;
            if self.reached(mid)? {
                lo = mid;
            } else {
                hi = mid;
            }
        }
        Ok(lo)
    }

    fn read(&self, start: u64, bytes: &mut [u8]) -> Result<()> {
        self.read_bytes(start, bytes, BAD_STREAM)
    }

    fn read_header(&self, start: u64, bytes: &mut [u8]) -> Result<()> {
        // v1 maps an I/O failure in the box parser to End_of_data. The
        // lazy coded-item reader instead returns Invalid_input/Unspecified.
        let io_error = match self.table.reader_api_version {
            1 => Failure::Truncated.into(),
            _ => BAD_STREAM,
        };
        self.read_bytes(start, bytes, io_error)
    }

    fn read_bytes(&self, start: u64, bytes: &mut [u8], io_error: Error) -> Result<()> {
        if bytes.is_empty() {
            return Ok(());
        }
        let pos = i64::try_from(start).map_err(|_| BAD_STREAM)?;
        let last = pos.checked_add(bytes.len() as i64).ok_or(BAD_STREAM)?;
        let tell = self.table.get_position.ok_or(NULL)?;
        let seek = self.table.seek.ok_or(NULL)?;
        let read = self.table.read.ok_or(NULL)?;
        // SAFETY: Caller-provided functions and userdata remain live through
        // the last handle. The read buffer is uniquely writable for len bytes.
        unsafe {
            if tell(self.user) != pos {
                if seek(pos, self.user) != 0 {
                    return Err(io_error);
                }
                if tell(self.user) != pos {
                    return Err(BAD_STREAM);
                }
            }
            if read(bytes.as_mut_ptr().cast(), bytes.len(), self.user) != 0 {
                return Err(io_error);
            }
            if tell(self.user) != last {
                return Err(BAD_STREAM);
            }
        }
        Ok(())
    }

    // Read meta children individually so idat need not be fetched at open.
    // If it also carries descriptors, metadata or multiple item extents we
    // still need the original complete metadata snapshot.
    fn read_meta(&mut self, start: u64, out: &mut [u8], from: usize) -> Result<()> {
        let read = |range: Range<usize>, dst: &mut [u8]| {
            self.read_header(start + (range.start - from) as u64, &mut dst[range])
        };
        if out.len() - from < 4 {
            return Err(BAD_META);
        }
        read(from..from + 4, out)?;
        let mut pos = from + 4;
        let mut pending = None;
        // Bound callback traffic even if a meta has many tiny children.
        for _ in 0..1000 {
            if out.len() - pos < 8 {
                break;
            }
            read(pos..pos + 8, out)?;
            if out[pos..pos + 4] == 1u32.to_be_bytes() {
                if out.len() - pos < 16 {
                    return Err(BAD_META);
                }
                read(pos + 8..pos + 16, out)?;
            }
            let child = heif_core::Boxes::new(&out[pos..])
                .next()
                .ok_or(BAD_META)?
                .map_err(Failure::from)?;
            let begin = pos + child.payload_offset;
            pos = begin + child.payload.len();
            if &child.kind == b"idat" && pending.is_none() && pos > begin {
                pending = Some(begin..pos);
            } else {
                read(begin..pos, out)?;
            }
        }
        read(pos..out.len(), out)?;
        if let Some(dst) = pending {
            let index = ImageIndex::parse(out).map_err(Failure::from)?;
            if let [info] = index.items() {
                if &info.kind == b"unci" && !info.protected {
                    // A borrowed exact match excludes split extents, shared
                    // auxiliary data and nonzero offsets into the payload.
                    if let Ok(item) = index.resolve(info.id) {
                        if std::ptr::eq(item.data.as_ref(), &out[dst.clone()]) {
                            self.idat = Some(Idat {
                                id: info.id,
                                start: start + (dst.start - from) as u64,
                                dst,
                            });
                            return Ok(());
                        }
                    }
                }
            }
            read(dst, out)?;
        }
        Ok(())
    }

    // Traverse top-level headers by declared length. Sparse media or padding
    // never require a destination allocation the size of a file offset.
    fn scan(&mut self, mut meta: Option<&mut Vec<u8>>) -> Result<Layout> {
        let mut movie = None;
        let mut fragmented = false;
        let mut mini = false;
        let mut found = meta.is_none();
        if self.next == 0 {
            self.covered = self.request(0, INITIAL)?;
            if self.covered < HEADER {
                return Err(BAD_STREAM);
            }
        }
        while self.next < MAX_POS {
            let start = self.next;
            let probe = start
                .checked_add(HEADER)
                .filter(|&n| n <= MAX_POS)
                .ok_or(BAD_STREAM)?;
            if self.covered < probe {
                self.covered = self.request(start, probe)?;
            }
            if self.covered < start + 8 {
                break;
            }
            self.headers += 1;
            if self.headers > 1000 {
                return Err(Failure::Limit.into());
            }
            let mut buf = [0u8; 16];
            self.read_header(start, &mut buf[..8])?;
            let short = u32::from_be_bytes(buf[..4].try_into().unwrap());
            let kind: [u8; 4] = buf[4..8].try_into().unwrap();
            let mut header = 8;
            let size = match short {
                0 if start == 0 => return Err(Failure::NoFileType.into()),
                0 if &kind == b"mdat" => MAX_POS - start,
                0 => self
                    .request(start, MAX_POS)?
                    .checked_sub(start)
                    .ok_or(BAD_STREAM)?,
                1 => {
                    if self.covered < start + 16 {
                        return Err(Failure::Truncated.into());
                    }
                    self.read_header(start + 8, &mut buf[8..])?;
                    header = 16;
                    u64::from_be_bytes(buf[8..].try_into().unwrap())
                }
                n => u64::from(n),
            };
            if size < header as u64 {
                return Err(BAD_STREAM);
            }
            let end = start
                .checked_add(size)
                .filter(|&n| n <= MAX_POS)
                .ok_or(BAD_STREAM)?;
            if start == 0 && (&kind != b"ftyp" || end > self.covered) {
                return Err(Failure::NoFileType.into());
            }
            self.next = end;
            match &kind {
                b"moov" => {
                    if movie.replace(start..end).is_some() {
                        return Err(BAD_STREAM);
                    }
                }
                b"moof" => fragmented = true,
                b"mini" => mini = true,
                _ => {}
            }
            if &kind == b"mdat" {
                self.media.push(start + header as u64..end);
            }
            if start == 0 || &kind == b"meta" {
                let out = meta.as_deref_mut().ok_or(BAD_META)?;
                if found {
                    return Err(BAD_META);
                }
                if end > self.covered {
                    self.covered = self.request(start, end)?;
                    if self.covered < end {
                        return Err(BAD_META);
                    }
                }
                let size = usize::try_from(size).map_err(|_| Failure::Limit)?;
                let from = out.len();
                grow(out, size)?;
                out[from..from + header].copy_from_slice(&buf[..header]);
                // A size-to-EOF meta is no longer the last box in our snapshot.
                if short == 0 {
                    out[from..from + 4].copy_from_slice(&(size as u32).to_be_bytes());
                }
                if &kind == b"meta" {
                    self.read_meta(start + header as u64, out, from + header)?;
                } else {
                    self.read_header(start + header as u64, &mut out[from + header..])?;
                }
                found = start != 0;
            }
        }
        // A sparse stbl cannot describe trun packets or an independent
        // still directory. Use the same bounded parser as memory input.
        if meta.is_some()
            && ((movie.is_some() && (found || fragmented))
                || (mini && meta.as_ref().and_then(|v| v.get(8..12)) == Some(b"mif3")))
        {
            return Ok(Layout::Complete);
        }
        if !found {
            if !fragmented
                && !self.media.is_empty()
                && meta.is_some_and(|v| {
                    matches!(v.get(8..12), Some(b"msf1" | b"hevc" | b"hevx" | b"avis"))
                })
            {
                return movie.map(Layout::Flat).ok_or(BAD_STREAM);
            }
            return Err(BAD_STREAM);
        }
        Ok(Layout::Still)
    }
}

fn grow(bytes: &mut Vec<u8>, n: usize) -> Result<()> {
    let end = bytes
        .len()
        .checked_add(n)
        .filter(|&n| n <= MAX_BYTES)
        .ok_or(Failure::Limit)?;
    bytes.try_reserve_exact(n).map_err(|_| ALLOCATION)?;
    bytes.resize(end, 0);
    Ok(())
}

pub(super) struct Stream {
    source: Mutex<Source>,
    metadata: Arc<Vec<u8>>,
    pub(crate) coded: Option<heif_core::ReaderPacketIndex>,
    mdat: usize,
    pending: Vec<Extent>,
    pub(crate) movie: Option<Box<crate::sequence::ReaderTrack>>,
}

impl Stream {
    /// The callback code and user data must stay live until the input's last
    /// handle is released and be usable from any calling decoding thread.
    /// The reader table itself is copied during this call.
    pub(super) unsafe fn open(
        table: *const Reader,
        user: *mut c_void,
        limit: u64,
        max_sequence_frames: u32,
    ) -> Result<Opened> {
        // SAFETY: The caller guarantees the declared table prefix and lifetime.
        let mut source = unsafe { Source::new(table, user) }?;
        let mut metadata = Vec::new();
        let layout = source.scan(Some(&mut metadata))?;
        if matches!(layout, Layout::Complete) {
            drop(metadata);
            return source.snapshot(limit).map(Opened::Complete);
        }
        if let Layout::Flat(range) = layout {
            let len = usize::try_from(range.end - range.start).map_err(|_| Failure::Limit)?;
            let from = metadata.len();
            if len as u64 > limit || source.request(range.start, range.end)? < range.end {
                return Err(BAD_STREAM);
            }
            grow(&mut metadata, len)?;
            source.read_header(range.start, &mut metadata[from..])?;
            let metadata = Arc::new(metadata);
            let (movie, coded) =
                match crate::sequence::ReaderTrack::new(&metadata, &source.media, limit) {
                    Ok(index) => (Some(Box::new(index)), None),
                    Err(e) if e.code == crate::UNSUPPORTED.code => {
                        let limits = heif_core::SequenceLimits {
                            max_index_bytes: limit
                                .checked_sub(metadata.len() as u64)
                                .filter(|n| *n != 0)
                                .ok_or(Failure::Limit)?,
                            max_sequence_frames,
                        };
                        let ranges = source
                            .media
                            .iter()
                            .map(|r| {
                                let start = usize::try_from(r.start).map_err(|_| Failure::Limit)?;
                                Ok(start..usize::try_from(r.end).unwrap_or(usize::MAX))
                            })
                            .collect::<Result<Vec<_>>>()?;
                        let index =
                            heif_core::ReaderPacketIndex::new(metadata.clone(), &ranges, limits)
                                .map_err(Failure::from)?;
                        (None, Some(index))
                    }
                    Err(e) => return Err(e),
                };
            return Ok(Opened::Sparse(Arc::new(Self {
                source: Mutex::new(source),
                metadata,
                mdat: 0,
                pending: Vec::new(),
                movie,
                coded,
            })));
        }
        let (descriptors, pending) = extents(&metadata)?;
        let mdat = metadata.len();
        grow(&mut metadata, 9)?;
        metadata[mdat + 4..mdat + 8].copy_from_slice(b"mdat");
        // ImageIndex resolves the properties and checks that each coded
        // location is in bounds. A single byte suffices for these queries.
        // No space is allocated for unselected pictures or sparse holes.
        for extent in &pending {
            extent.patch(&mut metadata, mdat + 8, 1);
        }
        source.materialize(&mut metadata, mdat, descriptors.iter(), limit)?;
        Ok(Opened::Sparse(Arc::new(Self {
            source: Mutex::new(source),
            metadata: Arc::new(metadata),
            coded: None,
            mdat,
            pending,
            movie: None,
        })))
    }

    /// The metadata snapshot has placeholder extents. Only a write needs
    /// the complete original file, including any unselected items.
    pub(super) fn snapshot(&self, limit: usize) -> Result<Vec<u8>> {
        self.source
            .try_lock()
            .map_err(|_| BAD_STREAM)?
            .snapshot(limit as u64)
    }
}

impl Source {
    fn snapshot(&self, limit: u64) -> Result<Vec<u8>> {
        let cap = limit.min(MAX_BYTES as u64);
        let mut end = self.next;
        if end == MAX_POS {
            // A final size-zero mdat extends through EOF.
            end = self.request(0, cap + 1)?;
        }
        if end > cap {
            return Err(Failure::Limit.into());
        }
        if end == 0 || self.covered > end || self.request(0, end)? < end {
            return Err(Failure::Truncated.into());
        }
        let mut file = Vec::new();
        grow(&mut file, end as usize)?;
        self.read(0, &mut file)?;
        Ok(file)
    }
}

impl Stream {
    pub(crate) fn header(&self) -> Arc<Vec<u8>> {
        self.metadata.clone()
    }

    // The movie index has validated all sample ranges against the local mdats.
    pub(crate) fn read_packet(&self, range: &Range<usize>, limit: usize) -> Result<Vec<u8>> {
        if range.len() > limit {
            return Err(Failure::Limit.into());
        }
        let mut packet = Vec::new();
        grow(&mut packet, range.len())?;
        self.read_range(range, &mut packet)?;
        Ok(packet)
    }

    fn read_range(&self, range: &Range<usize>, dst: &mut [u8]) -> Result<()> {
        let (start, end) = (range.start as u64, range.end as u64);
        let source = self.source.try_lock().map_err(|_| BAD_STREAM)?;
        if source.request(start, end)? < end {
            return Err(Failure::Truncated.into());
        }
        source.read(start, dst)
    }

    pub(super) fn metadata(&self) -> &[u8] {
        &self.metadata
    }

    pub(super) fn load(&self, id: u32, limit: u64, tile: Option<(u32, u32)>) -> Result<Vec<u8>> {
        let index = ImageIndex::parse(&self.metadata).map_err(Failure::from)?;
        let selected = selected_inputs(&index, id)?;
        self.load_matching(|item| selected.contains(&item), limit, tile)
    }

    // Item and metadata queries do not need unrelated auxiliary bitstreams.
    pub(super) fn load_item(&self, id: u32, limit: u64) -> Result<Vec<u8>> {
        self.load_matching(|item| item == id, limit, None)
    }

    fn load_matching(
        &self,
        selected: impl Fn(u32) -> bool,
        limit: u64,
        tile: Option<(u32, u32)>,
    ) -> Result<Vec<u8>> {
        let mut output = Vec::new();
        output
            .try_reserve_exact(self.metadata.len())
            .map_err(|_| ALLOCATION)?;
        output.extend_from_slice(&self.metadata);
        let mut source = self.source.lock().map_err(|_| BAD_STREAM)?;
        if let Some(idat) = source.idat.as_ref().filter(|v| selected(v.id)) {
            if idat.dst.len() as u64 > limit {
                return Err(Failure::Limit.into());
            }
            let ranges = if let Some((x, y)) = tile {
                let index = ImageIndex::parse(&self.metadata).map_err(Failure::from)?;
                let item = index.resolve(idat.id).map_err(Failure::from)?;
                // Transformed coordinates are mapped later by the tile reader.
                if item.has_transform {
                    None
                } else {
                    item.uncompressed_tile_ranges(x, y)
                        .map_err(|err| match err {
                            ItemError::Invalid("uncompressed tile index") => crate::ffi::BAD,
                            _ => Failure::from(err).into(),
                        })?
                }
            } else {
                None
            };
            let dst = &mut output[idat.dst.clone()];
            if let Some(ranges) = ranges {
                for range in ranges {
                    let start = idat.start + range.start as u64;
                    source.read(start, dst.get_mut(range).ok_or(BAD_STREAM)?)?;
                }
            } else {
                source.read(idat.start, dst)?;
            }
        }
        let extents = self.pending.iter().filter(|s| selected(s.id));
        source.materialize(&mut output, self.mdat, extents, limit)?;
        Ok(output)
    }
}

/// The selected coded image, its alpha, and all transitive dimg inputs.
/// Apply the same closure to callback reads and allocation limits.
pub(super) fn selected_inputs(index: &ImageIndex<'_>, id: u32) -> Result<BTreeSet<u32>> {
    let mut inputs = BTreeMap::<u32, Vec<u32>>::new();
    let mut has_aux = BTreeSet::new();
    for edge in index.references() {
        match &edge.kind {
            b"dimg" => inputs.entry(edge.from).or_default().push(edge.to),
            b"auxl" => {
                has_aux.insert(edge.to);
            }
            _ => (),
        }
    }
    // An explicit stack and a visited set bound even cyclic references.
    let mut pending = vec![id];
    let mut selected = BTreeSet::new();
    while let Some(next) = pending.pop() {
        if selected.insert(next) {
            if has_aux.contains(&next) {
                pending.extend(index.alpha_image_id(next).map_err(Failure::from)?);
            }
            if let Some(children) = inputs.get(&next) {
                pending.extend(children);
            }
        }
    }
    Ok(selected)
}

struct Extent {
    id: u32,
    empty_identity: bool,
    start: u64,
    len: usize,
    base: Range<usize>,
    offset: Range<usize>,
    length: Range<usize>,
}

impl Extent {
    fn patch(&self, bytes: &mut [u8], dest: usize, len: usize) {
        let field = if self.offset.is_empty() {
            self.base.clone()
        } else {
            bytes[self.base.clone()].fill(0);
            self.offset.clone()
        };
        let n = field.len();
        bytes[field].copy_from_slice(&(dest as u64).to_be_bytes()[8 - n..]);
        let n = self.length.len();
        bytes[self.length.clone()].copy_from_slice(&(len as u64).to_be_bytes()[8 - n..]);
    }
}

// Store field offsets rather than pointers into a Vec that will grow. The
// in-memory parser validates the widths. An extent's length field follows
// its offset field directly, even when either has a width of zero.
fn extents(bytes: &[u8]) -> Result<(Vec<Extent>, Vec<Extent>)> {
    let index = super::decode::parse_index(bytes)?;
    let meta = heif_core::Boxes::new(bytes)
        .flatten()
        .find(|b| &b.kind == b"meta")
        .ok_or(BAD_META)?;
    let iloc = heif_core::Boxes::new(meta.payload.get(4..).ok_or(BAD_META)?)
        .flatten()
        .find(|b| &b.kind == b"iloc")
        .ok_or(BAD_META)?;
    let width = usize::from(iloc.payload.get(4).ok_or(BAD_META)? & 15);
    let (mut descriptors, mut coded) = (Vec::new(), Vec::new());
    let field = |slice: &[u8]| {
        let start = slice.as_ptr() as usize - bytes.as_ptr() as usize;
        start..start + slice.len()
    };
    index
        .visit_extents(|id, count, method, start, len, base, offset| {
            if method != 0 {
                return Ok(());
            }
            let Some(item) = index.item(id).filter(|i| !i.protected) else {
                return Ok(());
            };
            if offset.is_empty() && base.is_empty() {
                return Err(ItemError::Invalid("missing file offset"));
            }
            let group = if matches!(&item.kind, b"grid" | b"iovl") {
                &mut descriptors
            } else {
                &mut coded
            };
            let offset = field(offset);
            group.try_reserve(1).map_err(|_| ItemError::Limit)?;
            group.push(Extent {
                id,
                empty_identity: item.kind == *b"iden" && count == 1 && width != 0 && len == 0,
                start: start as u64,
                len,
                base: field(base),
                length: offset.end..offset.end + width,
                offset,
            });
            Ok(())
        })
        .map_err(Failure::from)?;
    descriptors.sort_unstable_by_key(|p| p.start);
    coded.sort_unstable_by_key(|p| p.start);
    Ok((descriptors, coded))
}

impl Source {
    // Remap file-relative locations into one compact mdat. Method 1 offsets
    // remain relative to idat. Validate the original ranges as well, before
    // allocating or reading their payloads.
    fn materialize<'a>(
        &mut self,
        out: &mut Vec<u8>,
        mdat: usize,
        extents: impl Iterator<Item = &'a Extent>,
        limit: u64,
    ) -> Result<()> {
        let mut file_end = None;
        let mut at = out.len();
        let mut previous_end = 0u64;
        let mut spans = Vec::new();
        let mut identities = Vec::new();
        for extent in extents {
            let start = extent.start;
            // libheif writes a payload-free identity at the end of mdat.
            // Validate the source before moving it to the new end. A v1
            // reader can confirm that boundary without reporting file size.
            if extent.empty_identity {
                if start > self.next {
                    self.scan(None)?;
                }
                if !self.media.iter().any(|r| r.end == start)
                    || (self.table.wait_for_file_size.is_some() && !self.reached(start)?)
                {
                    return Err(Failure::Truncated.into());
                }
                identities.try_reserve(1).map_err(|_| ALLOCATION)?;
                identities.push(extent);
                continue;
            }
            let len = if extent.len == 0 {
                if file_end.is_none() {
                    file_end = Some(self.request(0, MAX_POS)?);
                }
                file_end
                    .and_then(|size| size.checked_sub(start))
                    .and_then(|n| usize::try_from(n).ok())
                    .ok_or(Failure::Truncated)?
            } else {
                extent.len
            };
            if len as u64 > limit {
                return Err(Failure::Limit.into());
            }
            let end = start
                .checked_add(len as u64)
                .filter(|&n| n <= MAX_POS && n > start)
                .ok_or(BAD_STREAM)?;
            // Preserve any overlap in the packed ranges, including shared tiles.
            let shared = previous_end.saturating_sub(start);
            let dest = at
                .checked_sub(shared as usize)
                .filter(|&n| n >= out.len())
                .ok_or(BAD_STREAM)?;
            let after = dest
                .checked_add(len)
                .filter(|&n| n <= MAX_BYTES)
                .ok_or(Failure::Limit)?;
            if (after - out.len()) as u64 > limit {
                return Err(Failure::Limit.into());
            }
            extent.patch(out, dest, len);
            if self.table.wait_for_file_size.is_some() && !self.reached(end)? {
                return Err(Failure::Truncated.into());
            }
            if end > self.next {
                self.scan(None)?;
            }
            if !self.media.iter().any(|r| r.start <= start && end <= r.end) {
                return Err(Failure::Truncated.into());
            }
            if end > previous_end {
                spans.try_reserve(1).map_err(|_| ALLOCATION)?;
                spans.push((start + shared, at..after));
                at = after;
                previous_end = end;
            }
        }
        for extent in identities {
            extent.patch(out, at, 0);
        }
        grow(out, at - out.len())?;
        out[mdat..mdat + 4].copy_from_slice(&((at - mdat) as u32).to_be_bytes());
        for (start, dest) in spans {
            let end = start + dest.len() as u64;
            if self.table.request_range.is_some() && self.request(start, end)? < end {
                return Err(Failure::Truncated.into());
            }
            self.read(start, &mut out[dest])?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Ends before the first v2 slot, as in applications built against old headers.
    #[repr(C)]
    struct V1 {
        version: c_int,
        tell: unsafe extern "C" fn(*mut c_void) -> i64,
        read: unsafe extern "C" fn(*mut c_void, usize, *mut c_void) -> c_int,
        seek: unsafe extern "C" fn(i64, *mut c_void) -> c_int,
        wait: unsafe extern "C" fn(i64, *mut c_void) -> c_uint,
    }

    const SPARSE: u64 = 1 << 33;
    const TAIL: &[u8] = b"\0\0\0\x0cmdatABCD";

    struct State {
        pos: u64,
        prefix: Vec<u8>,
        payload_reads: usize,
    }

    unsafe extern "C" fn tell(user: *mut c_void) -> i64 {
        // SAFETY: The test passes a live State and serializes callbacks.
        unsafe { (*user.cast::<State>()).pos as i64 }
    }

    unsafe extern "C" fn seek(pos: i64, user: *mut c_void) -> c_int {
        // SAFETY: The test passes a live State and serializes callbacks.
        unsafe { (*user.cast::<State>()).pos = pos as u64 };
        0
    }

    unsafe extern "C" fn wait(end: i64, _: *mut c_void) -> c_uint {
        if end as u64 <= SPARSE + TAIL.len() as u64 {
            0
        } else {
            2
        }
    }

    unsafe extern "C" fn read(dst: *mut c_void, len: usize, user: *mut c_void) -> c_int {
        // SAFETY: The test passes a live State and serializes callbacks.
        let s = unsafe { &mut *user.cast::<State>() };
        let data = if s.pos >= SPARSE {
            s.payload_reads += usize::from(s.pos >= SPARSE + 8);
            TAIL.get((s.pos - SPARSE) as usize..)
        } else {
            s.prefix.get(s.pos as usize..)
        };
        let Some(bytes) = data.and_then(|b| b.get(..len)) else {
            return 1;
        };
        // SAFETY: Source::read supplies a separate writable buffer of len bytes.
        unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), dst.cast(), len) };
        s.pos += len as u64;
        0
    }

    #[test]
    #[cfg(target_pointer_width = "64")]
    fn sparse_v1_reorders_extents_and_serializes_concurrent_loads() {
        let mut prefix = b"\0\0\0\x10ftypavif\0\0\0\0\
            \0\0\0\x7fmeta\0\0\0\0\
            \0\0\0\x14hdlr\0\0\0\0\0\0\0\0pict\
            \0\0\0\x0epitm\0\0\0\0\0\x01\
            \0\0\0\x23iinf\0\0\0\0\0\x01\0\0\0\x15infe\x02\0\0\0\0\x01\0\0av01\0\
            \0\0\0\x2eiloc\0\0\0\0\x84\0\0\x01\0\x01\0\0\0\x02"
            .to_vec();
        for start in [SPARSE + 10, SPARSE + 8] {
            prefix.extend(start.to_be_bytes());
            prefix.extend(2u32.to_be_bytes());
        }
        let hole = SPARSE - prefix.len() as u64;
        prefix.extend(b"\0\0\0\x01free");
        prefix.extend(hole.to_be_bytes());
        let mut state = State {
            pos: 0,
            prefix,
            payload_reads: 0,
        };
        let table = V1 {
            version: 1,
            tell,
            read,
            seek,
            wait,
        };
        // SAFETY: The v1 table is live during open. State outlives stream and
        // the worker threads, which only access it via the serialized callbacks.
        let stream = unsafe {
            Stream::open(
                std::ptr::from_ref(&table).cast(),
                std::ptr::from_mut(&mut state).cast(),
                u64::MAX,
                0,
            )
        }
        .ok()
        .unwrap();
        let super::Opened::Sparse(stream) = stream else {
            panic!("materialized sparse image")
        };
        assert!(stream.metadata().len() < 160);
        assert_eq!(stream.load(1, 3, None).err().unwrap().subcode, 1000);
        std::thread::scope(|scope| {
            for _ in 0..4 {
                scope.spawn(|| {
                    let bytes = stream.load(1, 4, None).ok().unwrap();
                    let mut decoded = Vec::new();
                    ImageIndex::parse(&bytes)
                        .unwrap()
                        .visit_extents(|_, _, _, start, len, _, _| {
                            decoded.extend_from_slice(&bytes[start..start + len]);
                            Ok(())
                        })
                        .unwrap();
                    assert_eq!(decoded, b"CDAB");
                });
            }
        });
        drop(stream);
        assert_eq!(state.payload_reads, 8);
    }

    #[test]
    fn incomplete_v2_callback_table_is_rejected_before_invocation() {
        let table = Reader {
            reader_api_version: 2,
            get_position: Some(tell),
            read: Some(read),
            wait_for_file_size: Some(wait),
            ..Reader::default()
        };
        // SAFETY: Source::new only inspects the live v2 table, and does not
        // dispatch callbacks on this malformed table.
        let result = unsafe { Source::new(&table, std::ptr::null_mut()) };
        assert_eq!(result.err().unwrap().subcode, NULL.subcode);
    }
}
