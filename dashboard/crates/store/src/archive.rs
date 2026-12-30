//! **The rows' way out of the newest**: closed in parts, written, made one
//! with their neighbours, and given up at the ceilings.
//!
//! The memory's ceiling is held where rows come in ([`State::hold`]),
//! whatever the disk does; the disk's before anything is written.

use std::collections::BTreeMap;
use std::sync::atomic::Ordering;
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::sync::Arc;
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
        self.0.archive(true);
    }
}

impl Shared {
    /// Closes a part if it is time, or `now`; writes the parts that have no
    /// files; makes one of neighbours.
    fn archive(&self, now: bool) {
        let archive = lock(&self.archive);
        {
            let mut state = lock(&self.state);
            if now || state.since.is_some_and(|s| s.elapsed() >= CLOSES) {
                state.close();
            }
            state.hold(&self.limits);
        }
        let Some(folder) = &archive.0 else {
            return;
        };
        // An eighth is left for a part being made of others.
        let most = self.limits.disk / 8 * 7;
        loop {
            let (part, schemas) = {
                let mut state = lock(&self.state);
                let next = state.parts.iter().find(|p| p.files.is_none()).cloned();
                let Some(part) = next else { break };
                // A file is smaller than its rows in memory, but for what
                // says its columns.
                let more = part.memory_bytes() as u64 + (part.spans.len() as u64 * (32 << 10));
                state.trim(most, more);
                (part, state.schemas())
            };
            #[cfg(test)]
            self.steps.stop("writes");
            let written = folder.write(&part, std::slice::from_ref(&part), &schemas, None);
            let mut state = lock(&self.state);
            match written {
                Ok(files) => {
                    state.written(part.first, files);
                    state.why.clear();
                    state.hold(&self.limits);
                }
                Err(why) => {
                    state.why = why;
                    return;
                }
            }
        }
        loop {
            if now || self.closing.load(Ordering::Relaxed) {
                return;
            }
            let (parts, schemas) = {
                let state = lock(&self.state);
                let Some(parts) = state.neighbours(&self.limits) else {
                    return;
                };
                (parts, state.schemas())
            };
            #[cfg(test)]
            self.steps.stop("joins");
            let one = Part::one(folder, &parts, &schemas, &self.closing);
            drop(parts);
            let mut state = lock(&self.state);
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

/// Keeps a store's files until its last [`Store`] goes, in a thread of its
/// own: `woken` when a part is closed. What is closed by then is written.
pub(crate) fn keep(shared: &Shared, woken: &Receiver<()>) {
    goes_last();
    loop {
        let last = woken.recv_timeout(LOOKS) == Err(RecvTimeoutError::Disconnected);
        shared.archive(false);
        if last {
            return;
        }
    }
}

/// What a test hears of a store as it goes, and the word a pass waits for
/// before it touches the files.
#[cfg(test)]
#[derive(Default)]
pub(crate) struct Steps {
    tell: std::sync::Mutex<Option<std::sync::mpsc::Sender<&'static str>>>,
    go: std::sync::Mutex<Option<Receiver<()>>>,
}

#[cfg(test)]
impl Steps {
    pub fn tell(&self, step: &'static str) {
        if let Some(tell) = &*lock(&self.tell) {
            let _ = tell.send(step);
        }
    }

    /// Goes on at a word, and without one once the test has dropped its end.
    fn stop(&self, step: &'static str) {
        self.tell(step);
        if let Some(go) = &*lock(&self.go) {
            let _ = go.recv();
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};
    use std::process::Command;
    use std::sync::mpsc::{channel, Sender};
    use std::thread::JoinHandle;

    use dash_model::board::Range;
    use dash_model::event::Event;
    use dash_model::query::Ask;
    use datafusion::arrow::util::display::array_value_to_string;

    use super::*;

    /// Limits with an empty folder of this test's own.
    fn limits(name: &str) -> (Limits, PathBuf) {
        let name = format!("dash-store-{}-{name}", std::process::id());
        let at = std::env::temp_dir().join(name);
        let _ = std::fs::remove_dir_all(&at);
        let limits = Limits {
            folder: Some(at.clone()),
            ..Limits::default()
        };
        (limits, at)
    }

    /// A store that stops at each step of a pass; what it says, a way to say
    /// more there, and the word it waits for.
    fn stopping(
        limits: &Limits,
    ) -> (
        Store,
        Receiver<&'static str>,
        Sender<&'static str>,
        Sender<()>,
    ) {
        let store = Store::open(limits.clone()).expect("opens");
        let ((tell, steps), (go, wait)) = (channel(), channel());
        *lock(&store.0.steps.tell) = Some(tell.clone());
        *lock(&store.0.steps.go) = Some(wait);
        (store, steps, tell, go)
    }

    /// Event `n`, the first of a stream: it closes a part and wakes the
    /// archive.
    fn put(store: &Store, n: u64) {
        let row = serde_json::json!({"quote_id": format!("quote {n}"), "amount_in": n});
        let row = row.as_object().cloned().expect("a row");
        let event = Event {
            n,
            at: 1_700_000_000_000_000 + n as i64,
            rows: [("quotes".to_string(), vec![row])].into(),
        };
        store.put("r", &format!("run {n}"), &event);
    }

    /// How many quotes there are, of how many events, and their sum.
    async fn kept(store: &Store) -> [String; 3] {
        let ask = Ask {
            sql: "select count(*), count(distinct event), sum(amount_in) from quotes".to_string(),
            range: Range::default(),
            points: 300,
            variables: Default::default(),
            rows: 10,
        };
        let answer = store.query(&ask).await.expect("answers");
        let row = answer.batches.iter().find(|b| b.num_rows() > 0);
        let row = row.expect("a row");
        [0, 1, 2].map(|c| array_value_to_string(row.column(c), 0).expect("a value"))
    }

    /// Drops `store`, the last of its folder, and opens the folder again at
    /// once, in a thread of its own; `tell` hears how it went.
    fn again(
        store: Store,
        limits: &Limits,
        tell: Sender<&'static str>,
    ) -> JoinHandle<(usize, Result<Store, String>)> {
        let limits = limits.clone();
        std::thread::spawn(move || {
            drop(store);
            let rows = limits.folder.as_ref().expect("one").join("rows");
            let parts = std::fs::read_dir(rows).expect("it").count();
            let store = Store::open(limits);
            let _ = tell.send(if store.is_ok() { "opens" } else { "refused" });
            (parts, store)
        })
    }

    /// Opens the folder in another process: this one's program, for
    /// [`opens_where_it_is_told`] alone.
    fn elsewhere(at: &Path) -> String {
        let run = Command::new(std::env::current_exe().expect("this program"))
            .args(["--exact", "archive::tests::opens_where_it_is_told"])
            .args(["--ignored", "--nocapture"])
            .env("DASH_STORE_TEST_FOLDER", at)
            .output();
        String::from_utf8_lossy(&run.expect("runs").stdout).into_owned()
    }

    #[test]
    #[ignore = "the other process of the tests below"]
    fn opens_where_it_is_told() {
        let Some(at) = std::env::var_os("DASH_STORE_TEST_FOLDER") else {
            return;
        };
        let limits = Limits {
            folder: Some(at.into()),
            ..Limits::default()
        };
        println!("{}", Store::open(limits).err().unwrap_or("it opens".into()));
    }

    /// The folder is somebody's, for this process and for another.
    fn is_held(limits: &Limits, at: &Path) {
        let here = Store::open(limits.clone()).err().expect("it is held");
        assert!(here.contains("another dashboard"), "{here}");
        let there = elsewhere(at);
        assert!(there.contains("another dashboard"), "{there}");
    }

    #[test]
    fn a_folder_has_one_store_until_its_last_clone_goes() {
        let (limits, at) = limits("one");
        let store = Store::open(limits.clone()).expect("opens");
        is_held(&limits, &at);
        let clones: Vec<Store> = (0..8).map(|_| store.clone()).collect();
        drop(store);
        is_held(&limits, &at);
        std::thread::scope(|s| {
            for clone in clones {
                s.spawn(move || drop(clone));
            }
        });
        let store = Store::open(limits.clone()).expect("opens at once");
        is_held(&limits, &at);
        drop(store);
        let there = elsewhere(&at);
        assert!(there.contains("it opens"), "{there}");
        let _ = std::fs::remove_dir_all(&at);
    }

    #[tokio::test]
    async fn the_last_store_goes_after_what_a_pass_writes() {
        let (limits, at) = limits("writes");
        let (store, steps, tell, go) = stopping(&limits);
        put(&store, 1);
        assert_eq!(steps.recv(), Ok("writes"));
        // Closed while the pass is on the first.
        put(&store, 2);
        // Not the last: it waits for nothing.
        drop(store.clone());
        is_held(&limits, &at);

        let again = again(store, &limits, tell);
        assert_eq!(steps.recv(), Ok("waits"));
        // There is still a part to write, so the folder is still its own.
        is_held(&limits, &at);
        drop(go);
        let (parts, store) = again.join().expect("ends");
        let store = store.expect("opens at once");
        assert_eq!(steps.iter().collect::<Vec<_>>(), ["writes", "opens"]);
        assert_eq!(parts, 2, "each closed part");
        assert_eq!(store.cursor("r"), Some(("run 2".to_string(), 2)));
        assert_eq!(kept(&store).await, ["2", "2", "3"]);
        let storage = store.storage();
        assert_eq!((storage.why.as_str(), storage.dropped), ("", 0));
        drop(store);
        let _ = std::fs::remove_dir_all(&at);
    }

    #[tokio::test]
    async fn parts_being_made_one_stay_as_they_are_when_the_last_store_goes() {
        let (limits, at) = limits("joins");
        let (store, steps, tell, go) = stopping(&limits);
        let many = ONE_OF as u64;
        for n in 1..=many {
            put(&store, n);
            go.send(()).expect("a word for each part");
        }
        let written = steps.iter().take_while(|s| *s == "writes").count();
        assert_eq!(written, ONE_OF, "then they are made one");

        let again = again(store, &limits, tell);
        assert_eq!(steps.recv(), Ok("waits"));
        is_held(&limits, &at);
        drop(go);
        let (parts, store) = again.join().expect("ends");
        let store = store.expect("opens at once");
        assert_eq!(steps.iter().collect::<Vec<_>>(), ["opens"]);
        assert_eq!(parts, ONE_OF, "none made of the others");
        let sum = (1..=many).sum::<u64>().to_string();
        let many = many.to_string();
        assert_eq!(kept(&store).await, [many.clone(), many, sum]);
        drop(store);
        let _ = std::fs::remove_dir_all(&at);
    }
}
