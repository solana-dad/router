//! **The pools the router does not hold**: the directory they are noted
//! in, and reading a pool on demand ([`quote`], the body of
//! [`Router::quote_cold`](crate::Router::quote_cold)).
//!
//! **The directory** is the one a build gives, else the router's own: on
//! disk in the state's folder (`state.dir`, [`DiskDirectory`]), merged on
//! blocking work when it is due and held within `directory.max_gb`, its
//! newest log synced at the stop and read back at the next start; with no folder, in memory, the part `cold.notes`
//! of the ledger, which readiness warns of (`directory_in_memory`): a
//! pool whose note it let go comes back only by a scan, a lookup or its
//! next trade, and a restart forgets every note.
//!
//! **A quote that may read** ([`quote`]): the quote from memory first,
//! served as it is when both mints were looked for in full, or when it
//! refuses for something no read changes. Else:
//!
//! - **a quote with a route in memory is answered at once** ([`behind`]):
//!   where the search serves the ask from what the router holds (a route
//!   that prices the whole amount in the ask's mode, builds and passes the
//!   limits; one route or a split, a buy or a sale, exact in or exact
//!   out), that answer is given with no read, no plan and no wait, as
//!   memory says it (not looked for in full: [`Looked::Unknown`], or
//!   [`Looked::Fetching`] where the index knows a pool to read), and what
//!   its coins miss is planned and read behind it, on the background
//!   lane: the next ask quotes on what the read brought. So is what a
//!   pool the search met misses (a far array of a pool narrowed, an
//!   account not held: [`to_read`]), the coins looked for in full or not,
//!   so that a better pool refused `not_held` is priced by the next ask
//!   while another route answers. The first answer can pay less than a
//!   pool not read yet would; it is never a pool's wrong price;
//! - **a build waits**: the quote a build of a pair makes
//!   ([`quote::Kind::Build`]) never takes the answer at once, as no
//!   transaction is made on what a read under way could still change. It
//!   waits for the read of what its coins miss, within `request.cold_ms`,
//!   and is quoted on what it brought. A build of a route it did not
//!   quote (a ticket, a quote sent back) waits the same way while a coin
//!   of the route's pair is not looked for in full ([`awaited`]), and the
//!   route is then judged on what the read brought. Where a build stops
//!   waiting before the read lands (past the deadline, every flight
//!   taken, the read failed, the plan never ran), it is answered
//!   `fetching`, never memory's route;
//! - **a request with no route in memory waits** for the read, within
//!   `request.cold_ms`: nothing priced, an account of a pool not held, or
//!   a decline a pool not read yet could lift (the limits declined every
//!   route, the pair holds only dust, the amount buys no atom, no route
//!   builds, the ask's venues leave no pool) while a mint of the ask was
//!   not looked for in full. A request is never told "no" on memory
//!   alone where a read could say "yes": where such a decline stops
//!   waiting before the read lands (past the deadline, every flight
//!   taken, the read failed, the plan never ran), it is answered
//!   `fetching` ([`NoAnswer::Fetching`], a mint being looked for), never
//!   the decline. So does a "no route" or a pool's refusal while the
//!   store holds absent, below its bound ([`bound`]), a mint of a pool
//!   of the ask's coins, or a vault of such a pool that misses an
//!   account, or what it misses ([`stale_named`]: read from a node
//!   behind the feed, or before the pool came): a read can lift it. Such
//!   an account the reader behind the requests is to read is left to it
//!   while it reads it ([`asked::reads`]); else each such request reads it. A repeat "no" for a coin whose pools
//!   walk no absence costs a lookup ([`Clean`]).
//!
//! Either way, for the mints of the ask that are not hubs, one plan of
//! what to read (for an ask between two hubs, only what the search found
//! missing on the pools it holds):
//!
//! - what the index finds the mints derive and does not hold
//!   ([`Index::look`](dad_index::Index::look)), what the search found
//!   missing (wanted from the head it saw where no pool's miss bounds it,
//!   [`searched_at`]), and the pools the directory notes for the mints and the
//!   index does not hold, with the accounts their notes name (read on
//!   blocking work where the directory is on disk);
//! - an account read not on chain lately (`cold.absent`, cleared by a
//!   write of it) is not read again: its absence is handed to the writer
//!   at the slot it was read, as a read. Only an absence read at or past
//!   the end of the last hole in the feed is believed ([`kept`]): the
//!   repair of a hole reads again what the store holds, never this memo,
//!   and a pool created in the hole would else stay "not on chain".
//!
//! **A fetch** takes the flights of the mints, all or none (`cold.flights`):
//! a second request for a mint in flight that waits waits for it to land
//! and quotes on what it brought; a quote that has a route is answered
//! at once and starts no fetch of its own. **Fetches behind an answer
//! hold at most half the flights** ([`BEHIND_MOST`]): past that, the
//! quote is answered from memory and nothing is fetched behind it (the
//! next ask of its coin asks again), so that a request that needs a read
//! to answer at all always finds a flight they did not take. A full table
//! evicts the oldest whole flight, stops its fetch and wakes its waiters.
//! Each round is one
//! call to the reader, of one slot (round 1: everything the plan names;
//! then what the pools read name, up to four rounds, a key once a fetch).
//! **What can be asked together is**: a pool the index lists that misses
//! an account names its two mints and its vaults in its own bytes
//! ([`Venue::names`](dad_venue::Venue::names)), so all of them are asked
//! for at once ([`lacking`]), not the one account its open stopped at, and
//! a pool that walks names every array its walks reach from the price
//! ([`Pool::reads`](dad_venue::Pool::reads)), asked for with them, not
//! the one each quote stops at: in round 1 for a pool the feed brought, in
//! the round after the one that read it for a pool a fetch found. A later round is made only for
//! what an earlier answer alone can name: a pool's account before its
//! vaults, the accounts a pool reads once it is open (a config, the
//! arrays a price walks). What a round read is handed to the
//! writer in the order that lets it keep it: the look's work (what to
//! want), then the reads of pools and of what is wanted already, then the
//! rest (the accounts a pool's note names, wanted once the pool is opened
//! at the boundary between the two); then a marker, which runs once every
//! hand before it is published. An account a hand let go, read before the
//! pool that wants it was opened (a pool its module opens through an
//! account its note names, which comes in the second hand), is handed
//! again, once, with no read. A pool read is admitted and published at
//! the slot of the read, which a quote on it carries (its steps'
//! `state_slot`). Only `null` is an absence, and of an account a held
//! pool names ([`lacking`]) only at its bound or past it ([`bound`]): a
//! mint or a vault the pool's account names, but one the pool misses, at
//! the slot of that account (made before the pool was), the earlier
//! pool's where two name it; what a pool that misses an account misses
//! (a vault of it as any other), from the slot it is wanted from: the
//! slot the pool began to miss it at where the feed's write of its
//! account published it, carried while each state after misses the same
//! account; the head the pool was opened at where it was opened another
//! way (read from a node behind the feed, opened from the store) or asleep
//! and opened again; for a pool woken for a request, none before the
//! boundary that publishes it, so that request settles no absence of it;
//! and never below the end of the last hole in the feed, as that end is
//! once the read is back, a making of it in a hole not being fed. What a
//! request's look asks (a pool a coin derives that the store does not
//! hold, an account a pool it opened lacks) is wanted from the head the
//! request saw. A pool that misses an
//! account in turn with another (A, B, A) or with none (A, nothing, A)
//! starts again at each change: while a node is behind each start, the
//! absence never settles and each request is answered `fetching`, never
//! a quote on a stale `null` (the known limit). A node behind the feed
//! answers `null` of an account made since, which is not handed over but
//! counted (`cold_stale_absences_total`) and asked of the reader behind
//! the requests again (what a pool woken for the request misses is asked
//! for once the boundary that publishes the pool comes). The writer, as it
//! applies a read, drops too a `null` read below the end of the last hole
//! as that end is then: a hole that came while the read was out. No read
//! is held to a slot, so what a node behind
//! answers present is kept, and an absence the store holds from an older
//! slot is read again. A read that fails is no answer: the
//! request is answered from memory, never "no route". A note
//! whose pool reads `null` is forgotten. A mint whose directory answer
//! was whole ([`Directory::pools_of_whole`]: every note given to it, none
//! let go, none lost) and every pool of which is now held or not on chain
//! is listed again ([`Index::relist`](dad_index::Index::relist)); a mint
//! read by pair, a directory that failed or was not whole, or a pool
//! listed still not held, lists nothing. A noted pool that is held and
//! not opened, whose account names no mint (a curve whose config names its
//! quote mint), is listed under no coin: its module says what it waits for,
//! which is read with the rest ([`waits_for`]).
//! The directory is read, and a
//! note forgotten, on the blocking threads, never on a thread that
//! answers.
//!
//! An absence `cold.absent` keeps is let go by a write that says the
//! account exists; one of no lamports and no bytes (an absence landed,
//! the cold path's own among them) keeps it.
//!
//! **An account not on chain is no account to read.** The store holds
//! its absence, and the pool's module reads it as a state (a bitmap
//! extension or an oracle never made, read as none) or refuses the pool
//! `absent` with its address: the pool is then absent it
//! ([`Status::Absent`]), or trades and its quotes are refused so, and
//! either way the search refuses it `absent`, which names no account to
//! read. A request whose pools are refused only so is answered their
//! refusal (`absent`, or `no_route` where the pool was a step of a longer
//! way) at its first ask and every one after, with no flight, no plan and
//! no read; but where the account is one [`stale_named`] looks at (a
//! mint of the pool; for a pool that misses an account, a vault of it or
//! what it misses) held absent below its bound, it
//! is read again first. Any other account the pool is refused absent for
//! (a vault of a pool that misses nothing, an array it walks to) is not
//! read again by a request. The account is bound in the pool's state and
//! wanted, as one not held is: the write that brings it opens the pool
//! again. An
//! absence the store learned from a read is believed while its slot is
//! one the store follows the chain from: the repair of a hole in the feed
//! that covers it reads it again, and once the store lets its row go it
//! is not held, and read as any other.
//!
//! **A coin never seen** ([`discover`]): a quote that has no route, for
//! a mint of which the index holds no pool, is looked at again: the mint is
//! discovered by the provider's lookup and the build's sources within the
//! deadline, else by scans in the background, the request told it is
//! being discovered; a mint found empty is remembered ten minutes, or one
//! where a hole in the feed was repaired since.
//!
//! **What nobody's request reads** ([`asked`]): the accounts the index
//! asks to be read (a pool the feed brought that misses its mint, the
//! successor of a curve that stopped, the account a pool its module could
//! not open waits for) and the images a balance made of a token account
//! are read with no request, on the background lane, under flights no
//! request waits on, a share of the flights at most and after the
//! requests' fetches.
//!
//! **One deadline** for the wait and the work of a request that waits,
//! `request.cold_ms` (500): past it the request is answered from memory,
//! `fetching` where nothing prices, and its fetch is handed to the
//! background workers and runs to its end. A request's fetch reads on
//! the immediate lane; a read the pacer has no call for at once (a
//! provider of a few calls a second, the lookup before it took the one it
//! lends) moves it to the background lane, where it waits its turn,
//! within the deadline and then past it, rather than ending with nothing
//! read. A request dropped before (its client gone) drops its fetch: its read gives back its pacer debt, its
//! flights are given back and who waited for them woken. A fetch behind
//! an answer already given runs to its end whatever becomes of the
//! request. Past the most flights, the request is answered from memory
//! (a decline a read could lift, `fetching`).

