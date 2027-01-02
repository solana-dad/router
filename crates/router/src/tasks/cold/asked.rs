//! **What nobody's request reads, read behind them**: the accounts the
//! index asks to be read ([`Index::fetch_some`](dad_index::Index)) and the
//! images a balance made of a token account ([`Store::partial`]).
//!
//! The index reads nothing from the node: a pool the feed brought that
//! misses its mint, what a pool a coin derives misses, the pools a coin
//! derives when one of them stops (the successor of a curve, followed
//! before the migration lands), and the account a pool its module could
//! not open waits for (a config its open reads), it asks for. A balance
//! of a transaction makes an image of an account wanted and not held
//! (its amount, mint and wallet) that a read is to replace in full. A
//! task of the background workers reads both, with no request:
//!
//! - **on a short timer** ([`LOOK`]), one round a look, one call: at most
//!   [`ROUND`] keys, the oldest asks first, then the oldest images; a key
//!   the store holds by then (or, for an image, holds in full) is not
//!   read, and one whose absence `cold.absent` keeps is handed over as a
//!   read;
//! - **on the background lane**, under flights of its own
//!   ([`FLIGHTS`]), within the half of the flights the fetches behind an
//!   answer may hold ([`BEHIND_MOST`](super::BEHIND_MOST)): a request
//!   that waits for a read always finds the other half free, and never
//!   waits for this read, which gives way to immediate calls and is
//!   asked again with backoff: a request for a key being read reads it
//!   on its own lane, a second read that is harmless;
//! - **between the sweeps of the state tier, what opens a pool alone**: a sweep cuts
//!   the tier to 90 % of its bound and the next one comes at the bound, so
//!   a router held at its bound is past that mark nearly all the time.
//!   Under it ([`Store::room`]) a look reads all that is asked. Past it, a
//!   look reads the mints asked for, without which no pool the feed brings
//!   back is priced, and what a pool whose account names no mint waits for
//!   to be opened ([`ReadAsk::opens`]: the config of a curve), which no
//!   search reaches it to name; it leaves the rest to the requests: an
//!   account that can be younger than its ask is judged there from the
//!   slot its pool misses it at. From 99 % ([`Store::reads_behind`]) it reads nothing
//!   and takes nothing;
//! - **after the requests' fetches**: while a fetch of a request holds a
//!   flight, a look reads nothing, up to [`YIELDS`] looks in a row; then
//!   it reads all the same, so that a router never idle still reads what
//!   the index asks;
//! - **one read a key while it is asked**: a key taken is read once and
//!   asked no more; one whose read failed, that found no room in the
//!   half, or whose answer did not land, is asked again, behind those
//!   asked since. The absences kept that a look gathered need no read and
//!   no flight: they are handed over whatever became of the read, and
//!   asked again where their hand did not land;
//! - **no absence from a node behind the feed**: each ask of the index
//!   carries the slot of the write that asked for the key
//!   ([`ReadAsk`]), from which it is wanted; its bound is that slot, or
//!   the end of the last hole in the feed where later (a making in a
//!   hole is not fed). No read is held to a slot: a node behind the feed
//!   still answers, and what it answers present is handed over (the
//!   store keeps the later write of an account by its slot). Only a key
//!   answered not on chain below its bound is no absence: it is not
//!   handed over, it is counted (`cold_stale_absences_total{by="reader"}`)
//!   and asked again. A key held absent, or kept absent, below its slot
//!   is read again too (what was held below a hole's end its repair
//!   read again). A real absence is kept once a node answers at the
//!   bound or past it;
//! - **with a backoff, in takes**: a key whose read failed, or was
//!   answered so below its bound, is passed over the next times it is
//!   taken before it is read again: 1, 3, 7, … takes, twice as many each
//!   time in a row, [`BACKOFF_MOST`] at most. A take is a look while 64
//!   keys or fewer are asked, a round each; past that a key is taken once
//!   in as many looks as rounds of 64 wait, so that with the
//!   [`dad_index::ASKED`] asks the index keeps at most, 4,096, it sits
//!   out up to 63 × 64 looks, about 400 s. Still asked, within the
//!   index's bound, and counted.
//!
//! What it read is posted to the writer's loop ([`Post::Read`]) and
//! waited for ([`super::land`]), so that the next look sees it held.
//! **Bounded**: the index's asks at most [`dad_index::ASKED`], the oldest
//! let go and counted; the images at most [`IMAGES`], kept in the ledger
//! as `cold.images`, the oldest let go and counted.

