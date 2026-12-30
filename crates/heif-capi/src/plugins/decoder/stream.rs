// SPDX-License-Identifier: LGPL-3.0-or-later
//! Sequence callbacks retain a codec session between C calls. Stream owns the
//! registration so unregistering a plugin cannot invalidate a delayed poll.
use super::*;
use crate::options::Settings;

pub(crate) struct Stream {
    // Field order matters: call free_decoder before dropping the module
    // and the limits object supplied at construction time.
    state: State,
    selected: Selected,
    limits: Box<Limits>,
    // Derived limits may point at the registered root until free_decoder.
    _account: Option<std::sync::Arc<crate::limits::Budget>>,
}

// SAFETY: the C plugin ABI permits calls from library worker threads. The
// session is never shared without the per-track mutex, including its Drop.
unsafe impl Send for Stream {}

// The callback's diagnostic can live inside a short-lived decoder. Never
// hand out a pointer into a released session or an unloaded plugin.
fn status(result: Error) -> Result<(), Error> {
    if result.code == 0 {
        Ok(())
    } else {
        Err(error(
            result.code,
            result.subcode,
            c"Sequence decoder plugin error",
        ))
    }
}

impl Stream {
    pub(crate) fn open(selected: Selected, o: &Settings, limits: Limits) -> Result<Self, Error> {
        let mut limits = Box::new(limits);
        if let Some(budget) = &o.budget {
            limits.parent = budget.as_limits();
        }
        let cfg = Config {
            format: selected.format,
            strict: o.strict.into(),
            threads: o.codec_threads,
            limits: &*limits,
        };
        let mut state = ptr::null_mut();
        // SAFETY: registration pins a versioned decoder table. Version 5
        // defines the complete streaming interface. Null legacy constructors
        // signal dummy plugins even when the newer factory is non-null.
        unsafe {
            let base = &*selected.module.raw.cast::<V1>();
            if base.version < 5 || base.new.is_none() {
                return Err(error(
                    11,
                    6003,
                    c"Sequence decoding requires a version 5 decoder",
                ));
            }
            let v = &*selected.module.raw.cast::<V5>();
            let free = base.free.ok_or(UNSUPPORTED)?;
            status(v.new.ok_or(UNSUPPORTED)?(&mut state, &cfg))?;
            if state.is_null() {
                return Err(error(7, 0, c"Decoder returned a null context"));
            }
            Ok(Self {
                state: State(state, free),
                selected,
                limits,
                _account: o.budget.clone(),
            })
        }
    }
    fn callbacks(&self) -> &V5 {
        // SAFETY: open verified the version and the module is retained.
        unsafe { &*self.selected.module.raw.cast::<V5>() }
    }
    pub(crate) fn push(&mut self, bytes: &[u8], user: usize) -> Result<(), Error> {
        let v = self.callbacks();
        // SAFETY: the sample data remains available throughout the callback.
        // A codec must copy retained bytes, as with libheif's temporary packet.
        unsafe {
            status(if let Some(push) = v.push {
                push(self.state.0, bytes.as_ptr(), bytes.len(), user)
            } else {
                v.base.base.base.base.push.ok_or(UNSUPPORTED)?(
                    self.state.0,
                    bytes.as_ptr(),
                    bytes.len(),
                )
            })
        }
    }
    pub(crate) fn flush(&mut self) -> Result<(), Error> {
        // SAFETY: a live decoder is flushed at most once per input run.
        unsafe { status(self.callbacks().flush.ok_or(UNSUPPORTED)?(self.state.0)) }
    }
    pub(crate) fn poll(&mut self) -> Result<Option<(Image, usize)>, Error> {
        let v = self.callbacks();
        let mut image = ptr::null_mut();
        let mut user = 0;
        // SAFETY: writable slots are valid for this call, limits are stable
        // through free_decoder. Successful non-null images transfer ownership.
        unsafe {
            status(if let Some(next) = v.next {
                next(self.state.0, &mut image, &mut user, &*self.limits)
            } else if let Some(next) = v.base.next {
                next(self.state.0, &mut image, &*self.limits)
            } else {
                v.base.base.base.base.decode.ok_or(UNSUPPORTED)?(self.state.0, &mut image)
            })?;
            if image.is_null() {
                Ok(None)
            } else {
                Ok(Some((*Box::from_raw(image), user)))
            }
        }
    }
}
