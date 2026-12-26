// SPDX-License-Identifier: LGPL-3.0-or-later
use super::{DecodeError, Format, HeicTrack, native};
use crate::{DecoderBackend, PlaneView};
type Result<T> = std::result::Result<T, DecodeError>;

pub(super) enum Codec {
    Native(native::Decoder<'static>),
    #[cfg(heif_alt)]
    Ffmpeg(PacketDecoder),
}

impl Codec {
    pub(super) fn new(backend: DecoderBackend, threads: u32) -> Result<Self> {
        if backend == crate::backend::DEFAULT {
            return Ok(Self::Native(native::Decoder::new(threads, None)?));
        }
        #[cfg(heif_alt)]
        {
            Ok(Self::Ffmpeg(PacketDecoder {
                decoder: crate::backend::Decoder::new(backend, threads, crate::MAX_PIXELS)?,
                packets: Default::default(),
                last: false,
                bytes: 0,
            }))
        }
        #[cfg(not(heif_alt))]
        Err(DecodeError::BackendUnavailable(backend))
    }

    pub(super) fn push(&mut self, nal: &[u8]) -> Result<()> {
        self.push_at(nal, 0)
    }
    pub(super) fn push_at(&mut self, nal: &[u8], tag: i64) -> Result<()> {
        match self {
            Self::Native(d) => d.push_at(nal, tag),
            #[cfg(heif_alt)]
            Self::Ffmpeg(d) => d.push(nal, tag),
        }
    }
    pub(super) fn flush(&mut self) -> Result<()> {
        match self {
            Self::Native(d) => d.flush(),
            #[cfg(heif_alt)]
            Self::Ffmpeg(d) => {
                d.last = true;
                Ok(())
            }
        }
    }
    pub(super) fn receive<T>(
        &mut self,
        t: &HeicTrack<'_>,
        index: usize,
        format: Format,
        consume: fn(PlaneView<'_>) -> Result<T>,
    ) -> Result<Option<T>> {
        match self {
            Self::Native(d) => d.receive(t, index, format, consume),
            #[cfg(heif_alt)]
            Self::Ffmpeg(d) => d.receive(t, Some(index), format, consume),
        }
    }
    pub(super) fn check_end(&mut self, t: &HeicTrack<'_>, format: Format) -> Result<()> {
        match self {
            Self::Native(d) => {
                let _ = format;
                d.check_end(t)
            }
            #[cfg(heif_alt)]
            Self::Ffmpeg(d) => {
                d.receive(t, None, format, |_| Ok(()))?;
                if !d.decoder.is_draining() {
                    return Err(DecodeError::Invalid("incomplete HEVC drain"));
                }
                Ok(())
            }
        }
    }
}

// libavcodec needs one Annex B access unit per packet. Combine the hvcC
// parameter sets (tag zero) with the first submitted picture. Leading pictures
// can queue several packets before the caller asks for the first output.
#[cfg(heif_alt)]
pub(super) struct PacketDecoder {
    decoder: crate::backend::Decoder,
    packets: std::collections::VecDeque<(i64, Vec<u8>)>,
    bytes: usize,
    last: bool,
}
#[cfg(heif_alt)]
impl PacketDecoder {
    fn push(&mut self, nal: &[u8], tag: i64) -> Result<()> {
        self.bytes = self
            .bytes
            .checked_add(nal.len() + 4)
            .filter(|n| *n <= 256 << 20)
            .ok_or(DecodeError::Limit)?;
        if self
            .packets
            .back()
            .is_none_or(|(last, _)| *last != 0 && *last != tag)
        {
            self.packets.push_back((tag, Vec::new()));
        }
        let (id, packet) = self.packets.back_mut().unwrap();
        *id = tag;
        crate::backend::append_nal(packet, nal)
    }
    fn receive<T>(
        &mut self,
        t: &HeicTrack<'_>,
        want: Option<usize>,
        format: Format,
        consume: fn(PlaneView<'_>) -> Result<T>,
    ) -> Result<Option<T>> {
        loop {
            if let Some(frame) = self.decoder.receive()? {
                let n = frame.index()?;
                let sample = t
                    .samples()
                    .get(n)
                    .ok_or(DecodeError::Invalid("HEVC output sample tag"))?;
                if sample.duration == 0 {
                    continue;
                }
                if Some(n) != want {
                    return Err(DecodeError::Invalid("HEVC output sample order"));
                }
                let size = t
                    .sample_dimensions(n)
                    .ok_or(DecodeError::Invalid("sample dimensions"))?;
                return consume(frame.view(size, format, t.sample_color(n))?).map(Some);
            }
            // An initial receive can precede the first sample. Keep the
            // untagged parameter sets queued until its VCL arrives.
            if self.packets.front().is_some_and(|(tag, _)| *tag == 0) {
                return Ok(None);
            }
            if let Some((tag, data)) = self.packets.pop_front() {
                self.bytes -= data.len();
                let index = usize::try_from(tag)
                    .ok()
                    .and_then(|v| v.checked_sub(1))
                    .ok_or(DecodeError::Invalid("HEVC picture tag"))?;
                self.decoder.packet(&data, index)?;
            } else if self.last && !self.decoder.is_draining() {
                self.decoder.drain()?;
            } else {
                return Ok(None);
            }
        }
    }
}
