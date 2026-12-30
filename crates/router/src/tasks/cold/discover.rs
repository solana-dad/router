//! **A coin never seen**, on the cold path: what a quote tries for a mint
//! of the ask none of whose pools the router holds, once derivation and
//! the directory found nothing ([`dad_cold::discover`]).
//!
//! A quote the cold path answers "no route" (both mints looked for in
//! full) is looked at again for each of its mints that is not a hub, has
//! no pool in the index and is not known absent (a mint not on chain has
//! no pool: it is never asked for). For each:
//!
//! - **found empty lately** (ten minutes; a minute where a hole in the feed
//!   was repaired since, in which the chain may have made its pool): there is
//!   no route, and nothing is asked;
//! - **being discovered** by another request, or too many at once: the
//!   request is told the mint is being discovered (`cold_unresolved`,
//!   `discovering`);
//! - else it **discovers** the mint: the provider's lookup of its pools
//!   (where the provider offers one) and the build's sources, within the
//!   request's deadline, at most [`SCANNED_MOST`] pools of an answer. What
//!   they name is noted in the directory (waited for within the deadline)
//!   and read
//!   at once, as the cold path reads a pool the directory notes, and the
//!   quote is made again on it. Where they name nothing, a **scan** of
//!   each venue's program for the mint, where the provider scans and a
//!   venue gives one, runs **in the background**, two at a time for the
//!   router, each waited for a minute at most (the repository's JSON-RPC
//!   reader ends a scan at 30 s of its own); the request is told the mint
//!   is being discovered. With [`SCANNING_MOST`] discoveries already
//!   waiting for their scans, the discovery ends as a failure: the request
//!   is told the mint is being discovered and nothing is remembered. What the scans find is noted and handed to the
//!   writer as reads, so that the index lists the pools; a scan that
//!   failed or was not answered in time takes nothing from what the
//!   others found.
//!
//! A discovery that found nothing and failed nowhere is remembered ten
//! minutes; one that failed is remembered by no one, and the request is
//! told the mint is being discovered, never that there is no route. What
//! this build and its provider can try for a mint is [`Means`]: what a
//! refusal says it tried ([`Router::discovery_means`]).

use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use dad_cold::discover::{
    self, Begun, Discoveries, Means, Permits, Round, Ticket, Verdict, REMEMBERED, SCANS, SCAN_WAIT,
};
use dad_cold::flight::Taken;
use dad_cold::PoolNote;
use dad_ingest::Ask as Post;
use dad_metrics::Report;
use dad_search::market::Market;
use dad_search::route::{Answer, Fetching, NoAnswer, CORE_HUBS};
use dad_source::{Lane, Read};
use dad_store::Got;
use dad_venue::{Account, Accounts, Address, Candidate, Held, Role, Walk};

use super::{add, coins, known, memory, run, within, Fetched, First};
use crate::ctx::Ctx;
use crate::quote::Asked;
use crate::Router;

/// **The most discoveries that wait for their scans at once**: past them
/// a mint is told it is being discovered, and none begins for it.
pub const SCANNING_MOST: usize = 256;

/// **The most accounts one scan's answer is read for**, and the most pools
/// one lookup or source answer is kept for: a coin has a handful; an
/// answer that names more is cut, counted.
pub const SCANNED_MOST: usize = 1_024;

/// **The pools at the venues' fee tiers kept for a chosen coin, at most**
/// ([`tiers`]): the deepest of them. A pair has a pool at most tiers,
/// nearly all of them empty or dust, and each kept is followed with the
/// arrays its price walks, ten kilobytes each.
pub const TIER_POOLS: usize = 4;

/// The part of the deepest pool's holding below which one is dust.
const TIER_DUST: u64 = 100;

/// The most accounts one read of a scan's answer asks, or of [`tiers`].
pub(super) const READ_CHUNK: usize = 100;

