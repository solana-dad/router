//! **A coin never seen** (`cold.discovered`): what the router tries for
//! a mint none of whose pools it holds, derives or notes, and what it
//! remembers of what it found.
//!
//! In order, each where this build and its provider allow it
//! ([`Means`]):
//!
//! 1. the pools the mint derives, read in one round (the cold path's own);
//! 2. the directory's notes of the mint (the cold path's own);
//! 3. the provider's lookup of a mint's pools (`market_lookup`), and the
//!    build's [`ColdSource`](crate::ColdSource)s, asked within the
//!    request's deadline;
//! 4. a scan of each venue's program by the bytes its pools carry the
//!    mint at ([`filters`], from `Venue::scan`), where the provider scans
//!    (`program_scan`): in the background, [`SCANS`] at a time, each with
//!    a long wait of its own ([`SCAN_WAIT`]); the request is told the mint
//!    is being discovered meanwhile.
//!
//! What every source of one discovery answered is one [`Round`]: a source
//! that failed or did not answer in time is counted and **takes nothing
//! from what the others found**. A round that found pools leaves nothing
//! here: they are noted, and the coin is no longer one never seen. A round
//! that found nothing and failed nowhere is **remembered empty** for
//! [`REMEMBERED`] (ten minutes): a request for the mint in that time is
//! told there is no route, and nothing is asked again. A round that found
//! nothing because a source failed is remembered by no one: a failure is
//! not an answer.
//!
//! **A hole in the feed ends that memory early.** The chain may have made a
//! pool of the mint in it, which no repair brings: a repair reads again what
//! the router holds. Once a repair is done that was not when the discovery
//! began, the mint is discovered again at the next request, but not within
//! [`AGAIN`] (a minute) of the last: holes that follow one another ask no
//! more of the provider than that.
//!
//! One discovery at a time a mint ([`Discoveries::begin`]): a second
//! request while one runs is told the mint is being discovered. What is
//! held is bounded, a fixed part of the ledger of bytes ([`PART`]): an
//! entry remembered empty is let go for room, the one whose ten minutes
//! end first; a discovery running is never let go, and past [`MOST`]
//! running a new one is not begun ([`Begun::Full`]), a refusal of this
//! part in the ledger.
//!
//! Without any request, a coin's first trade writes its pool's account,
//! which the feed brings: nothing here is needed for that.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::task::{Context, Poll, Waker};
use std::time::{Duration, Instant};

use dad_budget::{Bound, Ledger, PartId, PartSpec, Tier};
use dad_source::{PoolNote, Read, ScanFilter};
use dad_venue::info::VenueId;
use dad_venue::{Address, Registry, Role};

/// **How long a mint discovered empty is remembered**: ten minutes.
pub const REMEMBERED: Duration = Duration::from_secs(600);

/// **How long it is remembered whatever the feed lost**: a minute. Past it,
/// one found empty before a hole was repaired is discovered again.
pub const AGAIN: Duration = Duration::from_secs(60);

/// **The most scans that run at once**, for the whole router.
pub const SCANS: usize = 2;

/// **How long one scan is waited for**: a scan of a program of millions
/// of accounts has taken twenty seconds on a provider that serves it.
pub const SCAN_WAIT: Duration = Duration::from_secs(60);

/// **The most mints held**, running or remembered empty.
pub const MOST: usize = 16_384;

/// What a mint held is counted at: its address, its state, its place in
/// the order of endings, as two maps hold them.
pub const ENTRY_BYTES: u64 = 64;

/// **The part the mints discovered are**: fixed, at [`MOST`] of them.
pub const PART: PartSpec = PartSpec {
    name: "cold.discovered",
    tier: Tier::Fixed,
    bound: Bound::Bytes(MOST as u64 * ENTRY_BYTES),
};

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// **What this build and its provider can try for a coin never seen**:
/// what a refusal of one says it tried.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Means {
    /// The venues of the build whose pools of the mint are derived.
    pub derived: u32,
    /// Whether a directory of notes is read.
    pub directory: bool,
    /// Whether the provider offers a mint's pools in one call.
    pub lookup: bool,
    /// The build's own sources.
    pub sources: u32,
    /// The scans the venues of the build give for the mint.
    pub scans: u32,
    /// Whether the provider scans a program's accounts.
    pub scan_offered: bool,
}

impl Means {
    /// Whether a scan runs: the provider scans, and a venue gives one.
    pub fn scans(&self) -> bool {
        self.scan_offered && self.scans > 0
    }

