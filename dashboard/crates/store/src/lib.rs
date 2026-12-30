//! **The store**: rows come in from [`Source`]s, and come out of read-only
//! SQL.
//!
//! ```text
//! router --GET /events--> Router (a Source) --announce, put--> Store --query--> Arrow
//!                                                                | ^
//!                                                                v |
//!                                                          Parquet files
//! ```
//!
//! What the other crates rest on is this module's public face; how rows are
//! kept is the store's own: the newest in memory ([`rows`]), the others in
//! files ([`parts`], [`archive`]), each up to a ceiling
//! ([`Limits`]) past which the oldest go.

mod archive;
mod names;
mod parts;
mod query;
mod router;
mod rows;

use std::collections::BTreeMap;
use std::future::Future;
use std::ops::Deref;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{sync_channel, SyncSender};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use dash_model::event::{Event, Lost};
use dash_model::query::{Status, Storage};
use dash_model::table::{self, Table};
use dash_model::Map;

pub use names::Names;
pub use query::{stopped, threads, Answer, Engine, Moment};
pub use router::Router;

use thread_priority::ThreadPriority;
use tokio::runtime::Runtime;

use archive::{Archive, State};
use parts::Folder;
use rows::{Held, Row};

/// **Where rows come from.** A router is one ([`Router`]); a build adds its
/// own. It announces its tables, then puts its rows, until it is dropped.
pub trait Source: Send {
    fn run(self: Box<Self>, store: Store) -> Pin<Box<dyn Future<Output = ()> + Send>>;
}

/// What the store may take.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Limits {
    /// Where its files are; none keeps rows in memory alone.
    pub folder: Option<PathBuf>,
    /// The most bytes of the files: past them the oldest rows go.
    pub disk: u64,
    /// The most bytes of memory: half for the rows that are in no file, half
    /// for those the queries of [`Store::query`] hold.
    pub memory: usize,
    /// The most time a query runs.
    pub query: Duration,
    /// The most cores it takes. It takes them last: whatever else is on the
    /// machine goes first.
    pub cores: usize,
}

impl Default for Limits {
    fn default() -> Limits {
        Limits {
            folder: None,
            disk: 10 << 30,
            memory: 1 << 30,
            query: Duration::from_secs(15),
            cores: 1,
        }
    }
}

/// **The store**, one for the process: a clone is the same one.
///
/// The last one to be dropped waits until the closed rows are in files and
/// nothing writes there any more: its folder can then be opened again at
/// once. Rows that are in no closed part go with it ([`Store::flush`]).
///
/// That drop blocks the thread it is on, with no timeout: a slow or stuck
/// disk, or an archive thread that is held up, can keep it waiting without
/// bound.
#[derive(Clone)]
pub struct Store(Arc<Open>);

/// What the clones of a store hold together. The archive's thread has no
/// part in it, so the last clone is never dropped there.
struct Open {
    shared: Arc<Shared>,
    /// Wakes the archive; it ends when this is gone.
    wake: Option<SyncSender<()>>,
    archive: Option<JoinHandle<()>>,
}

impl Deref for Open {
    type Target = Shared;

    fn deref(&self) -> &Shared {
        &self.shared
    }
}

impl Drop for Open {
    fn drop(&mut self) {
        self.shared.closing.store(true, Ordering::Relaxed);
        self.wake = None;
        #[cfg(test)]
        self.shared.steps.tell("waits");
        // The folder is given back with `shared`, when nobody writes in it.
        if let Some(archive) = self.archive.take() {
            let _ = archive.join();
        }
    }
}

struct Shared {
    limits: Limits,
    state: Mutex<State>,
    status: Mutex<BTreeMap<String, Status>>,
    archive: Mutex<Archive>,
    /// The last [`Store`] is on its way out: no parts are made one.
    closing: AtomicBool,
    engine: Engine,
    threads: Option<Runtime>,
    #[cfg(test)]
    steps: archive::Steps,
}

impl Drop for Shared {
    fn drop(&mut self) {
        if let Some(threads) = self.threads.take() {
            threads.shutdown_background();
        }
    }
}

fn lock<T>(of: &Mutex<T>) -> MutexGuard<'_, T> {
    of.lock().unwrap_or_else(PoisonError::into_inner)
}

/// This thread runs when no other of the machine has something to do: a
/// router beside the dashboard is not slower for a query or a file.
fn goes_last() {
    let set = {
        #[cfg(target_os = "linux")]
        {
            use thread_priority::unix::{
                set_thread_priority_and_policy, thread_native_id, NormalThreadSchedulePolicy,
                ThreadSchedulePolicy,
            };
            let idle = ThreadSchedulePolicy::Normal(NormalThreadSchedulePolicy::Idle);
            set_thread_priority_and_policy(thread_native_id(), ThreadPriority::Min, idle)
        }
        #[cfg(not(target_os = "linux"))]
        thread_priority::set_current_thread_priority(ThreadPriority::Min)
    };
    if let Err(e) = set {
        eprintln!("router-dashboard: a thread keeps its priority: {e}");
    }
}

/// Unix microseconds.
pub fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_micros()).unwrap_or(i64::MAX))
}