use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::Duration;

use dad_budget::{Bound, Ledger, PartId, PartSpec, Tier};
use dad_cold::flight::{self, Flights, Taken};
use dad_index::ReadAsk;
use dad_ingest::{Ask as Post, TxSeen};
use dad_metrics::Report;
use dad_search::market::Market;
use dad_source::{Lane, Read};
use dad_store::Store;
use dad_venue::Address;

use super::{add, kept, known_since, land, Behind};
use crate::ctx::Ctx;

/// **How often it looks** for what to read.
pub const LOOK: Duration = Duration::from_millis(100);

/// **The most keys one round reads**: a sixty-fourth of the flights.
pub const ROUND: usize = flight::MOST / 64;

/// **The looks in a row it reads nothing while a request's fetch holds a
/// flight**: then it reads all the same.
pub const YIELDS: u32 = 10;

/// **The most takes a key sits out** after reads that failed in a row: 1,
/// 3, 7, … up to 63. As many looks, about six seconds, while 64 keys or
/// fewer are asked; with the 4,096 the index keeps at most, a key is
/// taken once in 64 looks, and 63 takes are about 400 s.
pub const BACKOFF_MOST: u32 = 63;

/// **The most images of a balance it keeps to read.**
pub const IMAGES: usize = 4_096;

/// What an image waiting is counted at: its address.
pub const IMAGE_BYTES: u64 = 32;

/// **The part its own flights are**: fixed, at a round of them. No
/// request takes these: a request never waits on this reader.
pub const FLIGHTS: PartSpec = PartSpec {
    name: "cold.asked_flights",
    tier: Tier::Fixed,
    bound: Bound::Bytes(ROUND as u64 * flight::FLIGHT_BYTES),
};

/// **The part the images waiting are**: fixed, at [`IMAGES`] of them.
pub const PART: PartSpec = PartSpec {
    name: "cold.images",
    tier: Tier::Fixed,
    bound: Bound::Bytes(IMAGES as u64 * IMAGE_BYTES),
};

/// What it did, counted.
#[derive(Default)]
struct Counts {
    /// Rounds read, failed, and given no flight.
    read: AtomicU64,
    failed: AtomicU64,
    busy: AtomicU64,
    /// Looks that read nothing: the state tier had no room.
    no_room: AtomicU64,
    /// Keys read: asked by the index, images of a balance.
    asked: AtomicU64,
    images: AtomicU64,
    /// Images let go unread for room.
    dropped: AtomicU64,
}

/// **The reader behind the requests**, and the images it is to read
/// (asked at no slot, with their backoff).
#[derive(Default)]
pub(crate) struct Asked {
    images: Mutex<Vec<ReadAsk>>,
    ledger: OnceLock<(Arc<Ledger>, PartId)>,
    /// Its own flights ([`FLIGHTS`]).
    flights: OnceLock<Arc<Flights>>,
    counts: Counts,
    /// Looks in a row that read nothing for a request's fetch.
    yielded: AtomicU32,
    /// The looks its task made, for a test to count them.
    #[cfg(test)]
    looks: AtomicU64,
}

/// **What one look did.**
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Looked {
    /// Nothing to read or hand over.
    Nothing,
    /// A request's fetch holds a flight: nothing read this look.
    Yielded,
    /// The state tier is about to be swept ([`Store::reads_behind`]):
    /// nothing read this look, nothing taken.
    NoRoom,
    /// The fetches behind answers hold their half of the flights: asked
    /// again, the absences kept handed over.
    Busy,
    /// One call, its answer landed.
    Read,
    /// The call failed, or its answer did not land: asked again.
    Failed,
}

impl Asked {
    fn lock(&self) -> MutexGuard<'_, Vec<ReadAsk>> {
        self.images.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Counted in the part `part` of `ledger` ([`PART`]).
    pub(crate) fn make(&self, ledger: Arc<Ledger>, part: PartId) {
        let _ = self.ledger.set((ledger, part));
    }

    /// Its own flights, counted in their part ([`FLIGHTS`]).
    pub(crate) fn fly(&self, ledger: Arc<Ledger>, part: PartId) {
        let _ = self.flights.set(Flights::new(ledger, part));
    }