use std::future::Future;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::task::{Poll, Waker};
use std::time::{Duration, Instant};

use dad_api::{ReadyView, Said, Warning};
use dad_budget::{Bound, Ledger, PartSpec, Tier};
use dad_cold::absent::{self, Absences};
use dad_cold::disk::{self, DiskDirectory, FOLDER};
use dad_cold::fetch::{self, Plan};
use dad_cold::flight::{self, Flights, Lead, Taken};
use dad_cold::memory::{MemoryDirectory, PART};
use dad_cold::{Directory, DirectoryError, Discoveries, PoolNote};
use dad_index::{Look, ReadAsk};
use dad_ingest::{AccountWrite, Ask as Post, TxSeen, Work, Writer};
use dad_metrics::Report;
use dad_search::market::{Edges, Looked, Market, MintId, Pinned, Status};
use dad_search::route::{Answer, Ask, Fetching, NoAnswer};
use dad_source::{Lane, Read, ReadError};
use dad_store::{Got, Put, Store};
use dad_venue::{Address, Candidate, Refusal, Role, Walk};

use crate::ctx::{Ctx, Task};
use crate::quote::{self, Asked};
use crate::settings::Settings;
use crate::start::StartError;
use crate::threads::{Threads, Timer};

// What nobody's request reads: the index's asks and the images of a
// balance, read behind the requests.
pub(crate) mod asked;
// Every pool of a quiet venue, learned once at the start.
pub(crate) mod census;
// A coin never seen: what a quote with no route tries for a mint the
// index has no pool of.
pub(crate) mod discover;

/// How often the background looks whether the directory's merge is due.
pub const MERGE_LOOK: Duration = Duration::from_secs(1);

/// The most a fetch waits for the writer to publish what it handed over.
pub const LANDING_MOST: Duration = Duration::from_secs(5);

/// **The most mints fetches behind an answer hold**: half the flights,
/// so that a request that waits for a read always finds the other half
/// free of them.
pub const BEHIND_MOST: usize = flight::MOST / 2;

/// **The most coins kept as found clean** ([`Clean`]).
pub const CLEAN: usize = 4_096;

/// **The part the coins found clean are**: fixed, [`CLEAN`] places of a
/// number each.
pub const CLEAN_PART: PartSpec = PartSpec {
    name: "cold.clean",
    tier: Tier::Fixed,
    bound: Bound::Bytes(CLEAN as u64 * 8),
};

/// **The coins whose pools were last found refused for no account not on
/// chain and to name no account the store holds absent**
/// ([`stale_named`]), each with its mint's epoch then
/// ([`Market::epoch`]): a number that moves whenever a pool of the mint
/// comes, goes or changes status. While it does not move, a "no" on
/// memory for the coin is answered with no look at its pools: an absence
/// below its bound comes with a pool that came or changed, as an
/// absence a request or the reader lands is at its bound or past it.
/// [`CLEAN`] places, a coin's by its mint's number; one another coin
/// takes is let go, and looked at again. A coin whose pools name an
/// absence, read or to be read, is not kept: what the reader is asked
/// can change with no epoch moving.
struct Clean {
    places: Box<[AtomicU64]>,
}

impl Clean {
    fn new() -> Clean {
        Clean {
            places: (0..CLEAN).map(|_| AtomicU64::new(0)).collect(),
        }
    }

    /// What a place holds for `mint` at `epoch`: never 0, an empty place.
    fn of(mint: MintId, epoch: u32) -> u64 {
        (u64::from(mint.0) + 1) << 32 | u64::from(epoch)
    }

    fn place(&self, mint: MintId) -> &AtomicU64 {
        &self.places[mint.0 as usize % CLEAN]
    }

    /// Whether `mint` was found clean at `epoch`.
    fn holds(&self, mint: MintId, epoch: u32) -> bool {
        self.place(mint).load(Ordering::Acquire) == Self::of(mint, epoch)
    }

    /// `mint` found clean at `epoch`, read before it was looked at: an
    /// epoch moved since says it is to be looked at again.
    fn mark(&self, mint: MintId, epoch: u32) {
        self.place(mint)
            .store(Self::of(mint, epoch), Ordering::Release);
    }
}

/// Where the router's directory is.
enum Kind {
    Given,
    Memory,
    Disk { folder: PathBuf, max_bytes: u64 },
}

/// What the cold path did, counted.
#[derive(Default)]
struct Counts {
    /// Asks that wanted a read, and how each was answered.
    asked: AtomicU64,
    behind: AtomicU64,
    joined: AtomicU64,
    empty: AtomicU64,
    waited: AtomicU64,
    fetched: AtomicU64,
    failed: AtomicU64,
    late: AtomicU64,
    busy: AtomicU64,
    /// Rounds of reads, and the keys they read.
    rounds: AtomicU64,
    keys: AtomicU64,
    /// Absences handed over from `cold.absent` instead of being read.
    absences_reused: AtomicU64,
    /// Answers not on chain below the slot of the write that wanted the
    /// account, a node behind the feed, asked again: of a request's reads,
    /// and of the reader behind the requests.
    stale: AtomicU64,
    stale_behind: AtomicU64,
    relisted: AtomicU64,
    merges_failed: AtomicU64,
}

fn add(c: &AtomicU64, n: u64) {
    c.fetch_add(n, Ordering::Relaxed);
}

/// The cold path's task.
pub(crate) struct Cold {
    /// The directory a build gave, until the start takes it.
    given: Option<Box<dyn Directory>>,
    kind: Kind,
    disk: OnceLock<Arc<DiskDirectory>>,
    absent: OnceLock<Absences>,
    flights: OnceLock<Arc<Flights>>,
    /// The mints the fetches behind an answer hold, at most
    /// [`BEHIND_MOST`].
    behind_held: AtomicUsize,
    counts: Counts,
    discovery: discover::Discovery,
    /// The pools of the venues that ask for a census, learned at the start.
    census: census::Census,
    /// The reader behind the requests.
    asked: asked::Asked,
    /// The coins found clean, by their mints' epochs.
    clean: Clean,
    /// What a test builds with in place of the assembler: these tests'
    /// node holds no deploy of the `swap` program.
    #[cfg(test)]
    pub builds: OnceLock<Box<dyn dad_search::route::Buildable + Send + Sync>>,
    /// Set by a test that counts a request's calls: the reader behind the
    /// requests reads nothing.
    #[cfg(test)]
    pub behind_off: std::sync::atomic::AtomicBool,
}

impl Cold {
    pub fn new(settings: &Settings, given: Option<Box<dyn Directory>>) -> Cold {
        let kind = match (&given, &settings.state.dir) {
            (Some(_), _) => Kind::Given,
            (None, Some(dir)) => Kind::Disk {
                folder: dir.join(FOLDER),
                max_bytes: settings.directory.max_bytes,
            },
            (None, None) => Kind::Memory,
        };
        Cold {
            given,
            kind,
            disk: OnceLock::new(),
            absent: OnceLock::new(),
            flights: OnceLock::new(),
            behind_held: AtomicUsize::new(0),
            counts: Counts::default(),
            discovery: discover::Discovery::new(),
            census: census::Census::default(),
            asked: asked::Asked::default(),
            clean: Clean::new(),
            #[cfg(test)]
            builds: OnceLock::new(),
            #[cfg(test)]
            behind_off: std::sync::atomic::AtomicBool::new(false),
        }
    }

    /// The directory, once the ledger is made; the absences and the
    /// flights with it.
    pub fn directory(&mut self, ledger: &Arc<Ledger>) -> Result<Arc<dyn Directory>, StartError> {
        let part = |name: &str| {
            ledger
                .part(name)
                .ok_or_else(|| StartError::Undeclared(name.to_string()))
        };
        let absent = Absences::new(ledger.clone(), part(absent::PART.name)?);
        let flights = Flights::new(ledger.clone(), part(flight::PART.name)?);
        self.discovery.make(Discoveries::new(
            ledger.clone(),
            part(dad_cold::discover::PART.name)?,
        ));
        self.asked.make(ledger.clone(), part(asked::PART.name)?);
        self.asked.fly(ledger.clone(), part(asked::FLIGHTS.name)?);
        // The coins found clean are made whole at the start: fixed.
        ledger.charge(
            part(CLEAN_PART.name)?,
            u32::try_from(CLEAN).unwrap_or(u32::MAX),
            CLEAN as u64 * 8,
        );
        let _ = self.absent.set(absent);
        let _ = self.flights.set(flights);
        match (&self.kind, self.given.take()) {
            (_, Some(given)) => Ok(Arc::from(given)),
            (Kind::Disk { folder, max_bytes }, None) => {
                let parts = disk::Parts {
                    recent: part(disk::RECENT.name)?,
                    fences: Some(part(disk::FENCES)?),
                    merge: Some(part(disk::MERGE)?),
                };
                let disk = DiskDirectory::open(folder, ledger.clone(), parts, *max_bytes).map_err(
                    |e| StartError::Setting {
                        key: "state.dir",
                        why: e.to_string(),
                    },
                )?;
                let disk = Arc::new(disk);
                let _ = self.disk.set(disk.clone());
                Ok(disk)
            }
            (_, None) => Ok(Arc::new(MemoryDirectory::new(
                ledger.clone(),
                part(PART.name)?,
            ))),
        }
    }

    /// The directory on disk, where the router keeps its own there.
    pub fn disk(&self) -> Option<&Arc<DiskDirectory>> {
        self.disk.get()
    }

    fn absent(&self) -> Option<&Absences> {
        self.absent.get()
    }

    /// Whether a fetch holds `mint`'s flight.
    pub fn in_flight(&self, mint: &Address) -> bool {
        self.flights.get().is_some_and(|f| f.in_flight(mint))
    }
}

impl Task for Cold {
    /// The absences, the flights, and the directory's own parts where it
    /// is the router's: the notes in memory, or on disk the logs' notes
    /// held in memory and the base's fences.
    fn parts(&self) -> Vec<PartSpec> {
        let mut parts = vec![
            absent::PART,
            flight::PART,
            dad_cold::discover::PART,
            asked::PART,
            asked::FLIGHTS,
            CLEAN_PART,
        ];
        match &self.kind {
            Kind::Given => {}
            Kind::Memory => parts.push(PART),
            Kind::Disk { max_bytes, .. } => {
                parts.push(disk::RECENT);
                parts.push(disk::fences(*max_bytes));
                parts.push(disk::merge_part());
            }
        }
        parts
    }

