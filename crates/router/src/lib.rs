//! The router as a library: start it with a list of modules, then ask it for
//! quotes, builds and readiness. It opens no socket; `dad-service` is the
//! shell that serves it over HTTP.
//!
//! A program links this crate, lists its modules and calls
//! [`Router::start`] with:
//!
//! - the [`Settings`]: one file, with `DAD_ROUTER_*` environment variables
//!   over it;
//! - the feeds of chain writes and a node reader ([`dad_source`]);
//! - its build's extras ([`Extras`]).
//!
//! A start makes, in order:
//!
//! 1. the **registry** of modules ([`Module`]): at most 256; none at all is a
//!    router that holds no pool, and still starts;
//! 2. **one memory ledger** for the process, under `memory.max_gb`
//!    (`DAD_ROUTER_MEMORY_MAX_GB`). Every structure declares its parts there,
//!    a module's [`Tap`] included; a part nobody declared stops the start;
//! 3. the **store**, the **index**, the **directory** of pools not held, and
//!    the feed subscription;
//! 4. the **threads** ([`threads`]): one per feed, the writer, two background
//!    workers and their timer, at most four for blocking work, and one that
//!    hands the writer's repairs to the workers;
//! 5. **readiness** ([`ready`]): a verdict refreshed every 250 ms and on
//!    events, read without a lock by [`Router::ready`].
//!
//! # Guarantees
//!
//! - While readiness is red, every quote and build is answered 503.
//! - Memory is bounded by one limit for the whole process (see `dad-budget`).
//!
//! # Limits
//!
//! - A build's own memory parts must be declared through [`Extras`].

#![forbid(unsafe_code)]
#![doc(test(attr(forbid(unsafe_code))))]

mod ctx;
mod extras;
mod module;
pub mod ready;
pub mod settings;
mod start;
pub mod threads;

// The calls of the library and the tasks of the router, a file each,
// written by the change that gives each.
mod addresses;
mod allow;
pub mod build;
mod deploy;
mod profile;
mod quote;
mod tasks;
pub mod venues;
mod wallet;

#[cfg(test)]
mod tests;
// Every fault of a feed and a node, through a router: in the crate's
// tests, where a router starts with its tasks' times shorter.
#[cfg(test)]
#[path = "../tests/faults/mod.rs"]
mod faults;

use std::sync::Arc;

use dad_api::Dialect;
use dad_budget::Ledger;
use dad_cold::Directory;
use dad_index::Index;
use dad_source::{FeedError, Read, Reader};
use dad_store::Store;
use dad_venue::{Address, Registry};

pub use allow::{chosen_names, Allow, Allowed};
pub use deploy::{DeployState, DeployView, Misnumbered, NOT_READ};
pub use extras::{BuildRecord, Extras, Made, Observer, Policy, TradeRecord};
pub use module::{Module, Named, Partner, Shared, SideByte, Stop, SwapCalls, Tap, Waived};
pub use quote::{
    Behind, Facts, Journal, Kind, Quoted, Record, JOURNAL_WAIT, SEARCH_KEPT, SHAPE_FEE_WALLET,
};
pub use settings::{Settings, SettingsError};
pub use start::{store_owners, StartError, MOST_FEEDS, MOST_MODULES};
pub use tasks::crew::CREW_OF_CORES;
pub use tasks::stream::{Watch, CYCLE_POOLS_MOST};
pub use tasks::verify::{Held, VenueBuilds, READ_AGAIN};

use crate::ctx::Ctx;
use crate::threads::Running;

/// **A router that runs.** See [the crate](crate).
pub struct Router {
    ctx: Arc<Ctx>,
    /// Its threads, until it stops.
    running: Option<Running>,
}

/// **How a router stopped.**
#[derive(Debug, Default)]
pub struct Stopped {
    /// How the writer's loop ended; `None` where it did not end within
    /// the wait, or ended in a panic.
    pub writer: Option<dad_ingest::Stopped>,
    /// How each feed ended, in the order given; `None` as above.
    pub feeds: Vec<Option<Result<(), FeedError>>>,
    /// The threads that had not ended when the wait ([`threads::STOP_WAIT`])
    /// was over, left to end by themselves, or that ended in a panic.
    pub left: Vec<String>,
}

impl Router {
    /// The settings it runs with.
    pub fn settings(&self) -> &Settings {
        &self.ctx.settings
    }

    /// The venues of its modules, in the order they were given.
    pub fn registry(&self) -> &Arc<Registry> {
        &self.ctx.registry
    }

    /// The ledger of bytes of the whole process.
    pub fn ledger(&self) -> &Arc<Ledger> {
        &self.ctx.ledger
    }

    /// The accounts it holds.
    pub fn store(&self) -> &Arc<Store> {
        &self.ctx.store
    }

    /// The pools it follows.
    pub fn index(&self) -> &Arc<Index> {
        &self.ctx.index
    }

    /// The directory its pools are noted in.
    pub fn directory(&self) -> &Arc<dyn Directory> {
        &self.ctx.dir
    }

    /// The reader of the node it was given.
    pub fn reader(&self) -> &Arc<dyn Reader> {
        &self.ctx.reader
    }

    /// **Whether a read of what it misses of `mint` is under way**: a
    /// fetch of the cold path holds the mint's flight, from its plan to
    /// the landing of its last round, behind an answer or not.
    pub fn in_flight(&self, mint: &Address) -> bool {
        self.ctx.tasks.cold.in_flight(mint)
    }

    /// The sentences of its build: the extras' dialect, else the
    /// repository's.
    pub fn dialect(&self) -> &dyn Dialect {
        match &self.ctx.extras.dialect {
            Some(dialect) => &**dialect,
            None => &dad_api::English,
        }
    }

    /// **Accounts the caller read from a node**, each at the slot of its
    /// read, put into the store by the writer as reads are: a read
    /// replaces only what is older, and one of an account not on chain is
    /// its absence. A read is not a write of the feed: it does not warm a
    /// cold store.
    pub fn post_reads(&self, reads: Vec<Read>) {
        // Those of the accounts the deploy and the guard follow outside the
        // store are told to them as reads.
        tasks::verify::post_reads(&self.ctx, reads);
    }

    /// **A trade a provider decoded**, for a build whose provider hands
    /// them over: judged as the module's decoder's fills are, where the
    /// index keeps the pool's state before.
    pub fn provided(&self, trade: dad_selfcheck::accuracy::Provided) {
        self.ctx.tasks.selfcheck.provided(trade);
    }

    /// **Each task's last work**, as [`Router::stop`] does it first (the
    /// snapshot saved, the directory written): for a router that must stop
    /// while something still holds it, before it is let go.
    pub fn stopping(&self) {
        for task in self.ctx.tasks.each() {
            task.stopping(&self.ctx);
        }
    }

    /// **Has the snapshot saved now**, beside the ones of
    /// `snapshot.every_s`, and returns at once: `snapshot_saves_total` says
    /// when it is done. A router started from a copy of it has a hole of
    /// seconds to repair, not of up to `every_s`. `false` without
    /// `state.dir`.
    pub fn save_snapshot(&self) -> bool {
        self.ctx.tasks.snapshot.ask(&self.ctx)
    }

    /// **Stops the router**: each task's last work first, then every
    /// thread is told to stop and waited for, [`threads::STOP_WAIT`] at
    /// most, whatever a thread is doing.
    pub fn stop(mut self) -> Stopped {
        self.stopping();
        match self.running.take() {
            Some(running) => running.stop(),
            None => Stopped::default(),
        }
    }
}

// A router dropped without [`Router::stop`] tells its threads to stop and
// waits for none of them: its threads' own drop does.