/// What the discoveries did, counted.
#[derive(Default)]
struct Counts {
    /// Mints of an ask with no pool in the index, once "no route".
    unseen: AtomicU64,
    /// Lookups asked, and those that failed.
    lookups: AtomicU64,
    lookups_failed: AtomicU64,
    /// Scans run, and those that failed or were not answered in time.
    scans: AtomicU64,
    scans_failed: AtomicU64,
    /// Accounts a scan named past [`SCANNED_MOST`], not read.
    scans_cut: AtomicU64,
    /// Pools found and noted.
    noted: AtomicU64,
    /// Mints with nothing to try: no lookup, no source, no scan.
    nothing_to_try: AtomicU64,
    /// Mints of an ask not discovered: known not on chain.
    absent: AtomicU64,
    /// Discoveries that would scan and found no place among those waiting.
    scans_full: AtomicU64,
    /// Pools a lookup or a source named past [`SCANNED_MOST`], not kept.
    answers_cut: AtomicU64,
}

/// **The cold path's discoveries**: one a mint, the scans' turns.
pub(crate) struct Discovery {
    made: OnceLock<Arc<Discoveries>>,
    /// The scans' turns, the census's with the discoveries'.
    pub(super) permits: Arc<Permits>,
    /// Discoveries waiting for their scans.
    scanning: Arc<AtomicUsize>,
    counts: Counts,
    /// A test's own times: how long a mint found empty is remembered, and
    /// how long a scan is waited for.
    #[cfg(test)]
    pub times: OnceLock<(Duration, Duration)>,
}

impl Discovery {
    pub fn new() -> Discovery {
        Discovery {
            made: OnceLock::new(),
            permits: Permits::new(SCANS),
            scanning: Arc::new(AtomicUsize::new(0)),
            counts: Counts::default(),
            #[cfg(test)]
            times: OnceLock::new(),
        }
    }

    /// The discoveries, counted in their part of the ledger.
    pub fn make(&self, made: Arc<Discoveries>) {
        let _ = self.made.set(made);
    }

    pub fn discoveries(&self) -> Option<&Arc<Discoveries>> {
        self.made.get()
    }

    fn remembered(&self) -> Duration {
        #[cfg(test)]
        if let Some((remembered, _)) = self.times.get() {
            return *remembered;
        }
        REMEMBERED
    }

    pub(super) fn scan_wait(&self) -> Duration {
        #[cfg(test)]
        if let Some((_, wait)) = self.times.get() {
            return *wait;
        }
        SCAN_WAIT
    }

