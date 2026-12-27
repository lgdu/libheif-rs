// SPDX-License-Identifier: LGPL-3.0-or-later
//! Compute ID watermarks from the live entries, including staged metadata.
//! An unsuccessful authoring operation does not consume an ID.
use super::{Error, Failure};

#[derive(Clone, Copy)]
pub(crate) enum Namespace {
    Item,
    Track,
    Group,
}

#[derive(Default)]
pub(crate) struct Ids {
    last: [u32; 3],
    unified: bool,
}

impl Ids {
    pub(crate) fn new(unified: bool) -> Self {
        Self {
            unified,
            ..Default::default()
        }
    }
    pub(crate) fn mark(&mut self, space: Namespace, id: u32) {
        let slot = &mut self.last[space as usize];
        *slot = (*slot).max(id);
    }
    pub(crate) fn next(&mut self, space: Namespace) -> Result<u32, Error> {
        let floor = if self.unified {
            self.last[Namespace::Item as usize]
                .max(self.last[Namespace::Track as usize])
                .max(self.last[Namespace::Group as usize])
        } else {
            self.last[space as usize]
        };
        let id = floor.checked_add(1).ok_or(Failure::Limit)?;
        self.mark(space, id);
        Ok(id)
    }
}

#[cfg(test)]
mod upstream_ids {
    use super::{Ids, Namespace::*};
    use std::collections::HashSet;

    #[test]
    fn unique_increasing_ids() {
        let mut ids = Ids::default();
        let mut seen = HashSet::new();
        for expected in 1..=1000 {
            let id = ids.next(Item).ok().unwrap();
            assert_eq!(id, expected);
            assert!(seen.insert(id));
        }
    }

    #[test]
    fn reserved_ids_never_reused() {
        let mut ids = Ids::default();
        let used = [1, 5, 6, 7, 100, 99, 42];
        for n in used {
            ids.mark(Item, n);
        }
        for _ in 0..1000 {
            let id = ids.next(Item).ok().unwrap();
            assert!(id > 100 && !used.contains(&id));
        }
    }

    #[test]
    fn independent_namespaces() {
        let mut ids = Ids::default();
        ids.mark(Item, 500);
        assert_eq!(ids.next(Track).ok(), Some(1));
        assert_eq!(ids.next(Group).ok(), Some(1));
        assert_eq!(ids.next(Item).ok(), Some(501));
    }

    #[test]
    fn allocate_last_id_once() {
        let mut ids = Ids::default();
        ids.mark(Item, u32::MAX - 1);
        assert_eq!(ids.next(Item).ok(), Some(u32::MAX));
        assert!(ids.next(Item).is_err());
    }

    #[test]
    fn exhausted_id_stays_exhausted() {
        let mut ids = Ids::default();
        ids.mark(Item, u32::MAX);
        assert!(ids.next(Item).is_err());
        ids.mark(Item, 3);
        assert!(ids.next(Item).is_err());
    }

    #[test]
    fn unified_namespaces() {
        let mut ids = Ids::new(true);
        let mut seen = HashSet::new();
        for space in [Item, Track, Group] {
            assert!(seen.insert(ids.next(space).ok().unwrap()));
        }
        let mut empty = Ids::new(true);
        empty.mark(Track, u32::MAX);
        assert!(empty.next(Item).is_err());
    }
}
