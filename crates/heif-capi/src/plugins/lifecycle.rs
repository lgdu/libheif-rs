// SPDX-License-Identifier: LGPL-3.0-or-later
//! Serialize the first load and final unload, never holding the state or
//! registry mutex across a native plugin callback.
use super::Error;
use std::sync::{Condvar, Mutex, MutexGuard};

struct State {
    users: usize,
    changing: Option<usize>,
}

static STATE: Mutex<State> = Mutex::new(State {
    users: 0,
    changing: None,
});
static READY: Condvar = Condvar::new();

fn state() -> Option<MutexGuard<'static, State>> {
    let mut state = STATE.lock().unwrap_or_else(|e| e.into_inner());
    while let Some(owner) = state.changing {
        // A plugin can call back into descriptor lookup from its init hook.
        // Concurrent discovery can itself be blocked on the re-entering hook.
        if owner == thread_key() || super::registry::in_callback() {
            return None;
        }
        state = READY.wait(state).unwrap_or_else(|e| e.into_inner());
    }
    Some(state)
}

struct Transition;
impl Transition {
    fn begin(mut state: MutexGuard<'_, State>) -> Self {
        state.changing = Some(thread_key());
        Self
    }
}
impl Drop for Transition {
    fn drop(&mut self) {
        STATE.lock().unwrap_or_else(|e| e.into_inner()).changing = None;
        READY.notify_all();
    }
}

pub(crate) fn ensure_initialized() {
    // Legacy APIs have no initialization error return. A later explicit
    // heif_init can retry and report the actual loading error.
    #[cfg(feature = "plugin-discovery")]
    let _ = initialize(false);
}

pub(crate) fn initialize(explicit: bool) -> Result<(), Error> {
    let Some(mut state) = state() else {
        return if explicit { Err(super::LOAD) } else { Ok(()) };
    };
    if state.users != 0 {
        if explicit {
            state.users = state.users.checked_add(1).ok_or(crate::ALLOCATION)?;
        }
        return Ok(());
    }
    #[cfg(feature = "plugin-discovery")]
    {
        let _transition = Transition::begin(state);
        discover()?;
        STATE.lock().unwrap_or_else(|e| e.into_inner()).users = 1;
    }
    #[cfg(not(feature = "plugin-discovery"))]
    {
        state.users = 1;
    }
    Ok(())
}

pub(crate) fn deinitialize() {
    let Some(mut state) = state() else { return };
    if state.users == 0 {
        return;
    }
    state.users -= 1;
    if state.users == 0 {
        let _transition = Transition::begin(state);
        super::clear();
    }
}

#[cfg(feature = "plugin-discovery")]
fn discover() -> Result<(), Error> {
    // Avoid loading native code from the environment in secure-execution mode.
    #[cfg(target_os = "linux")]
    {
        unsafe extern "C" {
            fn getauxval(kind: std::ffi::c_ulong) -> std::ffi::c_ulong;
        }
        // SAFETY: AT_SECURE is an integer key and requires no pointer arguments.
        if unsafe { getauxval(23) } != 0 {
            return Ok(());
        }
    }
    let mut acquired = Vec::new();
    for dir in super::directories() {
        if let Err(err) = super::scan(&dir, i32::MAX, |p| acquired.push(p)) {
            // Undo this scan only. Explicit registrations may predate heif_init.
            for p in acquired.into_iter().rev() {
                super::heif_unload_plugin(p);
            }
            return Err(err);
        }
    }
    Ok(())
}

// C applications can deinitialize in atexit, after Darwin has destroyed
// the Rust Thread handle. A const TLS byte has no destructor. Its address
// distinguishes overlapping transitions, including reentrant plugin hooks.
// No pointer escapes or is used after the owning transition completes.
pub(super) fn thread_key() -> usize {
    use std::cell::Cell;
    thread_local! {
        static KEY: Cell<u8> = const { Cell::new(0) };
    }
    KEY.with(|key| key.as_ptr().addr())
}
