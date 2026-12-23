//! **What the router's parts share** ([`Ctx`]), and the face of each task
//! a later part of the router adds ([`Task`]).

use std::sync::atomic::AtomicU64;
use std::sync::{Arc, Mutex};

use dad_api::ReadyView;
use dad_budget::{Ledger, PartSpec};
use dad_cold::Directory;
use dad_index::Index;
use dad_ingest::{AccountWrite, Poster, QueueSink, Repairs, TxSeen, Writer};
use dad_metrics::Report;
use dad_source::{Abilities, Event, FeedError, Reader, Stop, Want, WantCell};
use dad_store::{Put, Store};
use dad_venue::Registry;

use crate::deploy::Deploy;
use crate::extras::Extras;
use crate::module::{Module, Tapped};
use crate::profile::Profile;
use crate::ready::{Readiness, Warm};
use crate::settings::Settings;
use crate::start::StartError;
use crate::tasks::{
    chain::Chain, cold::Cold, crew::Crew, fresh::Fresh, repair::Repair, selfcheck::SelfCheck,
    snapshot::Snapshot, stream::Streams, trial::Trial, verify::Verify, Times,
};
use crate::threads::Threads;

/// **A task of the router**: its part of the start, of the writer's
/// thread, of readiness, of what the router reports and of its stop. Each
/// method does nothing unless the task says otherwise.
pub(crate) trait Task: Send + Sync {
    /// The parts of the ledger it declares: each is in the router's ledger
    /// from the start, found by its name.
    fn parts(&self) -> Vec<PartSpec> {
        Vec::new()
    }

    /// The abilities of the feeds the router is given, the feed of record
    /// first and the standby after it, before any thread runs: a feed the
    /// task cannot work with stops the start here, saying why.
    fn feeds(&self, abilities: &[Abilities]) -> Result<(), StartError> {
        let _ = abilities;
        Ok(())
    }

    /// Adds what the feeds are asked for on its behalf.
    fn watch(&self, want: &mut Want) {
        let _ = want;
    }

    /// Starts its work, once every part is made: a thread, or a task of
    /// the background workers.
    fn spawn(&self, ctx: &Arc<Ctx>, threads: &Threads) -> Result<(), StartError> {
        let _ = (ctx, threads);
        Ok(())
    }

    /// On the writer's thread, before its loop: what the store is given
    /// before the feed is followed (a snapshot loaded). The feed starts
    /// once every task's is done.
    fn load(&self, ctx: &Ctx, w: &mut Writer<'_>) {
        let _ = (ctx, w);
    }

    /// On the feed's thread, each event the feed of record pushes, before
    /// the writer's queue has it: cheap, and never waits.
    fn pushed(&self, e: &Event) {
        let _ = e;
    }

    /// On the feed's thread, once the index was told what was loaded,
    /// just before the feed of record runs.
    fn feed_started(&self) {}

    /// On the feed's thread, once the feed of record's `run` returned:
    /// how it ended.
    fn feed_ended(&self, ended: &Result<(), FeedError>) {
        let _ = ended;
    }

    /// On the writer's thread, after the index: an account put, and what
    /// the put did.
    fn written(&self, w: &mut Writer<'_>, put: &Put, write: &AccountWrite) {
        let _ = (w, put, write);
    }

    /// On the writer's thread, after the index: a transaction the feed
    /// streamed, its balances put.
    fn transaction(&self, w: &mut Writer<'_>, tx: &TxSeen) {
        let _ = (w, tx);
    }

    /// On the writer's thread, after the index published: a boundary.
    fn boundary(&self, w: &mut Writer<'_>) {
        let _ = w;
    }

    /// Adds its reds and warnings to the verdict.
    fn said(&self, ctx: &Ctx, view: &mut ReadyView) {
        let _ = (ctx, view);
    }

    /// Reports its metrics.
    fn report(&self, ctx: &Ctx, out: &mut dyn Report) {
        let _ = (ctx, out);
    }

    /// Its last work as the router stops, before any thread is told to.
    fn stopping(&self, ctx: &Ctx) {
        let _ = ctx;
    }
}

/// **The tasks**, a file each.
pub(crate) struct Tasks {
    pub profile: Profile,
    pub deploy: Deploy,
    pub chain: Chain,
    pub fresh: Fresh,
    pub repair: Repair,
    pub snapshot: Snapshot,
    pub cold: Cold,
    pub crew: Crew,
    pub selfcheck: SelfCheck,
    pub verify: Verify,
    pub trial: Trial,
    pub streams: Streams,
    /// Tasks a test of this crate adds.
    #[cfg(test)]
    pub more: Vec<Box<dyn Task>>,
}

impl Tasks {
    /// Every task, in the order each is started, told, asked for
    /// readiness and stopped.
    pub fn each(&self) -> impl Iterator<Item = &dyn Task> {
        let mine: [&dyn Task; 12] = [
            &self.profile,
            &self.deploy,
            &self.chain,
            &self.fresh,
            &self.repair,
            &self.snapshot,
            &self.cold,
            &self.crew,
            &self.selfcheck,
            &self.verify,
            &self.trial,
            &self.streams,
        ];
        #[cfg(test)]
        let more = self.more.iter().map(|t| &**t);
        #[cfg(not(test))]
        let more = std::iter::empty();
        mine.into_iter().chain(more)
    }
}

/// **What the router's parts share.**
pub(crate) struct Ctx {
    pub settings: Settings,
    pub registry: Arc<Registry>,
    pub modules: Vec<Module>,
    pub taps: Vec<Arc<Tapped>>,
    pub ledger: Arc<Ledger>,
    pub store: Arc<Store>,
    pub index: Arc<Index>,
    pub dir: Arc<dyn Directory>,
    pub reader: Arc<dyn Reader>,
    /// What other threads post to the writer.
    pub poster: Poster,
    /// The background's side of the writer's repairs: what it asks to be
    /// read from the node, and what it counted.
    pub repairs: Repairs,
    /// The sending side of the writer's queue, where a feed pushes: kept
    /// open as long as the router lives.
    pub queue: Arc<Mutex<QueueSink>>,
    /// What the feeds are asked for.
    pub want: Arc<WantCell>,
    pub extras: Extras,
    pub warm: Arc<Warm>,
    pub ready: Readiness,
    /// The times the tasks keep.
    pub times: Times,
    /// Tasks and blocking work that panicked.
    pub panics: Arc<AtomicU64>,
    /// The router's threads, which a task keeps to give them work after
    /// its start: a future, blocking work, a timer.
    pub threads: Threads,
    pub stop: Stop,
    pub tasks: Tasks,
    /// What the library's calls keep ([`crate::quote`]).
    pub calls: crate::quote::Calls,
}
