//! **The snapshot**: what the store holds, saved to `state.dir` every
//! `snapshot.every_s` (0: only at the stop), when asked
//! ([`crate::Router::save_snapshot`]) and first at the stop, and
//! loaded at the start ([`dad_store::snapshot`], whose page says what a
//! save and a load do).
//!
//! - **Loaded** on the writer's thread before its loop, and so before the
//!   feed starts and before the router's start returns: a file missing,
//!   foreign or of another layout starts the router cold, one cut or bad
//!   loads what is before the fault; neither stops the start. A path that
//!   is not a plain file (a pipe, a device) is not read at all, as a read
//!   of it could wait for ever. The start waits for the load with no
//!   bound otherwise: a bound would start the feed into a queue the
//!   writer, still loading, takes nothing from, which cuts after 2 s with
//!   a hole, the snapshot then loaded under it. What it
//!   loads is unverified until the repair of the feed's first hole has
//!   read it again, and never warms the store: readiness waits for the
//!   feed.
//! - **Saved** on a blocking thread, one save at a time; the writer goes
//!   on meanwhile, and so do readiness and a scrape, which read what the
//!   last save did and never wait for one under way. **At the stop the snapshot is saved first**, before any
//!   thread is told to stop, and waited for [`SAVE_WAIT`] at most: one that
//!   takes longer goes on by itself, and the file it would replace stays
//!   until it is whole. A save that left accounts out (its bound, a full
//!   disk) says `snapshot_left_out`; one that failed, or held under a tenth
//!   of the last one's records (kept as `.suspect`, replacing nothing),
//!   says `snapshot_failing`.
//!
//! A file is loaded only by a router of the same registry of modules
//! ([`fingerprint`]: each module's number, name and program, in order)
//! following the same chain. The provider is not asked which chain it
//! serves (no call of a reader says): the chain is mainnet's
//! ([`MAINNET`]). The pools a save may carry beside the accounts (the
//! index's open and stopped pools) are not handed to it yet, and those a
//! file carries are counted, not used.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use dad_api::{ReadyView, Said, Warning};
use dad_ingest::Writer;
use dad_metrics::Report;
use dad_store::snapshot::{self, Cold, Kept, Load, Loaded, Outcome, Save, Saved};
use dad_store::Store;
use dad_venue::{Address, Registry};

use crate::ctx::{Ctx, Task};
use crate::settings::Settings;
use crate::start::StartError;
use crate::threads::Threads;

/// **The most a stop waits for its snapshot.**
pub const SAVE_WAIT: Duration = Duration::from_secs(15);

/// **The file's name** in `state.dir`; beside it `snapshot.new` while one
/// is written, `snapshot.prev` the one it replaced, `snapshot.suspect`.
pub const FILE: &str = "snapshot";

/// **The chain a router follows**, by its genesis hash: mainnet's.
pub const MAINNET: [u8; 32] =
    Address::from_str_const("5eykt4UsFv8P8NJdTREpY1vzqKqZKvdpKuc147dw2N9d").to_bytes();

/// **What a file is written and loaded with, of `registry`**: the
/// SHA-256 of each module's number, name and program, in order.
pub fn fingerprint(registry: &Registry) -> [u8; 32] {
    let mut parts: Vec<Vec<u8>> = Vec::with_capacity(registry.len() + 1);
    parts.push(b"dad-router registry".to_vec());
    for venue in registry.venues() {
        let info = venue.info();
        let mut part = info.id.0.to_le_bytes().to_vec();
        part.extend_from_slice(info.program.as_ref());
        part.extend_from_slice(&(info.name.len() as u64).to_le_bytes());
        part.extend_from_slice(info.name.as_bytes());
        parts.push(part);
    }
    let parts: Vec<&[u8]> = parts.iter().map(Vec::as_slice).collect();
    dad_wire::pda::sha256v(&parts)
}

/// What the saves and the load did.
#[derive(Default)]
struct Done {
    loaded: Option<Loaded>,
    /// The last save, or why it failed.
    last: Option<Result<Saved, String>>,
    saves: [u64; 3],
}

/// What a save is made of: the store, the file, what it is written with.
#[derive(Clone)]
struct Saving {
    store: Arc<Store>,
    path: PathBuf,
    max_bytes: Option<u64>,
    registry: [u8; 32],
    /// Held for a save's length: one save at a time.
    one: Arc<Mutex<()>>,
    /// A save asked for ([`Snapshot::ask`]) has not begun yet.
    asked: Arc<AtomicBool>,
    /// What the saves did, held only to write or read it: readiness and
    /// a scrape read it while a save runs.
    done: Arc<Mutex<Done>>,
}

