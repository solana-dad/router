//! **The rows' way out of the newest**: closed in parts, written, made one
//! with their neighbours, and given up at the ceilings.
//!
//! The memory's ceiling is held where rows come in ([`State::hold`]),
//! whatever the disk does; the disk's before anything is written.

use std::collections::BTreeMap;
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::sync::{Arc, Weak};
use std::time::{Duration, Instant};

use dash_model::query::{Storage, Stored};
use dash_model::table::Table;

use crate::parts::{Cursors, Files, Folder, Part, Schemas};
use crate::rows::Held;
use crate::{goes_last, lock, Limits, Shared, Store};

/// The rows of this long are a part: what a dashboard that dies asks of the
/// router again.
const CLOSES: Duration = Duration::from_secs(60);

/// The most bytes of a part's rows, when they come faster: half of what a
/// router keeps for a reader that was away, so that a dashboard that dies
/// and starts again finds there what it had in no file.
const PART_BYTES: usize = 4 << 20;

/// So many parts of a size are made one: a query of a month opens tens of
/// files, not one for each minute.
const ONE_OF: usize = 16;

/// Between two looks at what is to be done.
const LOOKS: Duration = Duration::from_secs(1);

/// Every row, and where each router's stream is: one lock, so that a part
/// holds an event whole and says so.
#[derive(Default)]
pub(crate) struct State {
    pub tables: BTreeMap<String, Held>,
    pub cursors: Cursors,
    /// The closed parts, oldest first.
    pub parts: Vec<Part>,
    /// The number of the next.
    pub next: u64,
    /// When the oldest row outside them came.
    pub since: Option<Instant>,
    /// Rows that left the memory before they were in a file.
    pub dropped: u64,
    /// Why rows are not in files, or empty.
    pub why: String,
}

impl State {
    /// Adds `table`, or to the one there the columns it lacks.
    pub fn announce(&mut self, table: &Table) -> Result<(), String> {
        match self.tables.get_mut(&table.name) {
            Some(held) => held.widen(table),
            None => {
                let held = Held::new(table.clone());
                self.tables.insert(table.name.clone(), held);
                Ok(())
            }
        }
    }

    /// Closes a part of the rows outside one.
    pub fn close(&mut self) {
        if self.since.take().is_none() {
            return;
        }
        let rows = self.tables.values_mut().filter_map(Held::take).collect();
        self.parts
            .push(Part::new(self.next, rows, self.cursors.clone()));
        self.next += 1;
    }

    fn open_bytes(&self) -> usize {
        self.tables.values().map(Held::bytes).sum()
    }

    fn memory_bytes(&self) -> usize {
        self.open_bytes() + self.parts.iter().map(Part::memory_bytes).sum::<usize>()
    }

    /// **Holds the rows to their memory**: past it the oldest leave it, for
    /// good where no file has them. Whether it closed a part.
    pub fn hold(&mut self, limits: &Limits) -> bool {
        let most = limits.memory / 2;
        let closes = self.open_bytes() >= PART_BYTES.min(most / 8);
        if closes {
            self.close();
        }
        let mut held = self.memory_bytes();
        for part in &mut self.parts {
            if held <= most {
                break;
            }
            held -= part.memory_bytes();
            part.memory = None;
            if part.files.is_none() && limits.folder.is_some() {
                self.dropped += part.rows();
            }
        }
        self.parts
            .retain(|p| p.memory.is_some() || p.files.is_some());
        closes
    }

    fn schemas(&self) -> Schemas {
        let schema = |(name, held): (&String, &Held)| (name.clone(), held.schema.clone());
        self.tables.iter().map(schema).collect()
    }

    fn disk_bytes(&self) -> u64 {
        self.parts.iter().map(Part::disk_bytes).sum()
    }

    /// Gives up the oldest files until the others and `more` are within
    /// `most`.
    fn trim(&mut self, most: u64, more: u64) {
        while self.disk_bytes() + more > most {
            let Some(at) = self.parts.iter().position(|p| p.files.is_some()) else {
                return;
            };
            if let Some(files) = self.parts.remove(at).files {
                files.give_up();
            }
        }
    }

    /// The part `first`, if it is still there, is in `files` and no more in
    /// memory.
    fn written(&mut self, first: u64, files: Files) {
        let files = Arc::new(files);
        match self.parts.iter_mut().find(|p| p.first == first) {
            Some(part) => (part.memory, part.files) = (None, Some(files)),
            None => files.give_up(),
        }
    }

