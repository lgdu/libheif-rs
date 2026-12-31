// SPDX-License-Identifier: LGPL-3.0-or-later
//! The public ordinal and the native reorder buffers belong to one cursor.
//! Fetch compressed bytes only as the decoder consumes them.
use super::*;
use heif_core::{ItemError, PacketSource};

struct Input {
    stream: Arc<crate::reader::Stream>,
    budget: Arc<crate::limits::Budget>,
    failure: Mutex<Option<(i32, i32)>>,
}

impl std::fmt::Debug for Input {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("C reader")
    }
}

struct Packet {
    bytes: Vec<u8>,
    _cost: crate::limits::Reservation,
}

impl AsRef<[u8]> for Packet {
    fn as_ref(&self) -> &[u8] {
        &self.bytes
    }
}

impl Input {
    fn load_packet(&self, track: u32, index: usize) -> Result<Packet, Error> {
        let map = self.stream.coded.as_ref().ok_or(BAD)?;
        let (range, _) = map.packet(track, index).map_err(Failure::from)?;
        let cost = self.budget.retain(range.len())?;
        let bytes = self.stream.read_packet(range, range.len())?;
        Ok(Packet { bytes, _cost: cost })
    }

    fn failure(&self) -> Option<Error> {
        self.failure
            .lock()
            .ok()?
            .map(|(code, sub)| error(code, sub, c"Cannot load sequence packet"))
    }
}

impl PacketSource for Input {
    fn load(&self, track: u32, index: usize) -> Result<Box<dyn AsRef<[u8]>>, ItemError> {
        // A transient reader error must never be treated as a bad sync
        // point. Stop this attempt, preserving the first C error for retry.
        if self.failure().is_some() {
            return Err(ItemError::Limit);
        }
        match self.load_packet(track, index) {
            Ok(packet) => Ok(Box::new(packet)),
            Err(err) => {
                *self.failure.lock().map_err(|_| ItemError::Limit)? = Some((err.code, err.subcode));
                Err(ItemError::Limit)
            }
        }
    }
}

pub(super) struct Playback {
    pub(super) decoder: heif_sequence::SequenceDecoder<'static>,
    input: Arc<Input>,
}

// SAFETY: the reader index admits only hvc1 and av01. The built-in HEVC
// and AV1 contexts have no thread affinity. All calls, including destruction,
// are exclusive and the callback stream serializes access to its user data.
unsafe impl Send for Playback {}

impl Playback {
    pub(super) fn new(t: &Track, id: u32) -> Result<Self, Error> {
        let input = Arc::new(Input {
            stream: t.reader.clone().ok_or(BAD)?,
            budget: t.budget.clone().ok_or(BAD)?,
            failure: Mutex::new(None),
        });
        let map = input.stream.coded.as_ref().ok_or(BAD)?;
        let data = input.stream.metadata();
        // SAFETY: Playback owns the stream and drops its private decoder
        // before the last possible reference to this immutable allocation.
        let header = unsafe { std::slice::from_raw_parts(data.as_ptr(), data.len()) };
        let movie = SequenceMovie::parse_for_libheif(header).map_err(Failure::from)?;
        let track = map
            .streaming_track(&movie, id, input.clone())
            .map_err(Failure::from)?;
        let decoder = heif_sequence::SequenceDecoder::indexed_for_libheif(track, 1)
            .map_err(|_| input.failure().unwrap_or(UNSUPPORTED))?;
        Ok(Self { decoder, input })
    }

    pub(super) fn failure(&self) -> Option<Error> {
        self.input.failure()
    }
}
