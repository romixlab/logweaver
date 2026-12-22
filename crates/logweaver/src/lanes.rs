//! The lanes of the threads: a set per thread that runs, taken over by a later thread once its thread ended.

use std::collections::{BTreeMap, BTreeSet};

use eventfull_store::EventsWriter;
use logweaver_marks::{ThreadEnded, ThreadInfo};

use crate::{WriteError, tracks};

/// The lanes of one thread at a time, by depth.
///
/// The threads of a set run one after the other, so at no time do marks of two of them lie in it: a mark's enclosing
/// spans are its own thread's.
pub(crate) struct Set {
    /// The number of its first thread, which its lanes' keys hold.
    pub(crate) first: u32,
    /// What its lanes' dimension [`tracks::THREAD`] holds: no other set of the run has it.
    pub(crate) name: String,
    /// The name of its threads: [`tracks::SHARED`] for those of any name.
    of: String,
    /// Its lanes, by depth.
    pub(crate) by_depth: Vec<Option<EventsWriter>>,
}

impl Set {
    fn lanes(&self) -> impl Iterator<Item = &EventsWriter> {
        self.by_depth.iter().flatten()
    }
}

/// A set whose thread ended.
struct Free {
    set: Set,
    /// The first number of the threads that may take it: they started after its last mark ended.
    later: u32,
}

/// The sets of a run's threads: those in use and those free.
pub(crate) struct ThreadLanes {
    in_use: BTreeMap<u32, Set>,
    free: Vec<Free>,
    names: BTreeSet<String>,
}

impl ThreadLanes {
    pub(crate) fn new() -> Self {
        Self {
            in_use: BTreeMap::new(),
            free: Vec::new(),
            // A thread of this name gets a number after it, as a second one of any name does
            names: BTreeSet::from([tracks::ASYNC.to_owned()]),
        }
    }

    /// The number of threads that hold a set.
    pub(crate) fn threads(&self) -> usize {
        self.in_use.len()
    }

    /// The set of thread `info`, taken on its first records: one that a thread of its name left, else a new one.
    ///
    /// A thread without a name takes a shared set. So does one of a new name when `names_kept` is false: sets of names
    /// that never come back would use up the run's lanes.
    pub(crate) fn of(&mut self, info: &ThreadInfo<'_>, names_kept: bool) -> Result<&mut Set, WriteError> {
        let id = info.id.get();
        if !self.in_use.contains_key(&id) {
            let set = self.take(info, names_kept);
            self.in_use.insert(id, set);
        }
        self.in_use.get_mut(&id).ok_or(WriteError::Broken)
    }

    fn take(&mut self, info: &ThreadInfo<'_>, names_kept: bool) -> Set {
        let id = info.id.get();
        let named = info.named && !info.name.is_empty();
        if named && let Some(set) = self.take_free(id, info.name) {
            return set;
        }
        let of = if named && names_kept { info.name } else { tracks::SHARED };
        self.take_free(id, of).unwrap_or_else(|| {
            let name = self.unused(of);
            self.names.insert(name.clone());
            Set {
                first: id,
                name,
                of: of.to_owned(),
                by_depth: Vec::new(),
            }
        })
    }

    /// The free set of threads named `of` that thread `id` may take: the one freed last.
    fn take_free(&mut self, id: u32, of: &str) -> Option<Set> {
        let at = self.free.iter().rposition(|f| f.later <= id && f.set.of == of)?;
        Some(self.free.remove(at).set)
    }

    /// `of`, with the first number after it that makes a name no set of the run had.
    fn unused(&self, of: &str) -> String {
        if !self.names.contains(of) {
            return of.to_owned();
        }
        // One of these is unused: they are one more than the names there are
        (2..=self.names.len().saturating_add(2))
            .map(|n| format!("{of} #{n}"))
            .find(|name| !self.names.contains(name))
            .unwrap_or_else(|| of.to_owned())
    }

    /// Frees the set of `thread`; one without a lane is forgotten, its name with it.
    pub(crate) fn ended(&mut self, thread: ThreadEnded) {
        let Some(set) = self.in_use.remove(&thread.id.get()) else {
            return;
        };
        if set.lanes().next().is_none() {
            self.names.remove(&set.name);
            return;
        }
        self.free.push(Free {
            set,
            later: thread.later,
        });
    }

    /// Seals every open chunk of the lanes.
    pub(crate) fn seal(&mut self) -> Result<(), WriteError> {
        let free = self.free.iter_mut().map(|f| &mut f.set);
        for set in self.in_use.values_mut().chain(free) {
            for lane in set.by_depth.iter_mut().flatten() {
                lane.seal()?;
            }
        }
        Ok(())
    }
}