    /// Its metrics.
    pub fn report(&self, out: &mut dyn Report) {
        let c = &self.counts;
        let n = |a: &AtomicU64| a.load(Ordering::Relaxed);
        if let Some(d) = self.discoveries() {
            let s = d.stats();
            for (verdict, value) in [
                ("found", s.found),
                ("empty", s.ended_empty),
                ("failed", s.failed),
            ] {
                out.counter(
                    "cold_discoveries_total",
                    "Discoveries of a coin never seen, by how each ended.",
                    &[("verdict", verdict)],
                    value,
                );
            }
            for (answer, value) in [
                ("discovering", s.joined),
                ("remembered", s.remembered),
                ("full", s.full),
            ] {
                out.counter(
                    "cold_discovery_asks_total",
                    "Requests for a mint already being discovered, found empty lately, or with every place running.",
                    &[("answer", answer)],
                    value,
                );
            }
            out.gauge(
                "cold_discovered_mints",
                "Mints being discovered, and found empty and remembered.",
                &[],
                i64::try_from(s.running + s.empty).unwrap_or(i64::MAX),
            );
            out.counter(
                "cold_discovered_evicted_total",
                "Mints found empty let go before their time, for room.",
                &[],
                s.evicted,
            );
        }
        out.counter(
            "cold_unseen_total",
            "Mints of a quote with no pool in the index, once the quote had no route.",
            &[],
            n(&c.unseen),
        );
        for (what, asked, failed) in [
            ("lookup", &c.lookups, &c.lookups_failed),
            ("scan", &c.scans, &c.scans_failed),
        ] {
            out.counter(
                "cold_discovery_calls_total",
                "Lookups and scans a discovery asked, by whether each answered.",
                &[("call", what), ("answered", "yes")],
                n(asked).saturating_sub(n(failed)),
            );
            out.counter(
                "cold_discovery_calls_total",
                "Lookups and scans a discovery asked, by whether each answered.",
                &[("call", what), ("answered", "no")],
                n(failed),
            );
        }
        out.counter(
            "cold_scans_cut_total",
            "Accounts a scan named past the most one is read for.",
            &[],
            n(&c.scans_cut),
        );
        out.counter(
            "cold_discovered_pools_total",
            "Pools a discovery found and noted.",
            &[],
            n(&c.noted),
        );
        out.counter(
            "cold_unseen_absent_total",
            "Mints of a quote with no route not discovered: known not on chain.",
            &[],
            n(&c.absent),
        );
        out.counter(
            "cold_scans_full_total",
            "Discoveries that would scan and found no place among those waiting: ended as failed, nothing remembered.",
            &[],
            n(&c.scans_full),
        );
        out.counter(
            "cold_answers_cut_total",
            "Pools a lookup or a source of the build named past the most one answer is kept for.",
            &[],
            n(&c.answers_cut),
        );
        out.counter(
            "cold_nothing_to_try_total",
            "Mints never seen for which this build and its provider have nothing to ask.",
            &[],
            n(&c.nothing_to_try),
        );
    }
}

impl Router {
    /// **What this router can try for `mint` if it never saw it**: the
    /// venues that derive its pools, the directory, the provider's lookup,
    /// the build's sources, the scans. Its sentence is what a refusal says
    /// it tried ([`Means`]'s `Display`).
    pub fn discovery_means(&self, mint: &Address) -> Means {
        means(&self.ctx, mint)
    }
}

fn means(ctx: &Ctx, mint: &Address) -> Means {
    let abilities = ctx.reader.abilities();
    discover::means(
        &ctx.registry,
        mint,
        abilities.market_lookup,
        ctx.extras.cold.len(),
        abilities.program_scan,
    )
}

/// Whether the index holds no pool of `mint`, and the mint is not known
/// absent: a mint not on chain has no pool to find, and is not asked for.
fn unseen(ctx: &Ctx, mint: &Address) -> bool {
    let absent = match ctx.store.get(mint) {
        Got::Absent(slot) => !ctx.store.unverified(slot),
        Got::Present(..) | Got::NotHeld => false,
    } || super::kept(ctx, mint).is_some();
    if absent {
        add(&ctx.tasks.cold.discovery.counts.absent, 1);
        return false;
    }
    ctx.index
        .mint(mint)
        .is_none_or(|id| ctx.index.degree(id) == 0)
}

/// How one mint's discovery answered the request.
enum Ended {
    /// Pools were found and read: the quote is made again.
    Found,
    /// Pools were found, and their read runs past the deadline.
    Reading,
    /// It runs, behind or elsewhere, or it failed: the mint is being
    /// discovered.
    Discovering,
    /// Nothing to find: there is no route.
    Empty,
}