impl Saving {
    /// **A save, now**, after the one under way if any: blocking.
    fn save(&self) {
        let _one = self.one.lock().unwrap_or_else(PoisonError::into_inner);
        self.asked.store(false, Ordering::Release);
        let unix_s = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        let saved = make_dir(&self.path).and_then(|()| {
            snapshot::save(
                &self.store,
                &mut std::iter::empty(),
                &Save {
                    path: &self.path,
                    max_bytes: self.max_bytes,
                    registry: self.registry,
                    chain: MAINNET,
                    unix_s,
                },
            )
        });
        let at = match &saved {
            Ok(s) if s.kept == Kept::Current => 0,
            Ok(_) => 1,
            Err(_) => 2,
        };
        let mut done = self.done.lock().unwrap_or_else(PoisonError::into_inner);
        done.saves[at] += 1;
        done.last = Some(saved.map_err(|e| e.to_string()));
    }
}

/// `path` with `suffix` after its name.
fn sibling(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.as_os_str().to_os_string();
    name.push(suffix);
    PathBuf::from(name)
}

/// The folder of `path`, made where it is missing.
fn make_dir(path: &Path) -> io::Result<()> {
    match path.parent() {
        Some(dir) if !dir.as_os_str().is_empty() => std::fs::create_dir_all(dir),
        _ => Ok(()),
    }
}

/// The snapshot's task.
pub(crate) struct Snapshot {
    every: Option<Duration>,
    /// `None` without `state.dir`: nothing is saved or loaded.
    path: Option<PathBuf>,
    max_bytes: Option<u64>,
    registry: [u8; 32],
    one: Arc<Mutex<()>>,
    asked: Arc<AtomicBool>,
    done: Arc<Mutex<Done>>,
    /// The save of the store, once it is made.
    made: Mutex<Option<Saving>>,
}

impl Snapshot {
    pub fn new(settings: &Settings, registry: &Arc<Registry>) -> Snapshot {
        let every = settings.snapshot.every_s;
        Snapshot {
            every: (every > 0).then(|| Duration::from_secs(u64::from(every))),
            path: settings.state.dir.as_ref().map(|dir| dir.join(FILE)),
            max_bytes: settings.snapshot.max_bytes,
            registry: fingerprint(registry),
            one: Arc::default(),
            asked: Arc::default(),
            done: Arc::default(),
            made: Mutex::new(None),
        }
    }

    /// The save of the store the router made, where a folder is set.
    fn saving(&self, ctx: &Ctx) -> Option<Saving> {
        let path = self.path.clone()?;
        let mut made = self.made.lock().unwrap_or_else(PoisonError::into_inner);
        Some(
            made.get_or_insert_with(|| Saving {
                store: ctx.store.clone(),
                path,
                max_bytes: self.max_bytes,
                registry: self.registry,
                one: self.one.clone(),
                asked: self.asked.clone(),
                done: self.done.clone(),
            })
            .clone(),
        )
    }

    /// **A save asked for**, begun now or once the one under way ends, on a
    /// blocking thread: it holds what the store held when asked, or later.
    /// Asked again before it begins, it is the same one. `false` without
    /// `state.dir`: there is nowhere to save it.
    pub(crate) fn ask(&self, ctx: &Ctx) -> bool {
        let Some(saving) = self.saving(ctx) else {
            return false;
        };
        if !self.asked.swap(true, Ordering::AcqRel) {
            // Its future is let go: the save runs all the same.
            drop(ctx.threads.blocking(move || saving.save()));
        }
        true
    }

    fn done(&self) -> MutexGuard<'_, Done> {
        self.done.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// **Whether the store held anything at the start**: a load put
    /// accounts in it. A cold start holds nothing a repair must read again.
    pub(crate) fn held_at_start(&self) -> bool {
        self.done()
            .loaded
            .as_ref()
            .is_some_and(|loaded| loaded.accounts > 0)
    }
}

/// The word of how a load ended, as a label says it.
fn word(outcome: Outcome) -> &'static str {
    match outcome {
        Outcome::Whole => "whole",
        Outcome::Cut => "cut",
        Outcome::Bad => "bad",
        Outcome::Cold(Cold::Missing) => "missing",
        Outcome::Cold(Cold::Unreadable(_)) => "unreadable",
        Outcome::Cold(Cold::NotASnapshot) => "not_a_snapshot",
        Outcome::Cold(Cold::Version { .. }) => "version",
        Outcome::Cold(Cold::Foreign) => "foreign",
    }
}

/// Every word of [`word`], in order.
const OUTCOMES: [&str; 8] = [
    "whole",
    "cut",
    "bad",
    "missing",
    "unreadable",
    "not_a_snapshot",
    "version",
    "foreign",
];

impl Task for Snapshot {
    /// The snapshot loaded into the store, before the writer's loop.
    fn load(&self, ctx: &Ctx, w: &mut Writer<'_>) {
        let Some(path) = &self.path else {
            return;
        };
        // A file there that is not a plain one (a pipe, a device) would
        // hold the start until something else wrote it: not read.
        let plain = |p: &Path| std::fs::metadata(p).map_or(true, |m| m.is_file());
        if !plain(path) || !plain(&sibling(path, ".prev")) {
            self.done().loaded = Some(Loaded::cold(Cold::Unreadable(io::ErrorKind::InvalidInput)));
            return;
        }
        let loaded = snapshot::load(
            w,
            &Load {
                path,
                registry: self.registry,
                chain: MAINNET,
            },
            &mut |_pool| {},
        );
        self.done().loaded = Some(loaded);
        let _ = ctx;
    }