    /// Whether anything is asked beyond derivation and the directory.
    pub fn asks(&self) -> bool {
        self.lookup || self.sources > 0 || self.scans()
    }
}

impl fmt::Display for Means {
    /// One sentence: each mean, and whether this build and provider have
    /// it.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "derived on {} venues; directory {}; provider lookup {}; {} sources of the build; ",
            self.derived,
            if self.directory { "read" } else { "none" },
            if self.lookup { "asked" } else { "not offered" },
            self.sources,
        )?;
        match (self.scans, self.scan_offered) {
            (0, _) => write!(f, "no venue scans for it"),
            (n, true) => write!(f, "{n} scans"),
            (n, false) => write!(f, "{n} scans the provider does not run"),
        }
    }
}

/// **The scans that find the pools of `mint`**, as a provider's scan asks
/// for them: each venue's ([`dad_venue::Venue::scan`]), in the order of
/// the registry, with the venue it is of.
pub fn filters(registry: &Registry, mint: &Address) -> Vec<(VenueId, ScanFilter)> {
    let mut out = Vec::new();
    for venue in registry.venues() {
        for scan in venue.scan(mint) {
            let filter = ScanFilter {
                program: scan.program,
                data_len: scan.len,
                at: vec![(scan.at.0, scan.at.1.to_vec())],
            };
            if !out.iter().any(|(_, f)| *f == filter) {
                out.push((venue.info().id, filter));
            }
        }
    }
    out
}

/// **The scans that list every pool of a venue that asks for a census**
/// ([`dad_venue::Venue::census`]): one for each of its
/// [`Watch`](dad_venue::Watch)es of [`Role::Pool`], by its owner, its first
/// bytes and its length, in the order of the registry, with the venue it
/// is of. A watch with neither first bytes nor a length would name every
/// account of its program: it gives none.
pub fn census(registry: &Registry) -> Vec<(VenueId, ScanFilter)> {
    let mut out = Vec::new();
    for venue in registry.venues() {
        if !venue.census() {
            continue;
        }
        for watch in venue.info().watch {
            if watch.role != Role::Pool || (watch.prefix.is_empty() && watch.len.is_none()) {
                continue;
            }
            let filter = ScanFilter {
                program: watch.owner,
                data_len: watch.len.and_then(|len| u32::try_from(len).ok()),
                at: if watch.prefix.is_empty() {
                    Vec::new()
                } else {
                    vec![(0, watch.prefix.to_vec())]
                },
            };
            if !out.iter().any(|(_, f)| *f == filter) {
                out.push((venue.info().id, filter));
            }
        }
    }
    out
}

/// What this build can try for `mint` with what the provider offers:
/// `lookup` and `scan_offered` are its abilities, `sources` the build's.
pub fn means(
    registry: &Registry,
    mint: &Address,
    lookup: bool,
    sources: usize,
    scan_offered: bool,
) -> Means {
    let derived = registry
        .venues()
        .iter()
        .filter(|v| !v.derive(mint).is_empty())
        .count();
    Means {
        derived: u32::try_from(derived).unwrap_or(u32::MAX),
        directory: true,
        lookup,
        sources: u32::try_from(sources).unwrap_or(u32::MAX),
        scans: u32::try_from(filters(registry, mint).len()).unwrap_or(u32::MAX),
        scan_offered,
    }
}

/// **The notes of the pools a scan for `mint` found**, from the accounts
/// it named, read: each account the scan's own filter takes, whose venue
/// says it is a pool and names its pair, of which `mint` is one. What the
/// provider answered beyond that (an account of another owner, of other
/// bytes, a pool of other mints) is not a pool of the mint, whatever it
/// said.
pub fn scanned(
    registry: &Registry,
    venue: VenueId,
    filter: &ScanFilter,
    mint: &Address,
    reads: &[Read],
) -> Vec<PoolNote> {
    noted(registry, venue, filter, Some(mint), reads)
}

/// **The notes of the pools a scan found**, from the accounts it named,
/// read: each account the scan's own filter takes, whose venue says it is
/// a pool and names its pair. What the provider answered beyond that (an
/// account of another owner or of other bytes) is no pool of the venue.
pub fn censused(
    registry: &Registry,
    venue: VenueId,
    filter: &ScanFilter,
    reads: &[Read],
) -> Vec<PoolNote> {
    noted(registry, venue, filter, None, reads)
}