    /// The reader behind the requests ([`asked`]); the census of the
    /// venues that ask for one ([`census`]); and the directory on
    /// disk's compaction (its closed logs made runs, its runs merged where
    /// due), on blocking work, whenever it is due.
    fn spawn(&self, ctx: &Arc<Ctx>, threads: &Threads) -> Result<(), StartError> {
        threads.task(asked::run(ctx.clone()));
        threads.task(census::run(ctx.clone()));
        let Some(disk) = self.disk().cloned() else {
            return Ok(());
        };
        let (task, timer) = (ctx.clone(), threads.timer());
        threads.task(async move {
            let ctx = task;
            loop {
                timer.sleep(MERGE_LOOK).await;
                if ctx.stop.is_stopped() {
                    return;
                }
                if !disk.merge_due() {
                    continue;
                }
                let d = disk.clone();
                match ctx.threads.blocking(move || d.compact()).await {
                    Some(Ok(_)) => {}
                    Some(Err(_)) => add(&ctx.tasks.cold.counts.merges_failed, 1),
                    None => return,
                }
            }
        });
        Ok(())
    }

    /// A write of an account lets its absence go.
    /// **Absences are kept here, from their landing**, on the writer's
    /// thread, where writes are applied in order: a write of no lamports
    /// and no bytes is kept where, once put, the store holds the account
    /// absent at a slot no older than it (at that slot); one older than a
    /// write already applied leaves the account present and is kept by no
    /// one. A write that says the account exists lets its absence go.
    fn written(&self, w: &mut Writer<'_>, _put: &Put, write: &AccountWrite) {
        let Some(absent) = self.absent() else {
            return;
        };
        if write.lamports != 0 || !write.data.is_empty() {
            absent.written(&write.key);
            return;
        }
        if let Got::Absent(slot) = w.store().get(&write.key) {
            if slot >= write.slot {
                absent.put(write.key, slot);
            }
        }
    }

    /// The images its balances made, kept to be read in full.
    fn transaction(&self, w: &mut Writer<'_>, tx: &TxSeen) {
        self.asked.balances(w.store(), tx);
    }

    fn said(&self, _ctx: &Ctx, view: &mut ReadyView) {
        if matches!(self.kind, Kind::Memory) {
            view.warnings.push(Said {
                code: Warning::DirectoryInMemory,
                name: None,
                detail: String::new(),
            });
        }
        if let Some(disk) = self.disk() {
            let stats = disk.disk_stats();
            let failed = self.counts.merges_failed.load(Ordering::Relaxed);
            let detail = if stats.set_aside {
                Some("a base file that did not read was set aside".to_string())
            } else if stats.failed > 0 {
                Some(format!("{} notes could not be written", stats.failed))
            } else if failed > 0 {
                Some(format!("{failed} merges failed"))
            } else {
                None
            };
            if let Some(detail) = detail {
                view.warnings.push(Said {
                    code: Warning::DirectoryUnavailable,
                    name: None,
                    detail,
                });
            }
        }
    }

    fn report(&self, ctx: &Ctx, out: &mut dyn Report) {
        let gauge = |n: u64| i64::try_from(n).unwrap_or(i64::MAX);
        let stats = ctx.dir.stats();
        out.gauge(
            "directory_notes",
            "Pools the directory notes.",
            &[],
            gauge(stats.notes),
        );
        out.gauge(
            "directory_bytes",
            "Bytes the directory's notes take.",
            &[],
            gauge(stats.bytes),
        );
        out.gauge(
            "directory_bound_bytes",
            "Bytes the directory may take; -1: no bound.",
            &[],
            if stats.bound == u64::MAX {
                -1
            } else {
                gauge(stats.bound)
            },
        );
        out.counter(
            "directory_evicted_total",
            "Notes the directory let go to hold its bound.",
            &[],
            stats.evicted,
        );
        if let Some(disk) = self.disk() {
            let d = disk.disk_stats();
            out.counter(
                "directory_merges_total",
                "Merges of the directory's logs into its base.",
                &[],
                d.merges,
            );
            out.counter(
                "directory_merges_failed_total",
                "Merges of the directory that failed.",
                &[],
                self.counts.merges_failed.load(Ordering::Relaxed),
            );
            out.counter(
                "directory_failed_total",
                "Notes and forgets whose record of the directory's log could not be written.",
                &[],
                d.failed,
            );
            out.counter(
                "directory_unread_total",
                "Records of the directory that did not read: torn at a log's end, or in the base.",
                &[],
                d.torn + d.unread,
            );
        }
        let c = &self.counts;
        for (outcome, n) in [
            ("behind", &c.behind),
            ("joined", &c.joined),
            ("empty", &c.empty),
            ("waited", &c.waited),
            ("fetched", &c.fetched),
            ("failed", &c.failed),
            ("late", &c.late),
            ("busy", &c.busy),
        ] {
            out.counter(
                "cold_requests_total",
                "Quotes that wanted a read, by how each was answered.",
                &[("outcome", outcome)],
                n.load(Ordering::Relaxed),
            );
        }
        out.counter(
            "cold_rounds_total",
            "Rounds of reads of the cold path, one call each.",
            &[],
            c.rounds.load(Ordering::Relaxed),
        );
        out.counter(
            "cold_keys_total",
            "Accounts the cold path read.",
            &[],
            c.keys.load(Ordering::Relaxed),
        );
        out.counter(
            "cold_absences_reused_total",
            "Accounts not read again: their absence was kept.",
            &[],
            c.absences_reused.load(Ordering::Relaxed),
        );
        for (by, n) in [("request", &c.stale), ("reader", &c.stale_behind)] {
            out.counter(
                "cold_stale_absences_total",
                "Accounts the node answered not on chain below the slot they were wanted at: asked again.",
                &[("by", by)],
                n.load(Ordering::Relaxed),
            );
        }
        out.counter(
            "cold_relisted_total",
            "Mints listed again once the directory was read for them.",
            &[],
            c.relisted.load(Ordering::Relaxed),
        );
        self.discovery.report(out);
        self.census.report(out);
        self.asked.report(ctx, out);
        let forgot = ctx.index.forgot();
        out.gauge(
            "index_forgotten_pools",
            "Pools the store forgot whose addresses the index keeps.",
            &[],
            gauge(forgot.held),
        );
        out.gauge(
            "index_forgotten_pools_bound",
            "The most pools forgotten whose addresses the index keeps.",
            &[],
            gauge(forgot.bound),
        );
        out.gauge(
            "fork_gated_pools",
            "Pools behind the gate (reread_gate) for a write of a slot the chain left, not read again nor written over by the fork taken yet.",
            &[],
            gauge(ctx.index.fork_gated()),
        );
        out.gauge(
            "index_coins_left",
            "Coins marked left (a pool of theirs let go past the bound), unlisted until a whole read of the directory.",
            &[],
            gauge(forgot.coins_left),
        );
        out.counter(
            "index_forgotten_pools_evicted_total",
            "Pools forgotten whose addresses the index let go, their mints marked left.",
            &[],
            forgot.evicted,
        );
        let work = ctx.index.rates_work();
        for (what, n) in [
            ("pools", work.pools),
            ("rates", work.rates),
            ("middles", work.middles),
            ("ladders", work.ladders),
            ("spots", work.spots),
        ] {
            out.counter(
                "index_rates_work_total",
                "What the writer worked out again for the busy mints' rates (route.between_busy).",
                &[("what", what)],
                n,
            );
        }
    }

    /// The directory on disk's newest log synced to the disk: nothing
    /// noted is lost if the machine stops too. It is not merged: a merge
    /// of a base of millions of pools takes a minute, and the logs, at
    /// most [`LOG_BYTES`](dad_cold::disk::LOG_BYTES) past the last merge,
    /// are read back at the next start.
    fn stopping(&self, _ctx: &Ctx) {
        if let Some(disk) = self.disk() {
            let _ = disk.sync();
        }
    }
}

/// **What a request plans to read**, worked out before any flight is
/// taken.
struct First {
    /// The ask's mints that are not hubs.
    coins: Vec<Address>,
    /// The mints across their pools read with them ([`bridges`]).
    bridged: Vec<Address>,
    /// What the look hands the writer: the coins derived, the pools opened
    /// from the store, the accounts to want.
    work: Option<Work>,
    /// What round 1 reads, the accounts of pools and those wanted already
    /// first, then the rest.
    pools: Vec<Address>,
    rest: Vec<Address>,
    /// The slots held pools want accounts of `rest` from ([`lacking`]).
    bounds: Vec<Wanted>,
    /// Absences kept, handed over as reads.
    absent: Vec<Read>,
    /// The pools of notes to read or to open ([`unopened`]): a note whose
    /// pool is not on chain is forgotten.
    noted: Vec<Address>,
    /// The mints whose directory was read whole: the mark seen before,
    /// and the pools listed.
    listed: Vec<(Address, u32, Vec<Address>)>,
}

impl First {
    fn is_empty(&self) -> bool {
        self.work.is_none()
            && self.pools.is_empty()
            && self.rest.is_empty()
            && self.absent.is_empty()
    }
}

/// Whether the store holds `key`, or its absence at a slot it follows the
/// chain from.
fn known(store: &Store, key: &Address) -> bool {
    known_since(store, key, 0)
}

/// Whether the store holds `key`, or its absence at a slot it follows the
/// chain from, `since` or past it: an absence older than the write that
/// wanted the key was read from a node behind the feed.
fn known_since(store: &Store, key: &Address, since: u64) -> bool {
    match store.get(key) {
        Got::Present(..) => true,
        Got::Absent(slot) => slot >= since && !store.unverified(slot),
        Got::NotHeld => false,
    }
}

/// **The slot a held pool wants `key` from** in `bounds` (0: none), what
/// a pool misses raised to `covered`, the end of the last hole in the
/// feed: of two pools that name it, the earlier. A pool's account names
/// its mints and vaults; those the pool does not miss were made before
/// the pool was, so its account's slot bounds them. What a pool misses
/// (one of its vaults as any other) is wanted from the slot it began to
/// miss it at, from the head a pool opened another way or asleep and
/// opened again was opened at, from no slot yet for a pool woken for a
/// request (`u64::MAX`), and from the end of the last hole: a making of
/// it from there is fed. What a request's look asks is wanted from the
/// head the request saw. A node at that slot or past it is not behind the
/// making of what it names, so a `null` there is its absence; one below
/// it may be.
fn bound(bounds: &[Wanted], key: &Address, covered: u64) -> u64 {
    bounds
        .iter()
        .filter(|(k, ..)| k == key)
        .map(|&(_, slot, raised)| if raised { slot.max(covered) } else { slot })
        .min()
        .unwrap_or(0)
}

