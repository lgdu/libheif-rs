// SPDX-License-Identifier: LGPL-3.0-or-later
use super::{
    Area, Borrowed, Context, DecodeError, Decoder, Format, Picture, Queued, check, de265_decode,
    de265_flush_data, de265_peek_next_picture,
};
use heif_core::HeicTrack;
use std::ffi::c_int;

unsafe extern "C" {
    fn de265_get_image_PTS(pic: Picture) -> i64;
    fn de265_get_warning(ctx: Context) -> c_int;
}

impl Decoder<'_> {
    pub(crate) fn flush(&mut self) -> Result<(), DecodeError> {
        // SAFETY: the context is exclusively borrowed. No picture is held.
        check(unsafe { de265_flush_data(self.ctx.as_ptr()) })
    }

    // Pump the current queue until a picture, a request for more input,
    // or EOF. A returned pointer is valid only until the next queue change.
    fn pump(&mut self) -> Result<Option<Picture>, DecodeError> {
        const WAITING_FOR_INPUT: c_int = 13;
        const IMAGE_BUFFER_FULL: c_int = 9;
        let ctx = self.ctx.as_ptr();
        // A decode step consumes a NAL or completes decoder work. Bound
        // even a stalled plugin signaling "more" without producing output.
        // Both a 4096-unit config and a 4096-unit sample can be queued.
        for _ in 0..16384 {
            let mut more = 0;
            // SAFETY: the decoder owns a live context, and more is writable.
            // The queue is never advanced while a peek is being consumed.
            unsafe {
                let pic = de265_peek_next_picture(ctx);
                if !pic.is_null() {
                    return Ok(Some(pic));
                }
                let status = de265_decode(ctx, &mut more);
                loop {
                    match de265_get_warning(ctx) {
                        0 => break,
                        1000 | 1022 => continue, // no WPP, or reduced worker count
                        _ => return Err(DecodeError::Codec),
                    }
                }
                let pic = de265_peek_next_picture(ctx);
                if status != 0 && status != WAITING_FOR_INPUT && status != IMAGE_BUFFER_FULL {
                    return Err(DecodeError::Codec);
                }
                if !pic.is_null() {
                    return Ok(Some(pic));
                }
                if status == IMAGE_BUFFER_FULL {
                    return Err(DecodeError::Codec);
                }
                if status == WAITING_FOR_INPUT || more == 0 {
                    return Ok(None);
                }
            }
        }
        Err(DecodeError::Limit)
    }

    // A codec may suppress a non-output picture itself or return it in
    // POC order. Drop only explicitly marked sample tags, never an
    // unexpected visible picture. The queue guard releases each peek.
    fn visible(&mut self, track: &HeicTrack<'_>) -> Result<Option<Picture>, DecodeError> {
        while let Some(pic) = self.pump()? {
            // SAFETY: pump returned a live peek and the queue is untouched.
            let tag = unsafe { de265_get_image_PTS(pic) };
            if !usize::try_from(tag)
                .ok()
                .and_then(|n| n.checked_sub(1))
                .and_then(|i| track.samples().get(i))
                .is_some_and(|s| s.duration == 0)
            {
                return Ok(Some(pic));
            }
            drop(Queued(self));
        }
        Ok(None)
    }

    pub(crate) fn receive<T>(
        &mut self,
        track: &HeicTrack<'_>,
        index: usize,
        format: Format,
        consume: fn(&Borrowed<'_, '_>) -> Result<T, DecodeError>,
    ) -> Result<Option<T>, DecodeError> {
        let Some(pic) = self.visible(track)? else {
            return Ok(None);
        };
        let queued = Queued(self);
        let (width, height) = track
            .sample_dimensions(index)
            .ok_or(DecodeError::Invalid("sample dimensions"))?;
        // SAFETY: pump only returns a non-null peek. The queue guard
        // retains it through all plane checks and the synchronous copy.
        let picture = unsafe {
            if de265_get_image_PTS(pic) != index as i64 + 1 {
                return Err(DecodeError::Invalid("HEVC output sample order"));
            }
            let area = Area {
                left: 0,
                top: 0,
                width,
                height,
            };
            queued.0.borrow_queued(
                pic,
                (width, height),
                track.sample_color(index),
                area,
                format,
            )?
        };
        consume(&picture).map(Some)
    }

    pub(crate) fn check_end(&mut self, track: &HeicTrack<'_>) -> Result<(), DecodeError> {
        if self.visible(track)?.is_some() {
            let _queued = Queued(self);
            return Err(DecodeError::Invalid("extra HEVC output picture"));
        }
        Ok(())
    }
}