/// **The quote, once the cold path answered it**: where it has no route
/// and a mint of the ask was never seen, that mint is discovered (see the
/// [module](self)).
#[expect(
    clippy::result_large_err,
    reason = "the search's own answer, carried in place with no allocation"
)]
pub(super) async fn after(
    ctx: &Arc<Ctx>,
    asked: &Asked,
    answer: Result<Answer, NoAnswer>,
    until: Instant,
) -> Result<Answer, NoAnswer> {
    if !matches!(answer, Err(NoAnswer::NoRoute)) {
        return answer;
    }
    let unseen: Vec<Address> = coins(ctx, &asked.ask)
        .into_iter()
        .filter(|coin| unseen(ctx, coin))
        .collect();
    if unseen.is_empty() {
        return answer;
    }
    let discovery = &ctx.tasks.cold.discovery;
    add(&discovery.counts.unseen, unseen.len() as u64);
    let mut discovering = false;
    let mut found = false;
    for coin in unseen {
        match one(ctx, coin, asked, until).await {
            Ended::Found => found = true,
            Ended::Reading | Ended::Discovering => discovering = true,
            Ended::Empty => {}
        }
    }
    let answer = if found { memory(ctx, asked) } else { answer };
    match answer {
        Err(NoAnswer::NoRoute) if discovering => Err(NoAnswer::Fetching(Fetching {
            discovering: true,
            ..Fetching::default()
        })),
        answer => answer,
    }
}

/// **A chosen coin of the light profile looked up**, whatever already
/// routes it: the provider's lookup and the build's sources, and the
/// pools they find read, within `until` and then to their end. A request
/// looks a coin up only where nothing routes it and the index holds no
/// pool of it, so a coin with a pool derived from its mint (a launch
/// curve, a pool at its canonical address) was routed on that pool alone,
/// and its main pools, which only a lookup names, were never found.
/// Its pools at the venues' fee tiers ([`tiers`]) are read first: a lookup
/// may name none of a concentrated venue. Each of the two reads is waited
/// for `wait` at most. Whether both were answered, with pools or with none.
pub(crate) async fn chosen(ctx: &Arc<Ctx>, coin: Address, asked: &Asked, wait: Duration) -> bool {
    let core = ctx.settings.route.hubs.iter().take(CORE_HUBS);
    let hubs = core.filter(|hub| **hub != coin).copied().collect();
    let at_tiers = tiers(ctx, coin, hubs, TIER_POOLS, usize::MAX).await;
    if let Some(notes) = at_tiers.as_ref().filter(|notes| !notes.is_empty()) {
        note(ctx, notes.clone()).await;
        read_found(ctx, coin, notes, asked, Instant::now() + wait).await;
    }
    let looked = one(ctx, coin, asked, Instant::now() + wait).await;
    at_tiers.is_some() && !matches!(looked, Ended::Discovering)
}

/// **The pools of `coin` with `hubs` at the venues' fee tiers**
/// ([`Venue::tiers`](dad_venue::Venue::tiers)): of the dozens of addresses
/// a pair has, those on chain, and of them those whose vaults
/// hold the most of the coin, `most` at most, none that holds less than one
/// part in [`TIER_DUST`] of what the deepest does. Of them, only those
/// whose quotes read `reads` accounts at most. `None` where a read failed.
pub(crate) async fn tiers(
    ctx: &Arc<Ctx>,
    coin: Address,
    hubs: Vec<Address>,
    most: usize,
    reads: usize,
) -> Option<Vec<PoolNote>> {
    let mut mints = hubs.clone();
    mints.push(coin);
    let task = ctx.clone();
    let named: Vec<Address> = (ctx.threads)
        .blocking(move || {
            (hubs.iter())
                .flat_map(|hub| {
                    let venues = task.registry.venues().iter();
                    venues.flat_map(|venue| venue.tiers(&coin, hub))
                })
                .map(|candidate| candidate.pool)
                .collect()
        })
        .await?;
    // Each on chain, with its vault of the coin.
    let mut found: Vec<(PoolNote, Address, Account)> = Vec::new();
    for read in read_all(ctx, &named).await? {
        let Some(account) = read.account else {
            continue;
        };
        let named = (ctx.registry.venues().iter())
            .filter(|venue| venue.info().owns_pools(&account.owner))
            .find_map(|venue| Some((venue, venue.names(Role::Pool, &account.data)?)));
        let Some((venue, names)) = named else {
            continue;
        };
        let side = names.mints.iter().position(|mint| *mint == coin);
        if let Some(vault) = side.and_then(|side| names.vaults[side]) {
            let vaults = names.vaults.into_iter().flatten();
            let note = PoolNote::new(read.key, venue.info().id, names.mints, vaults, read.slot);
            found.push((note, vault, account));
        }
    }
    if found.is_empty() {
        return Some(Vec::new());
    }
    // The vaults, then the pairs' mints, which a pool is opened with.
    let mut asked: Vec<Address> = found.iter().map(|(_, vault, _)| *vault).collect();
    asked.append(&mut mints);
    let mut vaults = read_all(ctx, &asked).await?;
    let mints = vaults.split_off(found.len());
    let mut held: Vec<(u64, PoolNote, Account)> = (vaults.into_iter())
        .zip(found)
        .filter_map(|(read, (note, _, pool))| {
            let account = read.account?;
            let holds = dad_token::account::decode(&account.data, &account.owner)?.amount;
            (holds > 0).then_some((holds, note, pool))
        })
        .collect();
    held.sort_by_key(|(holds, ..)| std::cmp::Reverse(*holds));
    let least = held.first().map_or(0, |(most, ..)| most / TIER_DUST);
    let kept = (held.into_iter())
        .filter(|(holds, ..)| *holds >= least)
        .filter(|(_, note, pool)| {
            reads == usize::MAX || reads_of(ctx, note, pool, &mints).is_some_and(|n| n <= reads)
        })
        .map(|(_, note, _)| note);
    Some(kept.take(most).collect())
}