/// **A slot a held pool wants an account from** ([`lacking`]): the
/// account, the slot, and whether the end of the last hole in the feed
/// raises it, as it is when a read is judged: so it does for what a pool
/// misses, a making of which in a hole is not fed.
type Wanted = (Address, u64, bool);

/// **The slot of the absence `cold.absent` keeps for `key`, where it is
/// believed**: read at or past the end of the last hole in the feed
/// (`Coverage::read_from`; the repair of a hole reads again what the store
/// holds, never this memo), at a slot the store verifies.
fn kept(ctx: &Ctx, key: &Address) -> Option<u64> {
    let slot = ctx.tasks.cold.absent()?.get(key)?;
    let store = &*ctx.store;
    (slot >= store.coverage().read_from() && !store.unverified(slot)).then_some(slot)
}

/// The mints of `ask` that are not hubs, once each.
fn coins(ctx: &Ctx, ask: &Ask) -> Vec<Address> {
    let mut coins = Vec::with_capacity(2);
    for mint in [ask.input, ask.output] {
        if !ctx.settings.route.hubs.contains(&mint) && !coins.contains(&mint) {
            coins.push(mint);
        }
    }
    coins
}

/// **Whether the quote from memory wants a read.** What it served, where
/// a mint was not looked for in full; that something is being read; and a
/// decline a pool not read yet could lift (the limits declined every
/// route, the pair holds only dust, the amount buys no atom, no route
/// builds, the ask's venues leave no pool), while a mint of the ask was
/// not looked for in full: the search says each of these before it says
/// that a mint is still being looked for, and none is a "no" a request is
/// given on memory alone. Nor is a "no route" or a pool's refusal while a
/// pool of the ask's coins names an account the store holds absent below
/// its bound ([`stale_named`]).
fn wants(ctx: &Ctx, ask: &Ask, memory: &Result<Answer, NoAnswer>) -> bool {
    match memory {
        Ok(answer) => answer.looked != Looked::Complete,
        Err(NoAnswer::Fetching(_)) => true,
        Err(no @ (NoAnswer::NoRoute | NoAnswer::Refused(_))) => {
            liftable(ctx, ask, no) || stale_named(ctx, ask)
        }
        Err(no) => liftable(ctx, ask, no),
    }
}

/// **Whether a pool of the ask's coins names an account the store holds
/// absent below its bound** ([`lacking`], [`bound`]), that the
/// reader behind the requests is to read already: an absence read from a
/// node behind the feed, or before the pool came, whose ask was let go
/// (past [`dad_index::ASKED`]) or never made (the pool's first open was
/// before). The pool is refused for it, or trades on a mint it has not;
/// a read can lift that "no". Once a request read it, a `null` below the
/// bound again is asked of the reader behind the requests
/// ([`Index::fetch_again`](dad_index::Index::fetch_again)), whose backoff
/// bounds what follows: while it waits there, no request reads it again.
/// **But of these the reader takes only mints while the state tier has no
/// room, and nothing at its bound** ([`asked::reads`]): then
/// an ask waiting is no read to come, and each such request reads it,
/// one read a request while the node is behind. One answered at the
/// bound or past it is a real absence, and names nothing to read until
/// its bound passes it: for a mint or a vault, a write of the pool's
/// account; for what a pool misses, a new start of the miss, or a hole
/// in the feed past it.
///
/// **A repeat costs a lookup**: a coin whose pools are refused for no
/// account not on chain and name no account held absent is kept with
/// its mint's epoch ([`Clean`]), and not looked at again until a pool of
/// it comes, goes or changes status. One whose pools walk any absence is
/// looked at each time: a write of a pool's account moves no epoch.
fn stale_named(ctx: &Ctx, ask: &Ask) -> bool {
    let clean = &ctx.tasks.cold.clean;
    let (mut named, mut bounds) = (Vec::new(), Vec::new());
    for coin in coins(ctx, ask) {
        let Some(mint) = ctx.index.mint(&coin) else {
            continue;
        };
        // A coin found clean, its pools unchanged since: no look.
        let epoch = ctx.index.epoch(mint);
        if clean.holds(mint, epoch) {
            continue;
        }
        named.clear();
        bounds.clear();
        let absent = lacking(ctx, &[coin], false, &mut named, &mut bounds);
        for key in &named {
            if matches!(ctx.store.get(key), Got::Absent(_)) && !asked::reads(ctx, key) {
                return true;
            }
        }
        // Kept clean only where it walked no absence at all.
        if !absent {
            clean.mark(mint, epoch);
        }
    }
    false
}

/// **A decline a pool not read yet could lift** (see [`wants`]), while a
/// mint of the ask was not looked for in full.
fn liftable(ctx: &Ctx, ask: &Ask, no: &NoAnswer) -> bool {
    matches!(
        no,
        NoAnswer::Declined(..)
            | NoAnswer::LowLiquidity(_)
            | NoAnswer::NothingToSell { .. }
            | NoAnswer::Unbuildable(_)
            | NoAnswer::FilteredOut
    ) && [ask.input, ask.output]
        .iter()
        .any(|mint| ctx.index.looked(mint) != Looked::Complete)
}

/// **How a request waits for the read of what its coins miss.**
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Waits {
    /// A quote: a route in memory is answered at once, and read behind.
    Quote,
    /// The quote of a pair a build makes: it waits where memory has a
    /// route too.
    Build,
    /// A build of a route it did not quote (a ticket, a quote sent back):
    /// it waits while a coin of the route's pair is not looked for in
    /// full, whatever memory answers.
    Route,
}

/// **The answer of a request that stops waiting before its read lands**
/// (past the deadline, every flight taken, the read failed, the plan
/// never ran): a decline a read could still lift is no "no", and a route
/// a build would sign is no route, while a mint it trades was not looked
/// for in full: each is said as the search says a mint not looked for in
/// full, `fetching`. A build of a route it did not quote is never built
/// on such a stop.
#[expect(
    clippy::result_large_err,
    reason = "the search's own answer, carried in place with no allocation"
)]
fn unlanded(
    ctx: &Ctx,
    ask: &Ask,
    waits: Waits,
    answer: Result<Answer, NoAnswer>,
) -> Result<Answer, NoAnswer> {
    let fetching = || {
        Err(NoAnswer::Fetching(Fetching {
            discovering: true,
            ..Fetching::default()
        }))
    };
    match answer {
        Err(no) if liftable(ctx, ask, &no) => fetching(),
        Ok(found) if waits == Waits::Build && found.looked != Looked::Complete => fetching(),
        _ if waits == Waits::Route => fetching(),
        answer => answer,
    }
}

/// Whether every coin of `ask` was looked for in full.
fn looked_for(ctx: &Ctx, ask: &Ask) -> bool {
    [ask.input, ask.output].iter().all(|coin| {
        ctx.settings.route.hubs.contains(coin) || ctx.index.looked(coin) == Looked::Complete
    })
}

/// **What the pools `coins` are listed with miss, all of it**: a pool the
/// index lists that misses an account says one, the one its open stopped
/// at; its own account, which the store holds, names its two mints and
/// the vault of each in its own bytes
/// ([`Venue::names`](dad_venue::Venue::names); no address is derived), and
/// each of them the store does not know is asked for with it, in the same
/// call. A pool read by a fetch is listed when its read lands, so the
/// round after it asks for all it names.
///
/// **The mints of every pool listed, at the slot of the pool's own
/// account** (`bounds`; where two pools name one, the earlier pool's,
/// [`bound`]), with what a pool that misses an account misses: its mints
/// and vaults at that slot, as its account names them (made before the
/// pool was), but the one it misses; and what it misses from the slot it
/// is wanted from ([`dad_index::IndexPin::missing_since`], raised to the
/// end of the last hole in the feed when a read of it is judged; named
/// by its account, or by its module from it). A mint the store does not
/// hold at its bound or past it (not held, or absent from an older slot)
/// is read too, of a pool that trades as of one that misses an account,
/// and a read that answers one of them not on chain below it is from a
/// node behind the feed, no absence.
///
/// **Where a request reads (`walks`), what a quote through each pool
/// reads besides it** ([`Pool::reads`](dad_venue::Pool::reads), both
/// ways, as far as what is held says): of a pool that walks, every array
/// its walks reach from the price, asked for together rather than one a
/// round as each quote stops at the next; wanted from no slot, so that a
/// `null` of one settles no absence.
///
/// **Whether an absence is in what it walked**, returned: a pool refused
/// for an account not on chain ([`Status::Absent`]), or an account it
/// names held absent, at its bound or past it or below. Such a coin can
/// come to name an account to read with no epoch of its mints moving (a
/// write of the pool's account raises the slot that names it): it is not
/// kept clean ([`Clean`]).
fn lacking(
    ctx: &Ctx,
    coins: &[Address],
    walks: bool,
    out: &mut Vec<Address>,
    bounds: &mut Vec<Wanted>,
) -> bool {
    let (index, store) = (&*ctx.index, &*ctx.store);
    let mut edges = Edges::new();
    let mut named: Vec<Wanted> = Vec::new();
    let mut absent = false;
    let covered = store.coverage().read_from();
    for coin in coins {
        let Some(mint) = index.mint(coin) else {
            continue;
        };
        edges.clear();
        index.edges(mint, &mut edges);
        for edge in edges.iter() {
            let Some(pin) = index.pool(edge.pool) else {
                continue;
            };
            let held = pin.held();
            let Got::Present(account, slot, _) = store.get(&held.key) else {
                continue;
            };
            absent |= matches!(held.status, Status::Absent(_));
            let pair = held.pool.pair();
            named.extend([pair.base.mint, pair.quote.mint].map(|m| (m, slot, false)));
            // What a quote through the pool reads besides it, as far as what
            // is held says (where a request reads, `walks`): of a pool that
            // walks, every array its walk can reach from the price, both
            // ways (the search prices the ask's way, a spot answer or a
            // reference of the pair the other), all of them in the next
            // call, not the one each quote stops at a round. None of it is
            // wanted from any slot (`u64::MAX`): a `null` of it settles no
            // absence, which stays the reader's, or the miss's once the
            // pool misses it.
            if walks {
                for input in [pair.base.mint, pair.quote.mint] {
                    let reads = held.pool.reads(&input, Walk::WIDEST, held.accounts);
                    named.extend(reads.into_iter().map(|k| (k, u64::MAX, false)));
                }
            }
            // What a pool that misses an account misses (an account its
            // own names, or one its module derives for it, as an array a
            // price walks to), read at the slot it is wanted from or past
            // it (`missing_since`): the slot the pool began to miss it at,
            // the head it was published at where the feed's write of its
            // account did not publish it, and, for a pool woken for this
            // request that has none yet, the head the store is at now: the
            // pool's own slot would take a `null` from a node between that
            // slot and the head as an absence, of an account made since;
            // and never below the end of the last hole in the feed, in
            // which a making of it was not fed (the repair reads again only
            // what the store holds). A real absence of it waits until the
            // node passes that slot, however often the pool is written
            // since.
            let Status::Missing(missing) = held.status.clone() else {
                continue;
            };
            let since = match pin.missing_since() {
                0 => store.head().max(slot),
                since => since,
            };
            named.push((missing, since, true));
            for (venue, role) in ctx.registry.roles(&account.owner, &account.data) {
                if role != Role::Pool {
                    continue;
                }
                if let Some(pair) = venue.names(role, &account.data) {
                    let keys = pair
                        .mints
                        .into_iter()
                        .chain(pair.vaults.into_iter().flatten());
                    // What it misses is bound as what it misses, never
                    // at the pool's own slot as a mint or a vault its
                    // account names, made before the pool was.
                    named.extend(keys.filter(|k| *k != missing).map(|k| (k, slot, false)));
                }
            }
        }
    }
    for (key, slot, raised) in named {
        let got = store.get(&key);
        absent |= matches!(got, Got::Absent(_));
        let from = if raised { slot.max(covered) } else { slot };
        let known = match got {
            Got::Present(..) => true,
            Got::Absent(at) => at >= from && !store.unverified(at),
            Got::NotHeld => false,
        };
        if known {
            continue;
        }
        if !out.contains(&key) {
            out.push(key);
        }
        bounds.push((key, slot, raised));
    }
    absent
}