    /// **`image` is of an image a balance made**: kept to be read, once
    /// while it waits; past [`IMAGES`], the oldest goes, counted.
    fn image(&self, image: ReadAsk) {
        let mut images = self.lock();
        if images.iter().any(|i| i.key == image.key) {
            return;
        }
        images.push(image);
        let ledger = self.ledger.get();
        if let Some((ledger, part)) = ledger {
            ledger.charge(*part, 1, IMAGE_BYTES);
        }
        if images.len() > IMAGES {
            images.remove(0);
            add(&self.counts.dropped, 1);
            if let Some((ledger, part)) = ledger {
                ledger.evicted(*part, 1, IMAGE_BYTES);
            }
        }
    }

    /// At most `most` images, the oldest first, taken.
    fn take_images(&self, most: usize, out: &mut Vec<ReadAsk>) {
        let mut images = self.lock();
        let n = most.min(images.len());
        if let Some((ledger, part)) = self.ledger.get() {
            ledger.credit(
                *part,
                u32::try_from(n).unwrap_or(u32::MAX),
                n as u64 * IMAGE_BYTES,
            );
        }
        out.extend(images.drain(..n));
    }

    /// **The balances of a transaction**, on the writer's thread once they
    /// are put: each that left an image of a wanted account is kept to
    /// be read in full. One lookup a balance.
    pub(crate) fn balances(&self, store: &Store, tx: &TxSeen) {
        for b in &tx.balances {
            if store.partial(&b.account) {
                self.image(ReadAsk::new(b.account, 0));
            }
        }
    }

    /// Its rounds that failed.
    #[cfg(test)]
    pub(crate) fn failed(&self) -> u64 {
        self.counts.failed.load(Ordering::Relaxed)
    }

    /// The looks its task made.
    #[cfg(test)]
    pub(crate) fn looks(&self) -> u64 {
        self.looks.load(Ordering::Relaxed)
    }

    /// Reports its metrics.
    pub(crate) fn report(&self, ctx: &Ctx, out: &mut dyn Report) {
        let gauge = |n: u64| i64::try_from(n).unwrap_or(i64::MAX);
        let c = &self.counts;
        for (outcome, n) in [
            ("read", &c.read),
            ("failed", &c.failed),
            ("busy", &c.busy),
            ("no_room", &c.no_room),
        ] {
            out.counter(
                "cold_asked_rounds_total",
                "Rounds of the reader behind the requests, by how each ended.",
                &[("outcome", outcome)],
                n.load(Ordering::Relaxed),
            );
        }
        for (what, n) in [("asked", &c.asked), ("image", &c.images)] {
            out.counter(
                "cold_asked_keys_total",
                "Accounts the reader behind the requests read.",
                &[("what", what)],
                n.load(Ordering::Relaxed),
            );
        }
        let waiting = [
            ("asked", ctx.index.fetch_waiting() as u64),
            ("image", self.lock().len() as u64),
        ];
        for (what, n) in waiting {
            out.gauge(
                "cold_asked_waiting",
                "Accounts waiting for the reader behind the requests.",
                &[("what", what)],
                gauge(n),
            );
        }
        for (what, n) in [
            ("asked", ctx.index.fetch_dropped()),
            ("image", c.dropped.load(Ordering::Relaxed)),
        ] {
            out.counter(
                "cold_asked_dropped_total",
                "Accounts let go unread for room, the oldest first.",
                &[("what", what)],
                n,
            );
        }
    }
}

/// **The task**: a look every [`LOOK`] until the router stops, after the
/// requests' fetches, [`YIELDS`] looks in a row at most.
pub(crate) async fn run(ctx: Arc<Ctx>) {
    let timer = ctx.threads.timer();
    loop {
        timer.sleep(LOOK).await;
        if ctx.stop.is_stopped() {
            return;
        }
        let _ = look(&ctx).await;
        #[cfg(test)]
        add(&ctx.tasks.cold.asked.looks, 1);
    }
}

/// Whether `key` is a mint of a pool the index lists: on chain before the
/// pool is, so that no answer at the pool's slot or past it misses it.
fn is_mint(ctx: &Ctx, key: &Address) -> bool {
    ctx.index.mint(key).is_some()
}

/// **Whether the reader behind the requests is to read `key`**, asked by
/// the index, at its next looks: a request leaves it to it then.
pub(crate) fn reads(ctx: &Ctx, key: &Address) -> bool {
    (ctx.store.room() || (ctx.store.reads_behind() && is_mint(ctx, key)))
        && ctx.index.fetch_asked(key)
}