/// How many accounts the quotes of the pool of `note` read, both ways, as
/// its own account and its `mints` alone tell; `None` where it does not
/// open on them.
fn reads_of(ctx: &Ctx, note: &PoolNote, pool: &Account, mints: &[Read]) -> Option<usize> {
    struct Own<'a>(&'a PoolNote, &'a Account, &'a [Read]);
    impl Accounts for Own<'_> {
        fn get(&self, key: &Address) -> Held {
            let mint = || {
                self.2
                    .iter()
                    .find(|read| read.key == *key)?
                    .account
                    .as_ref()
            };
            let held = (*key == self.0.pool).then_some(self.1).or_else(mint);
            held.map_or(Held::NotHeld, |account| Held::Present(account.clone()))
        }
    }
    let own = Own(note, pool, mints);
    let venue = ctx.registry.by_id(note.venue)?;
    let pool = venue.open(&Candidate::account(note.pool), &own).ok()?;
    let mut all: Vec<Address> = (note.mints.iter())
        .flat_map(|mint| pool.reads(mint, Walk::WIDEST, &own))
        .collect();
    all.sort_unstable();
    all.dedup();
    Some(all.len())
}

/// `keys` read behind the requests, in their order, [`READ_CHUNK`] a call;
/// `None` where a call failed.
async fn read_all(ctx: &Arc<Ctx>, keys: &[Address]) -> Option<Vec<Read>> {
    let mut all = Vec::with_capacity(keys.len());
    for chunk in keys.chunks(READ_CHUNK) {
        let reads = ctx.reader.accounts(chunk, Lane::Background).await.ok()?;
        if reads.len() != chunk.len() {
            return None;
        }
        all.extend(reads);
    }
    Some(all)
}