/// **The pools of `notes` a fetch has to open**: those the store does not
/// know, and those it holds that wait for an account ([`waits_for`]).
fn unopened(ctx: &Ctx, notes: &[PoolNote]) -> Vec<Address> {
    (notes.iter())
        .map(|n| n.pool)
        .filter(|pool| !known(&ctx.store, pool) || waits_for(ctx, pool).is_some())
        .collect()
}

/// **The account the pool at `pool`, held, waits for to be opened**, and
/// the slot of the pool's own account, which was made after it. Only of a
/// pool whose account names no mint (a curve whose config says its quote
/// mint): the index lists it under no coin before it is opened, so that
/// nothing but its note leads a request to what it misses ([`lacking`]
/// reads what the pools listed miss).
fn waits_for(ctx: &Ctx, pool: &Address) -> Option<(Address, u64)> {
    let store = &*ctx.store;
    let Got::Present(account, slot, _) = store.get(pool) else {
        return None;
    };
    let (key, since) = (ctx.registry.roles(&account.owner, &account.data))
        .filter(|(venue, role)| *role == Role::Pool && venue.names(*role, &account.data).is_none())
        .find_map(
            |(venue, _)| match venue.open(&Candidate::account(*pool), store) {
                Err(Refusal::NotHeld(key) | Refusal::Absent(key)) => Some((key, slot)),
                _ => None,
            },
        )?;
    (!known_since(store, &key, since)).then_some((key, since))
}

/// What the pools `noted` that are held wait for ([`waits_for`]), into
/// `rest`, each with the slot it is wanted from in `bounds`.
fn waited(ctx: &Ctx, noted: &[Address], rest: &mut Vec<Address>, bounds: &mut Vec<Wanted>) {
    for (key, slot) in noted.iter().filter_map(|pool| waits_for(ctx, pool)) {
        if !rest.contains(&key) {
            rest.push(key);
        }
        bounds.push((key, slot, false));
    }
}

/// **What the directory notes for `mint`** and the store does not know:
/// the pools first (their accounts are kept by their venue's role; what a
/// note names is kept once its pool is opened), then what the notes name,
/// and the mint itself; read by pair with `other` where the directory
/// holds too many notes of it to list (none: nothing).
fn from_directory(ctx: &Ctx, mint: &Address, other: Option<&Address>) -> Noted {
    let store = &*ctx.store;
    let mut notes: Vec<PoolNote> = Vec::new();
    // The mark before the read: one a pool let go since adds is not
    // lifted by this read.
    let seen = ctx.index.left(mint);
    ctx.index.notes_read(mint);
    let whole = match ctx.dir.pools_of_whole(mint, &mut notes) {
        Ok(whole) => whole,
        Err(DirectoryError::ByPair { .. }) => {
            if other.is_none_or(|other| ctx.dir.pools_of(mint, Some(other), &mut notes).is_err()) {
                notes.clear();
            }
            false
        }
        Err(DirectoryError::Failed(_)) => {
            notes.clear();
            false
        }
    };
    let mut keys = Vec::new();
    fetch::noted(&notes, |k| known(store, k), &mut keys);
    let noted = unopened(ctx, &notes);
    let (pools, mut rest): (Vec<Address>, Vec<Address>) =
        keys.into_iter().partition(|key| noted.contains(key));
    if !known(store, mint) {
        rest.push(*mint);
    }
    Noted {
        pools,
        rest,
        noted,
        listed: whole.then(|| (*mint, seen, notes.iter().map(|n| n.pool).collect())),
    }
}

/// [`from_directory`]'s read of a mint.
struct Noted {
    pools: Vec<Address>,
    rest: Vec<Address>,
    noted: Vec<Address>,
    listed: Option<(Address, u32, Vec<Address>)>,
}

impl Noted {
    fn into(
        self,
        pools: &mut Vec<Address>,
        rest: &mut Vec<Address>,
        noted: &mut Vec<Address>,
        listed: &mut Vec<(Address, u32, Vec<Address>)>,
    ) {
        pools.extend(self.pools);
        rest.extend(self.rest);
        noted.extend(self.noted);
        listed.extend(self.listed);
    }
}

/// **The mints across the pools of `coins`**, but hubs, the coins and
/// those of `had`: the pool of a coin with another coin is the last step
/// of a route whose middle is a pool of that other coin, which the coin's
/// own reads never name. Read with the coins, such a route is quoted on
/// the first request, not only once something else brought the middle
/// pool in. First those of a coin no pool held pairs with a hub, which no
/// other route reaches; then those of a coin that has one, the deepest
/// towards it first: a hub, then a coin, then the coin asked is the route
/// of three steps the search tries through a coin's deepest neighbours
/// ([`Tier::HubThenNeighbour`](dad_search::route::tiers::Tier)), and it
/// can pay more than the hub's own pool of the coin. Every one of them,
/// however many: a route through the shallowest can pay the most, and
/// the search looks at every middle it holds, past its tiers' lists
/// ([`tiers`](dad_search::route::tiers)).
fn bridges(ctx: &Ctx, coins: &[Address], had: &[Address]) -> Vec<Address> {
    let (index, store) = (&*ctx.index, &*ctx.store);
    let hubs = &ctx.settings.route.hubs;
    // The mints across a coin with no hub, then those across a coin with
    // one, each with how deep its pools with the coin are.
    let mut alone: Vec<Address> = Vec::new();
    let mut hubbed: Vec<(u64, Address)> = Vec::new();
    let mut edges = Edges::new();
    let mut across: Vec<(u64, Address)> = Vec::new();
    for coin in coins {
        let Some(mint) = index.mint(coin) else {
            continue;
        };
        edges.clear();
        index.edges(mint, &mut edges);
        across.clear();
        let mut has_hub = false;
        for edge in edges.iter() {
            let Some(pin) = index.pool(edge.pool) else {
                continue;
            };
            let held = pin.held();
            if !matches!(store.get(&held.key), Got::Present(..)) {
                continue;
            }
            let pair = held.pool.pair();
            let other = if pair.base.mint == *coin {
                pair.quote.mint
            } else {
                pair.base.mint
            };
            if hubs.contains(&other) {
                has_hub = true;
                continue;
            }
            if coins.contains(&other) || had.contains(&other) {
                continue;
            }
            let depth = index.depth(edge.pool, mint);
            match across.iter_mut().find(|(_, m)| *m == other) {
                Some(seen) => seen.0 = seen.0.max(depth),
                None => across.push((depth, other)),
            }
        }
        if has_hub {
            hubbed.extend(&across);
        } else {
            alone.extend(across.iter().map(|(_, m)| *m));
        }
    }
    // Deepest first; ties in the fixed order the edges came in.
    hubbed.sort_by_key(|&(depth, _)| std::cmp::Reverse(depth));
    let mut out: Vec<Address> = Vec::new();
    for other in alone.into_iter().chain(hubbed.into_iter().map(|(_, m)| m)) {
        if !out.contains(&other) {
            out.push(other);
        }
    }
    out
}

/// **Round 1's plan** for `coins`, the mints of `ask` that are not hubs
/// (see the [module](self)); `missing`, the accounts the search from
/// memory found missing.
fn plan(ctx: &Ctx, coins: Vec<Address>, ask: &Ask, missing: Vec<Address>) -> First {
    let store = &*ctx.store;
    // The mints across the coins' pools: their pools are the middle of
    // the coins' routes.
    let bridged = bridges(ctx, &coins, &[]);
    let reach: Vec<Address> = coins.iter().chain(&bridged).copied().collect();
    let mut look = Look::new();
    ctx.index.look(&reach, &mut look);
    let mut pools: Vec<Address> = look.fetch().to_vec();
    let mut rest: Vec<Address> = missing;
    let searched = rest.len();
    let mut bounds = Vec::new();
    lacking(ctx, &reach, true, &mut rest, &mut bounds);
    looked_at(store, &pools, &mut bounds);
    searched_at(store, &rest[..searched], &mut bounds);
    let mut noted = Vec::new();
    let mut listed = Vec::new();
    for coin in &coins {
        // Read by pair where the directory says so: with the other mint of
        // the ask.
        let other = if ask.input == *coin {
            ask.output
        } else {
            ask.input
        };
        let other = (other != *coin).then_some(other);
        let found = from_directory(ctx, coin, other.as_ref());
        found.into(&mut pools, &mut rest, &mut noted, &mut listed);
    }
    for bridge in &bridged {
        from_directory(ctx, bridge, None).into(&mut pools, &mut rest, &mut noted, &mut listed);
    }
    waited(ctx, &noted, &mut rest, &mut bounds);
    // Absences kept are handed over, not read again.
    let mut absent = Vec::new();
    {
        let mut keep = |key: &Address| match kept(ctx, key) {
            Some(slot)
                if slot >= bound(&bounds, key, store.coverage().read_from())
                    && !matches!(store.get(key), Got::Present(..)) =>
            {
                if noted.contains(key) {
                    let _ = ctx.dir.forget(key);
                } else if !absent.iter().any(|r: &Read| r.key == *key) {
                    absent.push(Read {
                        key: *key,
                        slot,
                        account: None,
                    });
                }
                false
            }
            _ => true,
        };
        pools.retain(&mut keep);
        rest.retain(&mut keep);
    }
    add(&ctx.tasks.cold.counts.absences_reused, absent.len() as u64);
    First {
        coins,
        bridged,
        work: look.work(&ctx.index),
        pools,
        rest,
        bounds,
        absent,
        noted,
        listed,
    }
}