/// The notes of the pools of `reads`, those of `mint` where one is given.
/// Of an account of several pairs, the first the mint is of: its note
/// brings the account, and the account every pair.
fn noted(
    registry: &Registry,
    venue: VenueId,
    filter: &ScanFilter,
    mint: Option<&Address>,
    reads: &[Read],
) -> Vec<PoolNote> {
    let Some(v) = registry.by_id(venue) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for read in reads {
        let Some(account) = &read.account else {
            continue;
        };
        if !filter.takes(&account.owner, &account.data)
            || v.info().role(&account.owner, &account.data) != Some(Role::Pool)
        {
            continue;
        }
        let named = (0..v.pairs(&account.data))
            .filter_map(|pair| v.names_pair(Role::Pool, &account.data, pair))
            .find(|named| mint.is_none_or(|mint| named.mints.contains(mint)));
        let Some(named) = named else {
            continue;
        };
        out.push(PoolNote::new(
            read.key,
            venue,
            named.mints,
            named.vaults.into_iter().flatten(),
            read.slot,
        ));
    }
    out
}

/// **How a discovery ended.**
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    /// Pools were found: whatever failed beside.
    Found,
    /// Every source answered, and none named a pool.
    Empty,
    /// None named a pool, and a source failed: no answer.
    Failed,
}

/// **What every source of one discovery answered** (see the
/// [module](self)): the notes found, by pool, and the sources that
/// failed.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Round {
    notes: BTreeMap<Address, PoolNote>,
    asked: u32,
    failed: u32,
}

impl Round {
    pub fn new() -> Round {
        Round::default()
    }

    /// A source answered with `notes`: each is kept, a pool named twice
    /// once, as first said.
    pub fn found(&mut self, notes: impl IntoIterator<Item = PoolNote>) {
        self.asked += 1;
        for note in notes {
            self.notes.entry(note.pool).or_insert(note);
        }
    }

    /// A source failed or did not answer in time: counted, and what the
    /// others found is kept.
    pub fn failed(&mut self) {
        self.asked += 1;
        self.failed += 1;
    }

    /// The notes found, in the order of their pools.
    pub fn notes(&self) -> impl Iterator<Item = &PoolNote> {
        self.notes.values()
    }

    /// The sources asked, and those that failed.
    pub fn asked(&self) -> u32 {
        self.asked
    }

    pub fn failures(&self) -> u32 {
        self.failed
    }

    /// How it ended.
    pub fn verdict(&self) -> Verdict {
        if !self.notes.is_empty() {
            Verdict::Found
        } else if self.failed > 0 {
            Verdict::Failed
        } else {
            Verdict::Empty
        }
    }
}

/// A mint held.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Entry {
    Running,
    /// Remembered empty until then, found so as the repairs were done to
    /// this slot.
    Empty(Instant, u64),
}

/// **What the discoveries did.**
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct DiscoveryStats {
    /// Mints held: running, and remembered empty.
    pub running: u64,
    pub empty: u64,
    pub bytes: u64,
    pub bound: u64,
    /// Discoveries begun, and how each ended.
    pub begun: u64,
    pub found: u64,
    pub ended_empty: u64,
    pub failed: u64,
    /// Requests told the mint is being discovered, and those told it was
    /// found empty.
    pub joined: u64,
    pub remembered: u64,
    /// Remembered empty let go for room, before their time.
    pub evicted: u64,
    /// Not begun: [`MOST`] mints running.
    pub full: u64,
}

#[derive(Default)]
struct Held {
    mints: BTreeMap<Address, Entry>,
    /// The mints remembered empty, by the end of their time: the first
    /// to end goes first.
    ending: BTreeSet<(Instant, Address)>,
    stats: DiscoveryStats,
}

/// **The mints being discovered, and those found empty.** See the
/// [module](self).
pub struct Discoveries {
    ledger: Arc<Ledger>,
    part: PartId,
    held: Mutex<Held>,
}

/// **What a request that would discover a mint is told.**
#[derive(Debug)]
pub enum Begun {
    /// It discovers the mint, until the ticket is ended or dropped.
    Lead(Ticket),
    /// Another discovery of the mint runs.
    Running,
    /// The mint was found empty lately: there is no route.
    Empty,
    /// [`MOST`] discoveries run.
    Full,
}