/// **One look** (see the [module](self)): at most one call.
pub(crate) async fn look(ctx: &Arc<Ctx>) -> Looked {
    let cold = &ctx.tasks.cold;
    let asked = &cold.asked;
    // The requests' flights, held off while a request's fetch holds one;
    // its own, which no request takes.
    let (Some(flights), Some(own)) = (cold.flights.get().cloned(), asked.flights.get().cloned())
    else {
        return Looked::Nothing;
    };
    #[cfg(test)]
    if cold.behind_off.load(Ordering::Relaxed) {
        return Looked::Nothing;
    }
    if ctx.index.fetch_waiting() == 0 && asked.lock().is_empty() {
        return Looked::Nothing;
    }
    // At its bound the state tier is swept: nothing more is read into it.
    // Past the mark a sweep cuts to, only what opens a pool is.
    let room = ctx.store.room();
    if !room && !ctx.store.reads_behind() {
        add(&asked.counts.no_room, 1);
        return Looked::NoRoom;
    }
    if flights.stats().held > 0 && asked.yielded.fetch_add(1, Ordering::Relaxed) < YIELDS {
        return Looked::Yielded;
    }
    asked.yielded.store(0, Ordering::Relaxed);
    let store = &*ctx.store;
    let mut taken = Vec::new();
    ctx.index.fetch_some(ROUND, &mut taken);
    // Those sitting out their backoff are asked again, a look nearer.
    let (resting, taken): (Vec<ReadAsk>, Vec<ReadAsk>) =
        taken.into_iter().partition(|a| a.wait > 0);
    if !resting.is_empty() {
        ctx.index
            .fetch_again(&resting.iter().map(rested).collect::<Vec<_>>());
    }
    let (taken, waiting): (Vec<ReadAsk>, Vec<ReadAsk>) = taken
        .into_iter()
        .partition(|a| room || a.opens || is_mint(ctx, &a.key));
    if !waiting.is_empty() {
        ctx.index.fetch_again(&waiting);
    }
    let mut reading: Vec<ReadAsk> = Vec::with_capacity(ROUND);
    let mut handed: Vec<ReadAsk> = Vec::new();
    let mut absent: Vec<Read> = Vec::new();
    let put = |ask: ReadAsk,
               reading: &mut Vec<ReadAsk>,
               handed: &mut Vec<ReadAsk>,
               absent: &mut Vec<Read>| {
        if reading
            .iter()
            .chain(handed.iter())
            .any(|a| a.key == ask.key)
        {
            return;
        }
        match kept(ctx, &ask.key) {
            Some(slot)
                if slot >= ask.slot
                    && !matches!(store.get(&ask.key), dad_store::Got::Present(..)) =>
            {
                absent.push(Read {
                    key: ask.key,
                    slot,
                    account: None,
                });
                handed.push(ask);
            }
            _ => reading.push(ask),
        }
    };
    for ask in taken
        .into_iter()
        .filter(|a| !known_since(store, &a.key, a.slot))
    {
        put(ask, &mut reading, &mut handed, &mut absent);
    }
    let (from_index, kept_from_index) = (reading.len(), handed.len());
    let mut images = Vec::new();
    if room {
        asked.take_images(ROUND - reading.len().min(ROUND), &mut images);
    }
    for image in images.into_iter().filter(|i| store.partial(&i.key)) {
        if image.wait > 0 {
            asked.image(rested(&image));
            continue;
        }
        put(image, &mut reading, &mut handed, &mut absent);
    }
    if reading.is_empty() && handed.is_empty() {
        return Looked::Nothing;
    }
    let keys: Vec<Address> = reading.iter().map(|a| a.key).collect();
    // Asked again, where it is not read now: the keys to read, and the
    // absences kept where their hand did not land; with a backoff where
    // the read failed.
    let again = |asks: &[ReadAsk], from_index: usize, failed: bool| {
        let next = |a: &ReadAsk| if failed { backed_off(a) } else { *a };
        let index: Vec<ReadAsk> = asks[..from_index].iter().map(next).collect();
        ctx.index.fetch_again(&index);
        for a in &asks[from_index..] {
            asked.image(next(a));
        }
    };
    let held = match own.take(&keys) {
        Taken::Lead(lead) => Behind::take(ctx, keys.len()).map(|behind| (lead, behind)),
        Taken::Wait(_) | Taken::Full => None,
    };
    let mut stale: Vec<ReadAsk> = Vec::new();
    let looked = match &held {
        None => Looked::Busy,
        Some(_) if keys.is_empty() => Looked::Read,
        Some(_) => match ctx.reader.accounts(&keys, Lane::Background).await {
            Ok(reads) if reads.len() == keys.len() => {
                // An account made in a hole of the feed was not fed: none
                // is absent below the end of the last hole, whatever the
                // slot it was asked at; that end as it is now, past the
                // read, so a hole and its repair done meanwhile count.
                let covered = store.coverage().read_from();
                for (read, ask) in reads.into_iter().zip(&reading) {
                    if read.account.is_none() && read.slot < ask.slot.max(covered) {
                        stale.push(*ask);
                    } else {
                        absent.push(read);
                    }
                }
                Looked::Read
            }
            _ => Looked::Failed,
        },
    };
    if looked != Looked::Read {
        again(&reading, from_index, looked == Looked::Failed);
    }
    if !stale.is_empty() {
        add(&cold.counts.stale_behind, stale.len() as u64);
        let back: Vec<ReadAsk> = stale.iter().map(backed_off).collect();
        ctx.index.fetch_again(&back);
    }
    let timer = ctx.threads.timer();
    let landed = absent.is_empty() || land(ctx, &timer, vec![Post::Read(absent)]).await;
    drop(held);
    let looked = match (looked, landed) {
        (looked, true) => looked,
        (Looked::Read, false) => {
            // What was read is asked again, but what is asked already as
            // answered below its slot.
            again(&handed, kept_from_index, false);
            let fresh = |a: &&ReadAsk| !stale.iter().any(|s| s.key == a.key);
            let read: Vec<ReadAsk> = reading.iter().filter(fresh).copied().collect();
            again(
                &read,
                reading[..from_index].iter().filter(fresh).count(),
                true,
            );
            Looked::Failed
        }
        (looked, false) => {
            again(&handed, kept_from_index, false);
            looked
        }
    };
    match looked {
        Looked::Busy => add(&asked.counts.busy, 1),
        Looked::Failed => add(&asked.counts.failed, 1),
        _ => {}
    }
    if looked != Looked::Read {
        return looked;
    }
    add(&asked.counts.read, 1);
    add(&asked.counts.asked, (from_index - stale.len()) as u64);
    add(&asked.counts.images, (keys.len() - from_index) as u64);
    Looked::Read
}