/// **A marker the writer runs** once every hand posted before it is
/// published: each ask is applied with a boundary of its own.
#[derive(Default)]
struct Marker {
    landed: Mutex<(bool, Option<Waker>)>,
}

/// Posts `asks` to the writer, then a marker, and waits for the marker
/// at most [`LANDING_MOST`]: whether it ran.
pub(crate) async fn land(ctx: &Ctx, timer: &Timer, asks: Vec<Post>) -> bool {
    land_by(ctx, timer, asks, Instant::now() + LANDING_MOST).await
}

/// [`land`], waiting for the marker no later than `until` either: a
/// request's wait for the writer ends at the request's deadline.
pub(crate) async fn land_by(ctx: &Ctx, timer: &Timer, asks: Vec<Post>, until: Instant) -> bool {
    for ask in asks {
        ctx.poster.post(ask);
    }
    let marker = Arc::new(Marker::default());
    let mine = marker.clone();
    ctx.poster.post(Post::Opened(Box::new(move |_, _| {
        let mut landed = mine.landed.lock().unwrap_or_else(PoisonError::into_inner);
        landed.0 = true;
        if let Some(waker) = landed.1.take() {
            waker.wake();
        }
    })));
    let mut ran = std::future::poll_fn(|cx| {
        let mut landed = marker.landed.lock().unwrap_or_else(PoisonError::into_inner);
        if landed.0 {
            return Poll::Ready(());
        }
        landed.1 = Some(cx.waker().clone());
        Poll::Pending
    });
    let mut ran = Pin::new(&mut ran);
    let until = until.min(Instant::now() + LANDING_MOST);
    within(&mut ran, timer, until).await.is_some()
}

/// `f`'s output, or `None` where `until` came first.
pub(crate) async fn within<F: Future + Unpin>(
    f: &mut F,
    timer: &Timer,
    until: Instant,
) -> Option<F::Output> {
    let mut sleep = timer.sleep(until.saturating_duration_since(Instant::now()));
    std::future::poll_fn(|cx| {
        if let Poll::Ready(out) = Pin::new(&mut *f).poll(cx) {
            return Poll::Ready(Some(out));
        }
        if Pin::new(&mut sleep).poll(cx).is_ready() {
            return Poll::Ready(None);
        }
        Poll::Pending
    })
    .await
}

/// How a fetch ended.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Fetched {
    Done,
    /// A read failed: no answer, and nothing kept of it.
    Failed(ReadError),
    /// The writer did not publish in time, or the flight was evicted.
    Unlanded,
}

/// **The coins of a fetch, and the mints across their pools**: as it ends,
/// each is marked as given a pool nobody read
/// ([`Index::noted`](dad_index::Index::noted)), unless the fetch read every
/// pool the directory notes for them. What it read of the pools a coin
/// derives leaves the coin looked for in full, and a route through any
/// other pool would then answer every later ask, the pools a fetch that
/// failed, was evicted or dropped, or spent its rounds never read for no
/// one.
struct Unread {
    ctx: Arc<Ctx>,
    coins: Vec<Address>,
    /// Whether every pool noted was read.
    read: bool,
}

impl Drop for Unread {
    fn drop(&mut self) {
        if !self.read {
            for coin in &self.coins {
                self.ctx.index.noted(coin);
            }
        }
    }
}

/// **A fetch**, led with `lead` (see the [module](self)): rounds of
/// reads on `lane`, each handed to the writer, until nothing new is
/// named or four rounds; then the mints read whole listed again.
async fn run(ctx: Arc<Ctx>, lead: Lead, first: First, ask: Asked, lane: Lane) -> Fetched {
    let mut evicted = lead.evicted();
    let mut fetch = std::pin::pin!(fetch(ctx, first, ask, lane));
    std::future::poll_fn(|cx| {
        if Pin::new(&mut evicted).poll(cx).is_ready() {
            return Poll::Ready(Fetched::Unlanded);
        }
        fetch.as_mut().poll(cx)
    })
    .await
}

async fn fetch(ctx: Arc<Ctx>, first: First, ask: Asked, mut lane: Lane) -> Fetched {
    let timer = ctx.threads.timer();
    let counts = &ctx.tasks.cold.counts;
    let mut plan = Plan::new();
    let First {
        coins,
        bridged,
        mut work,
        mut pools,
        mut rest,
        mut bounds,
        mut absent,
        mut noted,
        mut listed,
        ..
    } = first;
    // The coins and the mints across their pools ([`bridges`]).
    let mut reach: Vec<Address> = coins.iter().chain(&bridged).copied().collect();
    let mut unread = Unread {
        ctx: ctx.clone(),
        coins: reach.clone(),
        read: false,
    };
    let mut nulls: Vec<Address> = Vec::new();
    // What a walk named that a read answered `null` below no slot it was
    // wanted at, its read kept, to settle or read again once a pool misses
    // it.
    let mut walked: Vec<Read> = Vec::new();
    // What this fetch read, to hand again what a hand let go.
    let mut got: Vec<Read> = Vec::new();
    let mut outcome = Fetched::Done;
    loop {
        let named: Vec<Address> = pools.iter().chain(rest.iter()).copied().collect();
        let Some(keys) = plan.round(named) else {
            // Nothing to read: what the look found is handed over alone.
            let asks: Vec<Post> = work
                .take()
                .map(Post::Opened)
                .into_iter()
                .chain((!absent.is_empty()).then(|| Post::Read(std::mem::take(&mut absent))))
                .collect();
            if !asks.is_empty() && !land(&ctx, &timer, asks).await {
                outcome = Fetched::Unlanded;
            }
            break;
        };
        add(&counts.rounds, 1);
        add(&counts.keys, keys.len() as u64);
        let mut read = ctx.reader.accounts(&keys, lane).await;
        if lane == Lane::Immediate && matches!(read, Err(ReadError::Busy)) {
            // The pacer has no call for it now (a provider of a few calls
            // a second, its calls all taken): the fetch waits its turn on
            // the background lane, from this read to its end.
            lane = Lane::Background;
            read = ctx.reader.accounts(&keys, lane).await;
        }
        let reads = match read {
            Ok(reads) if reads.len() == keys.len() => reads,
            Ok(_) => {
                outcome = Fetched::Failed(ReadError::Failed(
                    "an answer of fewer accounts than asked".to_string(),
                ));
                break;
            }
            Err(e) => {
                outcome = Fetched::Failed(e);
                break;
            }
        };
        plan.read(&reads);
        // Not on chain below the slot a held pool wants it at: a node
        // behind the feed, no absence. Not handed; the reader behind the
        // requests asks for it again. The end of the last hole is taken
        // as it is now, past the read: a hole and its repair done while
        // the read was out raise what a pool misses too.
        let covered = ctx.store.coverage().read_from();
        let (stale, reads): (Vec<Read>, Vec<Read>) = reads
            .into_iter()
            .partition(|r| r.account.is_none() && r.slot < bound(&bounds, &r.key, covered));
        if !stale.is_empty() {
            add(&counts.stale, stale.len() as u64);
            // What only a walk named, wanted from no slot: settled or read
            // again once a pool misses it, at the slot that pool wants it
            // from ([`walked_again`]).
            walked.extend(
                (stale.iter())
                    .filter(|r| bound(&bounds, &r.key, covered) == u64::MAX)
                    .cloned(),
            );
            // What a pool woken for this request misses is asked for
            // once it is published, from the slot it is wanted from then.
            let again: Vec<ReadAsk> = (stale.iter())
                .map(|r| (r.key, bound(&bounds, &r.key, covered)))
                .filter(|(_, slot)| *slot != u64::MAX)
                .map(|(key, slot)| ReadAsk::new(key, slot))
                .collect();
            ctx.index.fetch_again(&again);
        }
        got.extend(reads.iter().filter(|r| r.account.is_some()).cloned());
        let mut gone = Vec::new();
        for read in reads.iter().filter(|r| r.account.is_none()) {
            nulls.push(read.key);
            if noted.contains(&read.key) {
                gone.push(read.key);
            }
        }
        if !gone.is_empty() {
            // A note whose pool is not on chain is forgotten, where
            // blocking is allowed; the work runs whoever waits for it.
            let dir = ctx.dir.clone();
            drop(ctx.threads.blocking(move || {
                for pool in &gone {
                    let _ = dir.forget(pool);
                }
            }));
        }
        let (first_hand, second_hand): (Vec<Read>, Vec<Read>) =
            reads.into_iter().partition(|r| pools.contains(&r.key));
        let mut asks: Vec<Post> = work.take().map(Post::Opened).into_iter().collect();
        absent.extend(first_hand);
        asks.push(Post::Read(std::mem::take(&mut absent)));
        if !second_hand.is_empty() {
            asks.push(Post::Read(second_hand));
        }
        if !land(&ctx, &timer, asks).await {
            outcome = Fetched::Unlanded;
            break;
        }
        // A coin's pool read this round that trades it against another
        // coin: that coin's pools are read next round with it.
        let across = bridges(&ctx, &coins, &reach[coins.len()..]);
        reach.extend(&across);
        unread.coins.extend(&across);
        let task = ctx.clone();
        let found = match across.is_empty() {
            true => Vec::new(),
            false => (ctx.threads)
                .blocking(move || {
                    (across.iter())
                        .map(|bridge| from_directory(&task, bridge, None))
                        .collect::<Vec<Noted>>()
                })
                .await
                .unwrap_or_default(),
        };
        let Some(named) = named_after(
            &ctx,
            &timer,
            &reach,
            &ask,
            &mut pools,
            &mut rest,
            &mut bounds,
            &mut plan,
            &mut walked,
        )
        .await
        else {
            outcome = Fetched::Unlanded;
            break;
        };
        work = named;
        // What a hand let go, read before the pool that wants it was
        // opened (one its module opens through an account its note
        // names, handed with it), is handed again, once, with no read:
        // all of it, where the search names one account a pool misses.
        let again: Vec<Read> = got
            .iter()
            .filter(|r| !known(&ctx.store, &r.key))
            .cloned()
            .collect();
        if !again.is_empty() {
            got.retain(|r| !again.iter().any(|a| a.key == r.key));
            let mut asks: Vec<Post> = work.take().map(Post::Opened).into_iter().collect();
            asks.push(Post::Read(again));
            if !land(&ctx, &timer, asks).await {
                outcome = Fetched::Unlanded;
                break;
            }
            let Some(named) = named_after(
                &ctx,
                &timer,
                &reach,
                &ask,
                &mut pools,
                &mut rest,
                &mut bounds,
                &mut plan,
                &mut walked,
            )
            .await
            else {
                outcome = Fetched::Unlanded;
                break;
            };
            work = named;
        }
        for read in found {
            read.into(&mut pools, &mut rest, &mut noted, &mut listed);
        }
        waited(&ctx, &noted, &mut rest, &mut bounds);
    }
    // A mint whose directory was read whole is listed again where every
    // pool it lists is now held or read not on chain, however the fetch
    // ended: its derived pools are the look's, not the mark's.
    for (coin, seen, listed) in &listed {
        let all = listed
            .iter()
            .all(|p| known(&ctx.store, p) || nulls.contains(p));
        if all && ctx.index.relist(coin, *seen) {
            add(&counts.relisted, 1);
        }
    }
    unread.read = outcome == Fetched::Done
        && (noted.iter()).all(|pool| plan.asked(pool) || known(&ctx.store, pool));
    outcome
}