/// **Discovers `coin`** for a request whose deadline is `until`.
async fn one(ctx: &Arc<Ctx>, coin: Address, asked: &Asked, until: Instant) -> Ended {
    let discovery = &ctx.tasks.cold.discovery;
    let means = means(ctx, &coin);
    if !means.asks() {
        add(&discovery.counts.nothing_to_try, 1);
        return Ended::Empty;
    }
    let Some(discoveries) = discovery.discoveries() else {
        return Ended::Empty;
    };
    let repaired = ctx.store.coverage().reread_done_to;
    let ticket = match discoveries.begin(coin, Instant::now(), repaired) {
        Begun::Lead(ticket) => ticket,
        Begun::Empty => return Ended::Empty,
        Begun::Running | Begun::Full => return Ended::Discovering,
    };
    let timer = ctx.threads.timer();
    let mut round = Round::new();
    // The provider's lookup, then the build's sources, within the deadline.
    if means.lookup {
        add(&discovery.counts.lookups, 1);
        let mut asked = ctx.reader.pools_of(&coin);
        match within(&mut asked, &timer, until).await {
            Some(Ok(Some(notes))) => round.found(of_mint(ctx, &coin, notes)),
            // Not offered after all: nothing was asked.
            Some(Ok(None)) => {}
            _ => {
                add(&discovery.counts.lookups_failed, 1);
                round.failed();
            }
        }
    }
    for source in &ctx.extras.cold {
        let mut asked = source.pools_of(&coin);
        match within(&mut asked, &timer, until).await {
            Some(Ok(notes)) => round.found(of_mint(ctx, &coin, notes)),
            _ => round.failed(),
        }
    }
    if round.verdict() == Verdict::Found {
        let notes: Vec<PoolNote> = round.notes().cloned().collect();
        // Noted where blocking is allowed, waited for within the deadline;
        // past it the note is written all the same.
        let mut noting = Box::pin(note(ctx, notes.clone()));
        let _ = within(&mut noting, &timer, until).await;
        ticket.end(&round, Instant::now());
        return if read_found(ctx, coin, &notes, asked, until).await {
            Ended::Found
        } else {
            Ended::Reading
        };
    }
    if means.scans() && discovery.scanning.load(Ordering::Relaxed) < SCANNING_MOST {
        discovery.scanning.fetch_add(1, Ordering::Relaxed);
        let task = ctx.clone();
        ctx.threads.task(async move {
            scans(&task, ticket, round).await;
            task.tasks
                .cold
                .discovery
                .scanning
                .fetch_sub(1, Ordering::Relaxed);
        });
        return Ended::Discovering;
    }
    if means.scans() {
        // Scans that would run, and no room for them: no answer, and
        // nothing remembered, so that a later request discovers the mint.
        add(&discovery.counts.scans_full, 1);
        round.failed();
    }
    match ticket.end(&round, Instant::now() + discovery.remembered()) {
        Verdict::Empty => Ended::Empty,
        Verdict::Found | Verdict::Failed => Ended::Discovering,
    }
}

/// The notes of `notes` that are of `coin` and of a venue of the build:
/// what a provider or a source says of another mint, or of a venue this
/// build has no module of, is no pool of the coin here.
fn of_mint(ctx: &Ctx, coin: &Address, notes: Vec<PoolNote>) -> Vec<PoolNote> {
    let mut kept: Vec<PoolNote> = notes
        .into_iter()
        .filter(|n| n.mints.contains(coin) && ctx.registry.by_id(n.venue).is_some())
        .collect();
    if kept.len() > SCANNED_MOST {
        add(
            &ctx.tasks.cold.discovery.counts.answers_cut,
            (kept.len() - SCANNED_MOST) as u64,
        );
        kept.truncate(SCANNED_MOST);
    }
    kept
}

/// Notes `notes` in the directory, on the blocking threads.
pub(super) async fn note(ctx: &Arc<Ctx>, notes: Vec<PoolNote>) {
    add(&ctx.tasks.cold.discovery.counts.noted, notes.len() as u64);
    let dir = ctx.dir.clone();
    let _ = ctx
        .threads
        .blocking(move || {
            for n in &notes {
                let _ = dir.note(n);
            }
        })
        .await;
}