impl Store {
    /// **Opens the store**: the rows its folder has, and the public tables,
    /// each empty until a router fills it.
    pub fn open(limits: Limits) -> Result<Store, String> {
        let mut state = State {
            next: 1,
            ..State::default()
        };
        let mut folder = None;
        if let Some(at) = &limits.folder {
            let (opened, parts, next, unread) = Folder::open(at)?;
            folder = Some(opened);
            state.why = unread.join("; ");
            state.next = next;
            if let Some(newest) = parts.last() {
                state.cursors = Clone::clone(&newest.cursors);
            }
            state.parts = parts;
        }
        let spans = state.parts.iter().flat_map(|p| p.spans.iter());
        let kept: Vec<Table> = spans.map(|s| s.table.clone()).collect();
        for table in kept.iter().chain(&table::public()) {
            if let Err(why) = state.announce(table) {
                state.why = why;
            }
        }
        let engine = Engine::new(limits.memory / 2, limits.cores)?;
        let threads = Some(threads(limits.cores)?);
        let (wake, woken) = sync_channel(1);
        let shared = Arc::new(Shared {
            limits,
            state: Mutex::new(state),
            status: Mutex::new(BTreeMap::new()),
            archive: Mutex::new(Archive(folder)),
            closing: AtomicBool::new(false),
            engine,
            threads,
            #[cfg(test)]
            steps: Default::default(),
        });
        let kept = shared.clone();
        let archive = std::thread::Builder::new()
            .name("archive".to_string())
            .spawn(move || archive::keep(&kept, &woken))
            .map_err(|e| e.to_string())?;
        Ok(Store(Arc::new(Open {
            shared,
            wake: Some(wake),
            archive: Some(archive),
        })))
    }

    /// **A table a source fills.** One already there takes the columns it
    /// lacks; a column there under another type refuses the whole.
    pub fn announce(&self, table: &Table) -> Result<(), String> {
        table.check()?;
        lock(&self.0.state).announce(table)
    }

    /// **Puts an event's rows**, all at once: a query sees all of them or
    /// none, and so does a file. A table nobody announced is passed over,
    /// and a value that is not its column's type is kept as none.
    pub fn put(&self, router: &str, run: &str, event: &Event) {
        self.take(router, run, event, event.n);
    }

    /// Keeps a loss, as a row of `losses`.
    pub fn lost(&self, router: &str, run: &str, lost: Lost) {
        let row: Map = [
            ("from_event", lost.from),
            ("to_event", lost.to),
            ("events", lost.events()),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_string(), v.into()))
        .collect();
        let event = Event {
            n: lost.from,
            at: now(),
            rows: [("losses".to_string(), vec![row])].into(),
        };
        self.take(router, run, &event, lost.to);
    }

    /// Takes `event`; the router's stream is then at event `n`.
    fn take(&self, router: &str, run: &str, event: &Event, n: u64) {
        let (name, word): (Arc<str>, Arc<str>) = (router.into(), run.into());
        let mut state = lock(&self.0.state);
        for (table, rows) in &event.rows {
            let Some(held) = state.tables.get_mut(table) else {
                continue;
            };
            for values in rows {
                held.put(Row {
                    at: event.at,
                    router: name.clone(),
                    run: word.clone(),
                    event: event.n,
                    values: values.clone(),
                });
            }
        }
        let place = (run.to_string(), n);
        let had = state.cursors.insert(router.to_string(), place);
        state.since.get_or_insert_with(Instant::now);
        // Where a new stream is goes to a file at once: a dashboard that
        // dies in its first minute is told too what it missed.
        let new = had.is_none_or(|(had, _)| had != run);
        if new {
            state.close();
        }
        if state.hold(&self.0.limits) || new {
            if let Some(wake) = &self.0.wake {
                let _ = wake.try_send(());
            }
        }
    }

    /// The last event taken of a router, its run and its number: where its
    /// stream goes on, after a restart too.
    pub fn cursor(&self, router: &str) -> Option<(String, u64)> {
        lock(&self.0.state).cursors.get(router).cloned()
    }

    /// Says how a router's stream does.
    pub fn report(&self, router: &str, change: impl FnOnce(&mut Status)) {
        let mut all = lock(&self.0.status);
        change(all.entry(router.to_string()).or_insert_with(|| Status {
            router: router.to_string(),
            connected: false,
            why: String::new(),
            version: String::new(),
            events: 0,
            lost: 0,
            heard_ms: 0,
        }));
    }

    /// Every router, and how its stream does.
    pub fn status(&self) -> Vec<Status> {
        lock(&self.0.status).values().cloned().collect()
    }

    /// What is kept, and what it takes.
    pub fn storage(&self) -> Storage {
        lock(&self.0.state).storage(&self.0.limits)
    }

    /// Every table, its common columns first.
    pub fn tables(&self) -> Vec<Table> {
        let state = lock(&self.0.state);
        state.tables.values().map(Held::whole).collect()
    }

    /// A number that grows whenever one of `tables` takes a row.
    pub fn version(&self, tables: &[String]) -> u64 {
        let state = lock(&self.0.state);
        let of = |t: &String| state.tables.get(t).map_or(0, |h| h.taken);
        tables.iter().map(of).sum()
    }
}