/// **What the pools read name**, once a hand landed: a look again
/// (`pools`, and its work, returned), what the search finds missing and
/// what the pools listed miss, all of it at once (`rest`, with the slots
/// held pools want them at in `bounds`).
fn named_now(
    ctx: &Ctx,
    coins: &[Address],
    ask: &Asked,
    pools: &mut Vec<Address>,
    rest: &mut Vec<Address>,
    bounds: &mut Vec<Wanted>,
) -> Option<Work> {
    let mut look = Look::new();
    ctx.index.look(coins, &mut look);
    *pools = look.fetch().to_vec();
    rest.clear();
    let mut wanted = Vec::new();
    let answer = memory_wanted(ctx, ask, &mut wanted);
    let searched = to_read(ctx, &answer, &wanted);
    rest.extend(&searched);
    lacking(ctx, coins, true, rest, bounds);
    looked_at(&ctx.store, pools, bounds);
    searched_at(&ctx.store, &searched, bounds);
    look.work(&ctx.index)
}

/// **What the pools read name, once a hand landed, with what a walk named
/// settled**: [`named_now`], then each `null` of `walked` that a pool has
/// come to miss handed as its absence where it was read at the slot the
/// pool wants it from or past it ([`walked_again`]), landed, and what the
/// pools name then, until no such `null` is left to hand. A pool the hand
/// brought that is held and not opened yet names nothing of what it
/// misses: it is looked at again past the writer's next boundary
/// ([`stood_in`]). The work of the last look, returned; `None` where a hand
/// did not land.
#[allow(clippy::too_many_arguments)]
async fn named_after(
    ctx: &Ctx,
    timer: &Timer,
    coins: &[Address],
    ask: &Asked,
    pools: &mut Vec<Address>,
    rest: &mut Vec<Address>,
    bounds: &mut Vec<Wanted>,
    plan: &mut Plan,
    walked: &mut Vec<Read>,
) -> Option<Option<Work>> {
    let mut boundaries = 0;
    loop {
        let mut work = named_now(ctx, coins, ask, pools, rest, bounds);
        if boundaries < BOUNDARIES_MOST && stood_in(ctx, rest) {
            boundaries += 1;
            let mut asks: Vec<Post> = work.take().map(Post::Opened).into_iter().collect();
            asks.push(Post::Read(Vec::new()));
            if !land(ctx, timer, asks).await {
                return None;
            }
            continue;
        }
        let settled = walked_again(plan, walked, rest, bounds, &ctx.store);
        if settled.is_empty() {
            return Some(work);
        }
        let mut asks: Vec<Post> = work.take().map(Post::Opened).into_iter().collect();
        asks.push(Post::Read(settled));
        if !land(ctx, timer, asks).await {
            return None;
        }
    }
}

/// **What a walk named and a read answered `null` from no slot it was
/// wanted at, once a pool misses it**: each read of `walked` whose key
/// `rest` names now with a slot a pool wants it from. One read at that
/// slot or past it is the absence the pool's miss waits for, by the rule
/// any read of it is judged by: returned, to hand, and out of `rest`.
/// One read below it is asked again by the next round of `plan`. Without
/// it, the fetch asked such an array once, as a walk named it, and the
/// pool missing it next was answered `fetching`, one array settled a
/// request; and with the read again alone, a round each.
fn walked_again(
    plan: &mut Plan,
    walked: &mut Vec<Read>,
    rest: &mut Vec<Address>,
    bounds: &[Wanted],
    store: &Store,
) -> Vec<Read> {
    let covered = store.coverage().read_from();
    let mut settled = Vec::new();
    walked.retain(|read| {
        let from = bound(bounds, &read.key, covered);
        if !rest.contains(&read.key) || from == u64::MAX {
            return true;
        }
        if read.slot >= from {
            settled.push(read.clone());
        } else {
            plan.again(&read.key);
        }
        false
    });
    rest.retain(|key| !settled.iter().any(|r: &Read| r.key == *key));
    settled
}

/// **What a look asks is wanted from the head it saw** (`bounds`, where
/// no held pool wants it already): a pool a coin derives that the store
/// does not hold, an account a pool it opened from the store lacks. None
/// of it was wanted before, so a node behind that head answers `null` of
/// what was made since: no absence.
fn looked_at(store: &Store, pools: &[Address], bounds: &mut Vec<Wanted>) {
    let head = store.head();
    for key in pools {
        if !bounds.iter().any(|(k, ..)| k == key) {
            bounds.push((*key, head, false));
        }
    }
}

/// **What the search found missing is wanted from the head it saw**
/// (`bounds`), where no held pool wants it from a slot of its own: a far
/// array of a pool narrowed, or one a walk named past what its pool
/// lacks, is otherwise wanted from no slot ([`lacking`]), and its `null`
/// would never settle, read again at every ask. The store held nothing
/// of it at that head, so a node at the head or past it that answers
/// `null` says the chain has none: an absence, which ends the walk
/// there. One below it may be behind the making of it, and is asked of
/// the reader behind the requests at that head. What a pool misses is
/// left to its own slot ([`lacking`]): one woken for a request settles
/// no absence before the boundary that publishes it.
fn searched_at(store: &Store, keys: &[Address], bounds: &mut Vec<Wanted>) {
    let head = store.head();
    for key in keys {
        let own =
            (bounds.iter()).any(|&(k, slot, raised)| k == *key && (raised || slot != u64::MAX));
        if !own {
            bounds.push((*key, head, false));
        }
    }
}

/// The quote from what the router holds.
#[expect(
    clippy::result_large_err,
    reason = "the search's own answer, carried in place with no allocation"
)]
fn memory(ctx: &Ctx, asked: &Asked) -> Result<Answer, NoAnswer> {
    #[cfg(test)]
    if let Some(builds) = ctx.tasks.cold.builds.get() {
        return dad_search::route::quote(
            &*ctx.index,
            &**builds,
            &asked.ask,
            None,
            &mut dad_search::route::Scratch::new(),
        );
    }
    quote::from_memory_kept(ctx, asked)
}

/// **The most boundaries of the writer an answer waits for** where a pool
/// it needs is held and not opened yet ([`stood_in`]).
const BOUNDARIES_MOST: usize = 3;

/// **Whether `keys`, what a search found missing, names an account the
/// store holds**: no read brings it. The pool is asleep, or its state not
/// published yet, and the search met it while the writer was between a
/// write and its boundary: a pool asleep is opened by a reader only on
/// what a boundary left ([`dad_index`]'s `wake`), and is missing its own
/// account for that one request. The search asked the writer for it, and
/// the writer publishes it at its next boundary ([`boundary`]).
fn stood_in(ctx: &Ctx, keys: &[Address]) -> bool {
    (keys.iter()).any(|key| matches!(ctx.store.get(key), Got::Present(..)))
}

/// **Waits for a boundary of the writer**, no later than `until`: the
/// pools the searches before it asked for are published. Whether it came.
async fn boundary(ctx: &Ctx, timer: &Timer, until: Instant) -> bool {
    land_by(ctx, timer, vec![Post::Read(Vec::new())], until).await
}

/// **[`memory_wanted`], a pool held and not opened yet waited for**: where
/// the answer is `fetching` for an account the store holds ([`stood_in`]),
/// the search is made again past the writer's next boundary, at most
/// [`BOUNDARIES_MOST`] times and until `until`. Without it such a request
/// read again what the store held, or, its read just landed, was answered
/// `fetching` for it with its deadline far.
#[expect(
    clippy::result_large_err,
    reason = "the search's own answer, carried in place with no allocation"
)]
async fn memory_opened(
    ctx: &Ctx,
    asked: &Asked,
    wanted: &mut Vec<Address>,
    timer: &Timer,
    until: Instant,
) -> Result<Answer, NoAnswer> {
    let mut answer = memory_wanted(ctx, asked, wanted);
    for _ in 0..BOUNDARIES_MOST {
        let waits = matches!(answer, Err(NoAnswer::Fetching(_)))
            && stood_in(ctx, &to_read(ctx, &answer, wanted));
        if !waits || !boundary(ctx, timer, until).await {
            break;
        }
        answer = memory_wanted(ctx, asked, wanted);
    }
    answer
}

/// [`memory`], and into `wanted` every account its search found a pool
/// reads and the router does not hold
/// ([`Scratch::wanted`](dad_search::route::Scratch::wanted)): where the
/// answer is [`NoAnswer::Fetching`], the accounts to read, of which the
/// answer names the first eight.
#[expect(
    clippy::result_large_err,
    reason = "the search's own answer, carried in place with no allocation"
)]
fn memory_wanted(ctx: &Ctx, asked: &Asked, wanted: &mut Vec<Address>) -> Result<Answer, NoAnswer> {
    wanted.clear();
    #[cfg(test)]
    if let Some(builds) = ctx.tasks.cold.builds.get() {
        let mut scratch = dad_search::route::Scratch::new();
        let answer =
            dad_search::route::quote(&*ctx.index, &**builds, &asked.ask, None, &mut scratch);
        wanted.extend_from_slice(scratch.wanted());
        return answer;
    }
    quote::from_memory_wanted(ctx, asked, wanted)
}

/// What a search's `answer` asks to read: of [`NoAnswer::Fetching`], the
/// accounts it names, then the rest of `wanted`, once each; of a route
/// served, every account `wanted` names (a pool the search met that a
/// read could let price, refused `not_held`: a far array of a pool
/// narrowed, an account it misses), but one the reader behind the
/// requests is asked for and reads ([`asked::reads`]): it reads
/// it, and no answer waits for it.
fn to_read(ctx: &Ctx, answer: &Result<Answer, NoAnswer>, wanted: &[Address]) -> Vec<Address> {
    match answer {
        Err(NoAnswer::Fetching(f)) => {
            let mut keys: Vec<Address> = f.accounts.iter().copied().collect();
            for key in wanted {
                if !keys.contains(key) {
                    keys.push(*key);
                }
            }
            keys
        }
        Ok(_) if !wanted.is_empty() => (wanted.iter())
            .filter(|key| !asked::reads(ctx, key))
            .copied()
            .collect(),
        _ => Vec::new(),
    }
}