impl Discoveries {
    /// Discoveries counted in the part `part` of `ledger` ([`PART`]).
    pub fn new(ledger: Arc<Ledger>, part: PartId) -> Arc<Discoveries> {
        Arc::new(Discoveries {
            ledger,
            part,
            held: Mutex::new(Held::default()),
        })
    }

    /// **Begins the discovery of `mint` at `now`**, unless one runs or it
    /// was found empty and is remembered at `now` ([`Ticket::end`]).
    /// `repaired` is the end of the feed's last hole whose repair is done
    /// (`dad_store::Coverage::reread_done_to`): one found empty at another
    /// is remembered for [`AGAIN`] alone.
    pub fn begin(self: &Arc<Self>, mint: Address, now: Instant, repaired: u64) -> Begun {
        let mut held = lock(&self.held);
        match held.mints.get(&mint).copied() {
            Some(Entry::Running) => {
                held.stats.joined += 1;
                return Begun::Running;
            }
            Some(Entry::Empty(until, of))
                if now < until && (of == repaired || until - now > REMEMBERED - AGAIN) =>
            {
                held.stats.remembered += 1;
                return Begun::Empty;
            }
            Some(Entry::Empty(until, _)) => {
                held.ending.remove(&(until, mint));
                held.mints.remove(&mint);
                self.ledger.credit(self.part, 1, ENTRY_BYTES);
            }
            None => {}
        }
        if !self.room(&mut held) {
            held.stats.full += 1;
            self.ledger.refused(self.part);
            return Begun::Full;
        }
        held.mints.insert(mint, Entry::Running);
        held.stats.begun += 1;
        self.ledger.charge(self.part, 1, ENTRY_BYTES);
        Begun::Lead(Ticket {
            of: self.clone(),
            mint,
            repaired,
            ended: false,
        })
    }

    /// Room for one more: the remembered empty that end first let go,
    /// those whose time is over first of all. `false` where every place
    /// holds a discovery that runs.
    fn room(&self, held: &mut Held) -> bool {
        let bound = self.ledger.bound(self.part);
        while (held.mints.len() as u64 + 1) * ENTRY_BYTES > bound {
            let Some((_, old)) = held.ending.pop_first() else {
                return false;
            };
            held.mints.remove(&old);
            held.stats.evicted += 1;
            self.ledger.evicted(self.part, 1, ENTRY_BYTES);
        }
        true
    }

    fn end(&self, mint: Address, verdict: Option<Verdict>, until: Instant, repaired: u64) {
        let mut held = lock(&self.held);
        if held.mints.get(&mint) != Some(&Entry::Running) {
            return;
        }
        match verdict {
            Some(Verdict::Empty) => {
                held.mints.insert(mint, Entry::Empty(until, repaired));
                held.ending.insert((until, mint));
                held.stats.ended_empty += 1;
            }
            other => {
                held.mints.remove(&mint);
                self.ledger.credit(self.part, 1, ENTRY_BYTES);
                match other {
                    Some(Verdict::Found) => held.stats.found += 1,
                    _ => held.stats.failed += 1,
                }
            }
        }
    }

    /// What it holds, and did.
    pub fn stats(&self) -> DiscoveryStats {
        let held = lock(&self.held);
        let empty = held.ending.len() as u64;
        DiscoveryStats {
            running: held.mints.len() as u64 - empty,
            empty,
            bytes: held.mints.len() as u64 * ENTRY_BYTES,
            bound: self.ledger.bound(self.part),
            ..held.stats
        }
    }
}

/// **The discovery of one mint, while it runs**: ended with its round,
/// or dropped, which ends it as failed (nothing remembered).
pub struct Ticket {
    of: Arc<Discoveries>,
    mint: Address,
    repaired: u64,
    ended: bool,
}

impl fmt::Debug for Ticket {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Ticket").field("mint", &self.mint).finish()
    }
}

impl Ticket {
    /// The mint it discovers.
    pub fn mint(&self) -> Address {
        self.mint
    }

    /// **Ends the discovery with what its round found**: found empty, it
    /// is remembered until `until` (now and [`REMEMBERED`]).
    pub fn end(mut self, round: &Round, until: Instant) -> Verdict {
        let verdict = round.verdict();
        self.ended = true;
        self.of.end(self.mint, Some(verdict), until, self.repaired);
        verdict
    }
}

impl Drop for Ticket {
    fn drop(&mut self) {
        if !self.ended {
            self.of.end(self.mint, None, Instant::now(), self.repaired);
        }
    }
}