/// **Reads the pools a lookup found**, as the cold path reads the pools
/// the directory notes: the pools and the accounts their notes name, in
/// rounds, within the request's deadline. Whether the read ended.
pub(crate) async fn read_found(
    ctx: &Arc<Ctx>,
    coin: Address,
    notes: &[PoolNote],
    asked: &Asked,
    until: Instant,
) -> bool {
    let store = &*ctx.store;
    let mut keys = Vec::new();
    dad_cold::fetch::noted(notes, |k| known(store, k), &mut keys);
    let noted: Vec<Address> = notes
        .iter()
        .map(|n| n.pool)
        .filter(|p| !known(store, p))
        .collect();
    let (pools, rest): (Vec<Address>, Vec<Address>) =
        keys.into_iter().partition(|k| noted.contains(k));
    let first = First {
        coins: vec![coin],
        bridged: Vec::new(),
        work: None,
        pools,
        rest,
        bounds: Vec::new(),
        absent: Vec::new(),
        noted,
        listed: Vec::new(),
    };
    let Some(flights) = ctx.tasks.cold.flights.get().cloned() else {
        return false;
    };
    let lead = match flights.take(&[coin]) {
        Taken::Lead(lead) => lead,
        Taken::Wait(_) | Taken::Full => return false,
    };
    let timer = ctx.threads.timer();
    let mut work = Box::pin(run(ctx.clone(), lead, first, *asked, Lane::Immediate));
    match within(&mut work, &timer, until).await {
        Some(Fetched::Done) => true,
        Some(_) => false,
        None => {
            // Past the deadline: the read runs to its end.
            ctx.threads.task(async move {
                let _ = work.await;
            });
            false
        }
    }
}

/// **The scans of one discovery**, in the background: each venue's scan
/// for the mint, waiting for its turn, then its answer read; what each
/// found kept whatever the others did; the pools found noted and handed to
/// the writer; the discovery ended with the round.
async fn scans(ctx: &Arc<Ctx>, ticket: Ticket, mut round: Round) {
    let discovery = &ctx.tasks.cold.discovery;
    let coin = ticket.mint();
    let timer = ctx.threads.timer();
    let mut reads: Vec<Read> = Vec::new();
    for (venue, filter) in discover::filters(&ctx.registry, &coin) {
        let permit = discovery.permits.take().await;
        if ctx.stop.is_stopped() {
            return;
        }
        add(&discovery.counts.scans, 1);
        let wait = Instant::now() + discovery.scan_wait();
        let mut scanned = ctx.reader.scan(&filter);
        let mut named = match within(&mut scanned, &timer, wait).await {
            Some(Ok(named)) => named,
            _ => {
                add(&discovery.counts.scans_failed, 1);
                round.failed();
                continue;
            }
        };
        drop(scanned);
        if named.len() > SCANNED_MOST {
            add(
                &discovery.counts.scans_cut,
                (named.len() - SCANNED_MOST) as u64,
            );
            named.truncate(SCANNED_MOST);
        }
        let mut found = Vec::new();
        let mut failed = false;
        for chunk in named.chunks(READ_CHUNK) {
            let mut read = ctx.reader.accounts(chunk, Lane::Background);
            match within(&mut read, &timer, wait).await {
                Some(Ok(answer)) if answer.len() == chunk.len() => {
                    let notes = discover::scanned(&ctx.registry, venue, &filter, &coin, &answer);
                    for n in &notes {
                        if let Some(r) = answer.iter().find(|r| r.key == n.pool) {
                            reads.push(r.clone());
                        }
                    }
                    found.extend(notes);
                }
                _ => failed = true,
            }
        }
        drop(permit);
        if failed {
            add(&discovery.counts.scans_failed, 1);
            round.failed();
        }
        // What the scan found is kept, whether or not part of its answer
        // read.
        round.found(found);
    }
    let notes: Vec<PoolNote> = round.notes().cloned().collect();
    if !notes.is_empty() {
        note(ctx, notes).await;
        // The pools' accounts, as read: the index lists each between its
        // mints, and a request reads what it misses.
        ctx.poster.post(Post::Read(reads));
    }
    ticket.end(&round, Instant::now() + discovery.remembered());
}

#[cfg(test)]
mod tests;
