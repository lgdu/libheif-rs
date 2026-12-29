// SPDX-License-Identifier: LGPL-3.0-or-later
//! A loaded plugin has two lifetimes. Load counts determine visibility, while
//! sessions and snapshots keep the callbacks (and their global state) alive.
use super::{Arc, Error, LOAD, Mutex, MutexGuard, PluginInfo, Registration, c_void, error};
use std::{
    sync::{Condvar, Weak},
    thread::{self, ThreadId},
};

// Addresses are used only for equality. The dlopen handle or the static table
// supplied by the caller pins them across registration and cleanup.
type Key = (usize, usize);

struct Slot {
    key: Key,
    state: State,
}
enum State {
    Changing(ThreadId),
    Active(Arc<Registration>, usize),
    Retained(Weak<Registration>),
}

static SLOTS: Mutex<Vec<Slot>> = Mutex::new(Vec::new());
static READY: Condvar = Condvar::new();

fn slots() -> MutexGuard<'static, Vec<Slot>> {
    SLOTS.lock().unwrap_or_else(|e| e.into_inner())
}

fn in_hook(entries: &[Slot]) -> bool {
    let current = thread::current().id();
    entries
        .iter()
        .any(|s| matches!(s.state, State::Changing(id) if id == current))
}

pub(super) fn in_callback() -> bool {
    in_hook(&slots())
}

/// One caller takes responsibility for configuring the table. Other loads of
/// the same module share that initialization, even across an explicit unload
/// with a live session. No mutex spans a native callback or dlclose.
pub(super) fn reserve(raw: *const c_void, info: *const PluginInfo) -> Result<bool, Error> {
    let key = (raw as usize, info as usize);
    let mut entries = slots();
    loop {
        let Some(entry) = entries.iter_mut().find(|s| s.key == key) else {
            entries.push(Slot {
                key,
                state: State::Changing(thread::current().id()),
            });
            return Ok(true);
        };
        match &mut entry.state {
            State::Active(_, count) => {
                if !info.is_null() {
                    *count = count.checked_add(1).ok_or(crate::ALLOCATION)?;
                }
                return Ok(false);
            }
            State::Retained(weak) => {
                if let Some(reg) = weak.upgrade() {
                    entry.state = State::Active(reg, 1);
                    return Ok(false);
                }
                // Last holder is entering Drop. Wait for cleanup to finish.
            }
            State::Changing(_) => {}
        }
        // A hook that re-enters the loader must not wait on its own
        // initialization or introduce a cycle with another hook.
        if in_hook(&entries) {
            return Err(LOAD);
        }
        entries = READY.wait(entries).unwrap_or_else(|e| e.into_inner());
    }
}

impl Registration {
    fn key(&self) -> Key {
        (self.raw as usize, self.info as usize)
    }

    pub(super) fn publish(self) {
        let key = self.key();
        let reg = Arc::new(self);
        let mut entries = slots();
        let slot = entries
            .iter_mut()
            .find(|s| s.key == key)
            .expect("reserved slot");
        slot.state = State::Active(reg, 1);
        READY.notify_all();
    }
}

impl Drop for Registration {
    fn drop(&mut self) {
        // Also cancel the reservation if validation failed before publish.
        // A module retained by a session may be reloaded while cleanup runs.
        let key = self.key();
        {
            let mut entries = slots();
            let slot = entries
                .iter_mut()
                .find(|s| s.key == key)
                .expect("reserved slot");
            slot.state = State::Changing(thread::current().id());
        }
        if let Some(cleanup) = self.cleanup {
            // SAFETY: this is the last user and the module is still pinned.
            unsafe { cleanup() }
        }
        slots().retain(|s| s.key != key);
        READY.notify_all();
    }
}

impl Slot {
    fn retire(&mut self) -> Option<Arc<Registration>> {
        let State::Active(reg, _) = &self.state else {
            return None;
        };
        let weak = Arc::downgrade(reg);
        let State::Active(reg, _) = std::mem::replace(&mut self.state, State::Retained(weak))
        else {
            unreachable!()
        };
        Some(reg)
    }
}

pub(super) fn unload(p: *const PluginInfo) -> Result<(), Error> {
    let retired = {
        let mut entries = slots();
        let slot = entries
            .iter_mut()
            .find(|s| s.key.1 == p as usize && matches!(s.state, State::Active(..)))
            .ok_or(error(11, 6001, c"Plugin is not loaded"))?;
        if let State::Active(_, count) = &mut slot.state {
            *count -= 1;
            if *count != 0 {
                return Ok(());
            }
        }
        slot.retire()
    };
    drop(retired);
    Ok(())
}

pub(super) fn clear() {
    let retired: Vec<_> = slots().iter_mut().filter_map(Slot::retire).collect();
    drop(retired);
}

pub(super) fn snapshot() -> Vec<Arc<Registration>> {
    super::ensure_initialized();
    slots()
        .iter()
        .filter_map(|slot| match &slot.state {
            State::Active(reg, _) => Some(reg.clone()),
            _ => None,
        })
        .collect()
}