/// **The scans' turns**: [`SCANS`] at a time, a scan waiting for a turn
/// ([`Permits::take`]) until one is given back.
pub struct Permits {
    most: usize,
    held: Mutex<(usize, Vec<Waker>)>,
}

impl Permits {
    pub fn new(most: usize) -> Arc<Permits> {
        Arc::new(Permits {
            most,
            held: Mutex::new((0, Vec::new())),
        })
    }

    /// A turn, once one is free.
    pub fn take(self: &Arc<Self>) -> Taking {
        Taking { of: self.clone() }
    }

    /// The turns taken now.
    pub fn taken(&self) -> usize {
        lock(&self.held).0
    }
}

/// A turn to come ([`Permits::take`]).
pub struct Taking {
    of: Arc<Permits>,
}

impl Future for Taking {
    type Output = Permit;

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Permit> {
        let mut held = lock(&self.of.held);
        if held.0 < self.of.most {
            held.0 += 1;
            return Poll::Ready(Permit(self.of.clone()));
        }
        held.1.push(cx.waker().clone());
        Poll::Pending
    }
}

/// A turn, given back when dropped: who waited is woken.
pub struct Permit(Arc<Permits>);

impl Drop for Permit {
    fn drop(&mut self) {
        let wakers = {
            let mut held = lock(&self.0.held);
            held.0 -= 1;
            std::mem::take(&mut held.1)
        };
        for waker in wakers {
            waker.wake();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::sync::atomic::{AtomicU32, Ordering};
    use std::task::Wake;

    fn key(n: u32) -> Address {
        let mut b = [0u8; 32];
        b[..4].copy_from_slice(&n.to_le_bytes());
        Address::new_from_array(b)
    }

    fn note(pool: u32, mint: Address) -> PoolNote {
        PoolNote::new(key(pool), VenueId(254), [mint, key(1)], [key(pool + 1)], 9)
    }

    fn discoveries(most: u64) -> Arc<Discoveries> {
        let part = PartSpec {
            bound: Bound::Bytes(most * ENTRY_BYTES),
            ..PART
        };
        let (ledger, ids) = Ledger::new(None, &[part]).unwrap();
        Discoveries::new(Arc::new(ledger), ids[0])
    }

    /// **A scan that fails keeps what the others found**: a round of
    /// three sources, the last failed, holds the pools of the two others
    /// and is found, not failed.
    ///
    /// Red (the round discarded on a failure): nothing found.
    #[test]
    fn a_failed_source_keeps_what_the_others_found() {
        let mint = key(7);
        let mut round = Round::new();
        round.found([note(100, mint)]);
        round.found([note(200, mint), note(100, mint)]);
        round.failed();
        let pools: Vec<Address> = round.notes().map(|n| n.pool).collect();
        assert_eq!(pools, [key(100), key(200)]);
        assert_eq!((round.asked(), round.failures()), (3, 1));
        assert_eq!(round.verdict(), Verdict::Found);

        let mut none = Round::new();
        none.found([]);
        assert_eq!(none.verdict(), Verdict::Empty);
        none.failed();
        assert_eq!(none.verdict(), Verdict::Failed, "a failure is no answer");
    }

    /// **One discovery a mint; an empty one remembered ten minutes; a
    /// failed one and a found one not at all.**
    #[test]
    fn a_mint_is_discovered_once_and_remembered_empty_for_its_time() {
        let d = discoveries(64);
        let t0 = Instant::now();
        let (a, b, c) = (key(1), key(2), key(3));
        let Begun::Lead(ticket) = d.begin(a, t0, 0) else {
            panic!("the first leads");
        };
        assert!(matches!(d.begin(a, t0, 0), Begun::Running));
        assert_eq!(ticket.end(&Round::new(), t0 + REMEMBERED), Verdict::Empty);
        let later = t0 + REMEMBERED - Duration::from_secs(1);
        assert!(matches!(d.begin(a, later, 0), Begun::Empty));
        assert!(
            matches!(d.begin(a, t0 + REMEMBERED, 0), Begun::Lead(_)),
            "its time over, the mint is discovered again"
        );

        let Begun::Lead(ticket) = d.begin(b, t0, 0) else {
            panic!()
        };
        let mut failed = Round::new();
        failed.failed();
        assert_eq!(ticket.end(&failed, t0), Verdict::Failed);
        assert!(
            matches!(d.begin(b, t0, 0), Begun::Lead(_)),
            "a failure is not kept"
        );

        let Begun::Lead(ticket) = d.begin(c, t0, 0) else {
            panic!()
        };
        drop(ticket);
        assert!(
            matches!(d.begin(c, t0, 0), Begun::Lead(_)),
            "a dropped one ends"
        );
        let s = d.stats();
        assert_eq!(
            (s.begun, s.ended_empty, s.failed, s.joined, s.remembered),
            (6, 1, 5, 1, 1)
        );
        assert_eq!((s.running, s.empty), (0, 0), "{s:?}");
    }

    /// **A repair done since ends the memory of an empty one, a minute after
    /// it was found at the soonest**; one done before it began does not.
    #[test]
    fn a_mint_found_empty_before_a_repair_is_discovered_again_once_a_minute() {
        let d = discoveries(64);
        let (t0, a) = (Instant::now(), key(1));
        let secs = Duration::from_secs;
        let lead = |at, repaired| match d.begin(a, at, repaired) {
            Begun::Lead(ticket) => ticket.end(&Round::new(), at + REMEMBERED),
            begun => panic!("{begun:?}"),
        };
        lead(t0, 10);
        assert!(matches!(d.begin(a, t0 + secs(599), 10), Begun::Empty));
        assert!(matches!(d.begin(a, t0 + secs(59), 20), Begun::Empty));
        lead(t0 + secs(60), 20);
        // Holes in a row: once a minute, however many are repaired.
        for slot in 21..80 {
            let at = t0 + secs(60 + slot - 21);
            assert!(matches!(d.begin(a, at, slot), Begun::Empty), "{slot}");
        }
        lead(t0 + secs(120), 80);
        assert!(matches!(d.begin(a, t0 + secs(700), 80), Begun::Empty));
    }

    /// **The bound holds, and never lets go a discovery that runs**: the
    /// remembered empty whose time ends first go first; with every place
    /// running, a new one is not begun.
    #[test]
    fn the_bound_lets_go_the_first_to_end_and_never_one_running() {
        let d = discoveries(3);
        let t0 = Instant::now();
        for n in 0..3u32 {
            let Begun::Lead(t) = d.begin(key(n), t0 + Duration::from_secs(u64::from(n)), 0) else {
                panic!()
            };
            t.end(
                &Round::new(),
                t0 + REMEMBERED + Duration::from_secs(u64::from(n)),
            );
        }
        let Begun::Lead(running) = d.begin(key(10), t0, 0) else {
            panic!()
        };
        // The first to end, key(0), went.
        assert!(matches!(d.begin(key(0), t0, 0), Begun::Lead(_)));
        assert!(matches!(d.begin(key(2), t0, 0), Begun::Empty));
        let s = d.stats();
        assert_eq!(s.evicted, 2, "{s:?}");
        assert!(s.bytes <= s.bound);
        let _held = [running];
        let mut leads = Vec::new();
        for n in 20..22u32 {
            if let Begun::Lead(t) = d.begin(key(n), t0, 0) {
                leads.push(t);
            }
        }
        assert_eq!(d.ledger.report().part(PART.name).unwrap().refused, 0);
        assert!(matches!(d.begin(key(40), t0, 0), Begun::Full));
        assert_eq!(d.ledger.report().part(PART.name).unwrap().refused, 1);
        assert!(d.stats().bytes <= d.stats().bound);
    }

    /// **Two scans at a time**: a third waits for a turn given back.
    #[test]
    fn two_scans_run_at_a_time() {
        struct Count(AtomicU32);
        impl Wake for Count {
            fn wake(self: Arc<Self>) {
                self.0.fetch_add(1, Ordering::Relaxed);
            }
        }
        let woken = Arc::new(Count(AtomicU32::new(0)));
        let waker = Waker::from(woken.clone());
        let mut cx = Context::from_waker(&waker);
        let permits = Permits::new(SCANS);
        let mut take = || {
            let mut t = permits.take();
            Pin::new(&mut t).poll(&mut cx)
        };
        let Poll::Ready(first) = take() else { panic!() };
        let Poll::Ready(_second) = take() else {
            panic!()
        };
        assert!(take().is_pending());
        assert_eq!(permits.taken(), 2);
        drop(first);
        assert_eq!(woken.0.load(Ordering::Relaxed), 1);
        assert!(take().is_ready());
    }
}