/// **A quote that may read what the router does not hold** (see the
/// [module](self)); a build's (`kind` [`quote::Kind::Build`]) waits for
/// the read where memory has a route.
#[expect(
    clippy::result_large_err,
    reason = "the search's own answer, carried in place with no allocation"
)]
pub(crate) async fn quote(
    ctx: &Arc<Ctx>,
    asked: &Asked,
    kind: quote::Kind,
) -> Result<Answer, NoAnswer> {
    let until = Instant::now() + Duration::from_millis(u64::from(ctx.settings.request.cold_ms));
    let answer = fetched(ctx, asked, kind, until).await;
    finish(ctx, asked, answer, until).await
}

/// The cold path's read, and not the freshness check after it. A quote
/// that drops a venue held out during this read searches again and then
/// [`finish`]es that answer on the same `until`.
#[expect(
    clippy::result_large_err,
    reason = "the search's own answer, carried in place with no allocation"
)]
pub(crate) async fn fetched(
    ctx: &Arc<Ctx>,
    asked: &Asked,
    kind: quote::Kind,
    until: Instant,
) -> Result<Answer, NoAnswer> {
    let waits = match kind {
        quote::Kind::Build => Waits::Build,
        quote::Kind::Quote | quote::Kind::Stream => Waits::Quote,
    };
    read(ctx, asked, waits, until).await
}

/// The freshness check and discovery on `answer`, inside `until`. A pool
/// behind the gate the search met is read or the quote is refused
/// ([`crate::profile::read_gated`]); under the light profile so is a pool
/// the feed does not follow, older than eight slots.
#[expect(
    clippy::result_large_err,
    reason = "the search's own answer, carried in place with no allocation"
)]
pub(crate) async fn finish(
    ctx: &Arc<Ctx>,
    asked: &Asked,
    answer: Result<Answer, NoAnswer>,
    until: Instant,
) -> Result<Answer, NoAnswer> {
    let answer = crate::profile::read_gated(ctx, asked, answer, until).await;
    let answer = crate::profile::reread(ctx, asked, answer, until).await;
    discover::after(ctx, asked, answer, until).await
}

/// **A build of a route it did not quote waits for its coins** (a
/// ticket, a quote sent back; `asked`, the pair the route trades): where
/// a coin of the pair was not looked for in full, the read of what its
/// coins miss is waited for as the quote a build of a pair waits for it,
/// within `request.cold_ms`, so that the route is then judged on what the
/// read brought. `Ok`: every coin was looked for in full, or the read
/// landed, or there was nothing to read; `fetching` where the wait stopped
/// before the read landed (past the deadline, every flight taken, the
/// read failed, the plan never ran), or where a coin is still not looked
/// for in full and memory names an account still to read.
#[expect(
    clippy::result_large_err,
    reason = "the search's own answer, carried in place with no allocation"
)]
pub(crate) async fn awaited(ctx: &Arc<Ctx>, asked: &Asked) -> Result<(), NoAnswer> {
    if looked_for(ctx, &asked.ask) {
        return Ok(());
    }
    let until = Instant::now() + Duration::from_millis(u64::from(ctx.settings.request.cold_ms));
    match read(ctx, asked, Waits::Route, until).await {
        Err(fetching @ NoAnswer::Fetching(_)) if !looked_for(ctx, &asked.ask) => Err(fetching),
        _ => Ok(()),
    }
}

/// **The quote from memory, else from what it read** within `until` (see
/// the [module](self)): no discovery. A route in memory is answered at
/// once where the request is a quote ([`Waits`]).
#[expect(
    clippy::result_large_err,
    reason = "the search's own answer, carried in place with no allocation"
)]
async fn read(
    ctx: &Arc<Ctx>,
    asked: &Asked,
    waits: Waits,
    until: Instant,
) -> Result<Answer, NoAnswer> {
    let ask = &asked.ask;
    let cold = &ctx.tasks.cold;
    let timer = ctx.threads.timer();
    let mut wanted = Vec::new();
    let mut answer = memory_opened(ctx, asked, &mut wanted, &timer, until).await;
    // Whether nothing is left to wait for.
    let done = |answer: &Result<Answer, NoAnswer>| match waits {
        Waits::Route => looked_for(ctx, ask),
        Waits::Quote | Waits::Build => !wants(ctx, ask, answer),
    };
    if done(&answer) {
        // A route served while a pool the search met, maybe a better one,
        // misses an account: read behind the answer, which waits for
        // nothing, so that the next ask prices that pool. Without it a
        // coin looked for in full is never read again, and the pool stays
        // refused while another route answers.
        if answer.is_ok() && waits != Waits::Route {
            let missing = to_read(ctx, &answer, &wanted);
            if let (false, Some(flights)) = (missing.is_empty(), cold.flights.get()) {
                add(&cold.counts.asked, 1);
                return behind(ctx, asked, coins(ctx, ask), flights, answer, missing);
            }
        }
        return answer;
    }
    let coins = coins(ctx, ask);
    // An ask between hubs looks for no coin's pools; what the search found
    // missing on a pool it holds is read all the same, as no feed brings an
    // account that does not move (a vault's share mint).
    if coins.is_empty() && to_read(ctx, &answer, &wanted).is_empty() {
        return answer;
    }
    add(&cold.counts.asked, 1);
    let Some(flights) = cold.flights.get().cloned() else {
        return unlanded(ctx, ask, waits, answer);
    };
    // A request takes a flight at most twice: once, and once more where it
    // waited for one that landed with something still to read.
    for _ in 0..2 {
        let missing = to_read(ctx, &answer, &wanted);
        if answer.is_ok() && waits == Waits::Quote {
            return behind(ctx, asked, coins, &flights, answer, missing);
        }
        // Derivation and the directory, read where blocking is allowed.
        let (task, mints, of) = (ctx.clone(), coins.clone(), *ask);
        let Some(first) = ctx
            .threads
            .blocking(move || plan(&task, mints, &of, missing))
            .await
        else {
            return unlanded(ctx, ask, waits, answer);
        };
        if first.is_empty() {
            // Nothing to read: memory's answer is all there is.
            add(&cold.counts.empty, 1);
            return answer;
        }
        match flights.take(&first.coins) {
            Taken::Full => {
                add(&cold.counts.busy, 1);
                return unlanded(ctx, ask, waits, answer);
            }
            Taken::Wait(mut landing) => {
                add(&cold.counts.waited, 1);
                if within(&mut landing, &timer, until).await.is_none() {
                    add(&cold.counts.late, 1);
                    return unlanded(ctx, ask, waits, memory(ctx, asked));
                }
                answer = memory_opened(ctx, asked, &mut wanted, &timer, until).await;
                if done(&answer) {
                    return answer;
                }
            }
            Taken::Lead(lead) => {
                let task = ctx.clone();
                let mut work: Pin<Box<dyn Future<Output = Fetched> + Send>> =
                    Box::pin(run(task, lead, first, *asked, Lane::Immediate));
                let w = within(&mut work, &timer, until).await;
                return match w {
                    Some(Fetched::Done) => {
                        add(&cold.counts.fetched, 1);
                        memory_opened(ctx, asked, &mut wanted, &timer, until).await
                    }
                    Some(_) => {
                        add(&cold.counts.failed, 1);
                        unlanded(ctx, ask, waits, memory(ctx, asked))
                    }
                    None => {
                        // Past the deadline: the fetch runs to its end.
                        add(&cold.counts.late, 1);
                        ctx.threads.task(async move {
                            let _ = work.await;
                        });
                        unlanded(ctx, ask, waits, memory(ctx, asked))
                    }
                };
            }
        }
    }
    // A second flight it waited for landed with something still to read.
    unlanded(ctx, ask, waits, answer)
}

/// **The mints a fetch behind an answer holds**, counted in
/// [`BEHIND_MOST`] until it is dropped.
struct Behind {
    ctx: Arc<Ctx>,
    mints: usize,
}

impl Behind {
    /// `mints` more held behind answers, where [`BEHIND_MOST`] allows.
    fn take(ctx: &Arc<Ctx>, mints: usize) -> Option<Behind> {
        let held = &ctx.tasks.cold.behind_held;
        if held.fetch_add(mints, Ordering::AcqRel) + mints > BEHIND_MOST {
            held.fetch_sub(mints, Ordering::AcqRel);
            return None;
        }
        Some(Behind {
            ctx: ctx.clone(),
            mints,
        })
    }
}

impl Drop for Behind {
    fn drop(&mut self) {
        self.ctx
            .tasks
            .cold
            .behind_held
            .fetch_sub(self.mints, Ordering::AcqRel);
    }
}

/// **A route in memory, answered at once** (see the [module](self)):
/// `answer` as memory says it, with nothing awaited: no read, no plan, no
/// word of the writer. What its coins miss is planned (derivation and
/// the directory, on blocking work) and read on a task of the background
/// workers, on the background lane, under the coins' flights, which are
/// taken before the plan: while one such fetch runs for a coin, a second
/// request for it starts none (`joined`). Counted `behind` once the plan
/// names something to read or hand over, `empty` where it names nothing.
/// Past [`BEHIND_MOST`] held behind answers, nothing is fetched (`busy`):
/// the next ask of the coin asks again. Check that limit before taking
/// flights so that a fetch which cannot start does not evict anyone.
#[expect(
    clippy::result_large_err,
    reason = "the search's own answer, carried in place with no allocation"
)]
fn behind(
    ctx: &Arc<Ctx>,
    asked: &Asked,
    coins: Vec<Address>,
    flights: &Arc<Flights>,
    answer: Result<Answer, NoAnswer>,
    missing: Vec<Address>,
) -> Result<Answer, NoAnswer> {
    let counts = &ctx.tasks.cold.counts;
    // An ask between hubs has no coin: the accounts it reads are its
    // flights, so that a second ask of them joins the first.
    let keys = if coins.is_empty() { &missing } else { &coins };
    let Some(held) = Behind::take(ctx, keys.len()) else {
        add(&counts.busy, 1);
        return answer;
    };
    let lead = match flights.take(keys) {
        // Another's fetch for a coin of the ask is under way.
        Taken::Wait(_) => {
            add(&counts.joined, 1);
            return answer;
        }
        Taken::Lead(lead) => lead,
        Taken::Full => {
            add(&counts.busy, 1);
            return answer;
        }
    };
    let (task, asked) = (ctx.clone(), *asked);
    ctx.threads.task(async move {
        let ctx = task;
        let _held = held;
        let (planner, of) = (ctx.clone(), asked.ask);
        let planned = ctx
            .threads
            .blocking(move || plan(&planner, coins, &of, missing))
            .await;
        let counts = &ctx.tasks.cold.counts;
        // Nothing to read or to hand over: the flight is given back as
        // the lead is dropped.
        match planned.filter(|first| !first.is_empty()) {
            Some(first) => {
                add(&counts.behind, 1);
                let _ = run(ctx.clone(), lead, first, asked, Lane::Background).await;
            }
            None => add(&counts.empty, 1),
        }
    });
    answer
}

#[cfg(test)]
pub(crate) mod tests;