    /// A save every `snapshot.every_s`, on a blocking thread.
    fn spawn(&self, ctx: &Arc<Ctx>, threads: &Threads) -> Result<(), StartError> {
        let (Some(saving), Some(every)) = (self.saving(ctx), self.every) else {
            return Ok(());
        };
        let (task, timer) = (ctx.clone(), threads.timer());
        threads.task(async move {
            let ctx = task;
            loop {
                timer.sleep(every).await;
                if ctx.stop.is_stopped() {
                    return;
                }
                let s = saving.clone();
                ctx.threads.blocking(move || s.save()).await;
            }
        });
        Ok(())
    }

    /// The last snapshot, saved before any thread is told to stop, and
    /// waited for [`SAVE_WAIT`] at most.
    fn stopping(&self, ctx: &Ctx) {
        let Some(saving) = self.saving(ctx) else {
            return;
        };
        let (said, saved) = mpsc::channel();
        // Its future is let go: the save runs all the same.
        drop(ctx.threads.blocking(move || {
            saving.save();
            let _ = said.send(());
        }));
        let _ = saved.recv_timeout(ctx.times.save_wait);
    }

    fn said(&self, _ctx: &Ctx, view: &mut ReadyView) {
        let done = self.done();
        match &done.last {
            Some(Err(why)) => view.warnings.push(Said {
                code: Warning::SnapshotFailing,
                name: None,
                detail: why.clone(),
            }),
            Some(Ok(saved)) => {
                if let Kept::Suspect { last } = saved.kept {
                    view.warnings.push(Said {
                        code: Warning::SnapshotFailing,
                        name: None,
                        detail: format!(
                            "{} records against {last} in the last one: kept as {FILE}.suspect",
                            saved.held()
                        ),
                    });
                }
                if saved.left_out.records > 0 {
                    view.warnings.push(Said {
                        code: Warning::SnapshotLeftOut,
                        name: None,
                        detail: format!(
                            "{} records, {} bytes",
                            saved.left_out.records, saved.left_out.bytes
                        ),
                    });
                }
            }
            None => {}
        }
    }

    fn report(&self, _ctx: &Ctx, out: &mut dyn Report) {
        let done = self.done();
        for (i, outcome) in ["current", "suspect", "failed"].into_iter().enumerate() {
            out.counter(
                "snapshot_saves_total",
                "Snapshots saved, by where the file went.",
                &[("outcome", outcome)],
                done.saves[i],
            );
        }
        let gauge = |n: u64| i64::try_from(n).unwrap_or(i64::MAX);
        let last = done.last.as_ref().and_then(|l| l.as_ref().ok());
        out.gauge(
            "snapshot_accounts",
            "Accounts the last snapshot wrote.",
            &[],
            gauge(last.map_or(0, |s| s.accounts)),
        );
        out.gauge(
            "snapshot_left_out_records",
            "Records the last snapshot left out.",
            &[],
            gauge(last.map_or(0, |s| s.left_out.records)),
        );
        let loaded = done.loaded;
        for outcome in OUTCOMES {
            out.gauge(
                "snapshot_load",
                "1 for how the snapshot loaded at the start.",
                &[("outcome", outcome)],
                i64::from(loaded.is_some_and(|l| word(l.outcome) == outcome)),
            );
        }
        out.gauge(
            "snapshot_loaded_accounts",
            "Accounts the snapshot loaded at the start.",
            &[],
            gauge(loaded.map_or(0, |l| l.accounts + l.fresher)),
        );
    }
}

#[cfg(test)]
mod tests {
    use dad_testkit::{KIT_CURVE, KIT_VAULTS, KIT_WALK};

    use super::*;

    /// **A file is another router's where its modules differ**: in
    /// number, in order or in one module; the same modules give the same
    /// fingerprint.
    #[test]
    fn the_fingerprint_names_the_modules_in_order() {
        let of = |venues: &[&'static dyn dad_venue::Venue]| {
            fingerprint(&Registry::new(venues.iter().copied()).unwrap())
        };
        let all = of(&[&KIT_CURVE, &KIT_VAULTS, &KIT_WALK]);
        assert_eq!(all, of(&[&KIT_CURVE, &KIT_VAULTS, &KIT_WALK]));
        assert_ne!(all, of(&[&KIT_CURVE, &KIT_VAULTS]));
        assert_ne!(all, of(&[&KIT_VAULTS, &KIT_CURVE, &KIT_WALK]));
        assert_ne!(all, of(&[]));
        assert_eq!(
            MAINNET[..4],
            [0x45, 0x29, 0x69, 0x98],
            "mainnet's genesis hash"
        );
    }
}