    /// The oldest [`ONE_OF`] neighbours of one size that are no more than an
    /// eighth of the disk's ceiling: a part leaves it whole.
    fn neighbours(&self, limits: &Limits) -> Option<Vec<Part>> {
        let size = |p: &Part| (p.last - p.first + 1).ilog(ONE_OF as u64);
        let fit = |w: &&[Part]| {
            w.iter()
                .all(|p| p.files.is_some() && size(p) == size(&w[0]))
                && w.iter().map(Part::disk_bytes).sum::<u64>() <= limits.disk / 8
        };
        self.parts.windows(ONE_OF).find(fit).map(<[Part]>::to_vec)
    }

    /// Puts `one` where the parts it was made of are.
    fn joined(&mut self, one: Part) {
        let within = |p: &Part| one.first <= p.first && p.last <= one.last;
        let at = self.parts.iter().position(within).unwrap_or(0);
        for part in self.parts.extract_if(.., |p| within(p)) {
            if let Some(files) = part.files {
                files.give_up();
            }
        }
        self.parts.insert(at, one);
    }

    pub fn storage(&self, limits: &Limits) -> Storage {
        let mut tables: BTreeMap<String, Stored> = BTreeMap::new();
        let closed = self.parts.iter().flat_map(|p| p.spans.iter().cloned());
        for s in closed.chain(self.tables.values().filter_map(Held::span)) {
            let (from_ms, to_ms) = (s.from / 1_000, s.to / 1_000);
            let stored = tables.entry(s.table.name.clone()).or_insert(Stored {
                table: s.table.name,
                rows: 0,
                from_ms,
                to_ms,
            });
            stored.rows += s.rows;
            stored.from_ms = stored.from_ms.min(from_ms);
            stored.to_ms = stored.to_ms.max(to_ms);
        }
        Storage {
            folder: limits.folder.as_ref().map(|f| f.display().to_string()),
            why: self.why.clone(),
            dropped: self.dropped,
            memory_bytes: self.memory_bytes() as u64,
            memory_most: (limits.memory / 2) as u64,
            disk_bytes: self.disk_bytes(),
            disk_most: limits.disk,
            tables: tables.into_values().collect(),
        }
    }
}

/// What is done to the files is done by one at a time.
pub(crate) struct Archive(pub Option<Folder>);

impl Store {
    /// **Writes every row there is**, before the program stops.
    pub fn flush(&self) {
        self.archive(true);
    }

    /// Closes a part if it is time, or `now`; writes the parts that have no
    /// files; makes one of neighbours.
    fn archive(&self, now: bool) {
        let shared = &self.0;
        let archive = lock(&shared.archive);
        {
            let mut state = lock(&shared.state);
            if now || state.since.is_some_and(|s| s.elapsed() >= CLOSES) {
                state.close();
            }
            state.hold(&shared.limits);
        }
        let Some(folder) = &archive.0 else {
            return;
        };
        // An eighth is left for a part being made of others.
        let most = shared.limits.disk / 8 * 7;
        loop {
            let (part, schemas) = {
                let mut state = lock(&shared.state);
                let next = state.parts.iter().find(|p| p.files.is_none()).cloned();
                let Some(part) = next else { break };
                // A file is smaller than its rows in memory, but for what
                // says its columns.
                let more = part.memory_bytes() as u64 + (part.spans.len() as u64 * (32 << 10));
                state.trim(most, more);
                (part, state.schemas())
            };
            let written = folder.write(&part, std::slice::from_ref(&part), &schemas);
            let mut state = lock(&shared.state);
            match written {
                Ok(files) => {
                    state.written(part.first, files);
                    state.why.clear();
                    state.hold(&shared.limits);
                }
                Err(why) => {
                    state.why = why;
                    return;
                }
            }
        }
        if now {
            return;
        }
        loop {
            let (parts, schemas) = {
                let state = lock(&shared.state);
                let Some(parts) = state.neighbours(&shared.limits) else {
                    return;
                };
                (parts, state.schemas())
            };
            let one = Part::one(folder, &parts, &schemas);
            drop(parts);
            let mut state = lock(&shared.state);
            match one {
                Ok(one) => state.joined(one),
                Err(why) => {
                    state.why = why;
                    return;
                }
            }
        }
    }
}

/// Keeps a store's files until the store is dropped, in a thread of its
/// own: `woken` when a part is closed.
pub(crate) fn keep(shared: &Weak<Shared>, woken: &Receiver<()>) {
    goes_last();
    loop {
        match woken.recv_timeout(LOOKS) {
            Err(RecvTimeoutError::Disconnected) => return,
            Ok(()) | Err(RecvTimeoutError::Timeout) => {}
        }
        let Some(shared) = shared.upgrade() else {
            return;
        };
        Store(shared).archive(false);
    }
}