/// **`ask` after a read that failed** (or answered not on chain below its
/// slot): one more failure in a row, and twice the looks to sit out,
/// [`BACKOFF_MOST`] at most.
fn backed_off(ask: &ReadAsk) -> ReadAsk {
    let failed = ask.failed.saturating_add(1);
    let wait = ((1u32 << failed.min(6)) - 1).min(BACKOFF_MOST);
    ReadAsk {
        failed,
        wait,
        ..*ask
    }
}

/// `ask` with a look less to sit out.
fn rested(ask: &ReadAsk) -> ReadAsk {
    ReadAsk {
        wait: ask.wait.saturating_sub(1),
        ..*ask
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use dad_testkit::accounts::address;

    /// **The images waiting are at most [`IMAGES`], each once, counted in
    /// their part**: past the most the oldest goes, counted as let go; an
    /// image kept already is not kept twice; the part holds what waits,
    /// at [`IMAGE_BYTES`] each, and is credited what is taken.
    ///
    /// Red (no bound): `IMAGES + 1` waiting.
    #[test]
    fn the_images_waiting_are_bounded_and_counted() {
        let (ledger, ids) = Ledger::new(None, &[PART]).unwrap();
        let ledger = Arc::new(ledger);
        let asked = Asked::default();
        asked.make(ledger.clone(), ids[0]);
        let key = |n: usize| address(&format!("an image {n}"));
        let image = |n: usize| ReadAsk::new(key(n), 0);
        for n in 0..=IMAGES {
            asked.image(image(n));
        }
        asked.image(image(IMAGES));
        let part = |ledger: &Ledger| ledger.report().parts[0];
        {
            let images = asked.lock();
            assert_eq!(images.len(), IMAGES);
            assert_eq!(images[0].key, key(1), "the oldest let go");
        }
        assert_eq!(asked.counts.dropped.load(Ordering::Relaxed), 1);
        assert_eq!(part(&ledger).bytes, IMAGES as u64 * IMAGE_BYTES);
        assert_eq!(part(&ledger).evicted, 1);
        let mut out = Vec::new();
        asked.take_images(ROUND, &mut out);
        assert_eq!(out.len(), ROUND);
        assert_eq!(part(&ledger).bytes, (IMAGES - ROUND) as u64 * IMAGE_BYTES);
    }
}
