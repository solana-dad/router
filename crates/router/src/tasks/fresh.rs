//! **A fresh blockhash and the chain's price a compute unit**, kept in
//! memory for every build: a build never asks the node for either.
//!
//! - **The blockhash** follows the feed's block meta, where the feed of
//!   record streams it ([`Abilities::block_meta`]): each block's hash is
//!   taken as it is pushed. Where the feed gives none, or gave none for
//!   [`BLOCKHASH_EVERY`], the node is asked for its latest every
//!   [`BLOCKHASH_EVERY`], on the background lane. The newest hash is held:
//!   one replaces it only with a later last valid height.
//! - **A blockhash is served only while at least
//!   [`BLOCKHASH_LEAST_LEFT`] blocks of its life are left**, counted in
//!   blocks: a hash lives [`BLOCKHASH_LIFE`] blocks after its own, and the
//!   blocks made since are counted as one for each slot that passed (a
//!   skipped slot makes none, so the count never gives a hash more life
//!   than it has). The slots passed are the more of two counts: the slots
//!   the head moved since the hash was taken, from the hash's own slot or
//!   the head then, whichever is lower (a hash from a node ahead of the
//!   feed is aged from where the feed was); and the time since it was
//!   taken, a slot every [`BLOCKHASH_MOST_AGE`] / 50, so that a head that
//!   stops (the feed and the node silent together) never keeps a hash: it
//!   is not served once [`BLOCKHASH_MOST_AGE`] passed, whatever the head
//!   says. A hash whose slot the feed says is dead is dropped, and an equal
//!   height at a later slot (another fork's block) replaces the one held.
//!   A build that asks for the transaction's bytes while none is served is
//!   answered 503 `blockhash_unavailable`.
//! - **The chain's price a compute unit**, for a build that delegates its
//!   priority fee (`prioritizationFeeLamports: "auto"`), is read every
//!   [`PRICE_EVERY`] on the background lane. Where the node offers each
//!   block's priority prices ([`Abilities::block_stats`]): the price nine
//!   in ten of a block's transactions paid at most, in the middle block of
//!   the newest [`PRICE_BLOCKS`] ([`price_of_blocks`]). Elsewhere, or
//!   where that read has no answer: the recent prioritization fees of
//!   transactions that wrote the accounts of [`PRICE_PROBE`], their
//!   [`PRICE_PERCENTILE`]th percentile ([`price_of_window`]). Either at
//!   least the floor and at most the ceiling. A price older than
//!   [`PRICE_MOST_AGE`], or none read, is the floor, said `floor`. A number
//!   the request writes wins over it, and a zero written stays zero
//!   ([`dad_api::priority::resolve`]).

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use dad_api::priority::{Market as Price, Source};
use dad_metrics::Report;
use dad_source::{Abilities, Blockhash, Event, ReadError, SlotStatus};
use dad_venue::Address;

use crate::build::chain_price;
use crate::ctx::{Ctx, Task};
use crate::start::StartError;
use crate::threads::Threads;

/// **The node is asked for its latest blockhash this often**, while the
/// feed gives no block meta.
pub const BLOCKHASH_EVERY: Duration = Duration::from_secs(2);

/// **The blocks a blockhash lives after its own block**: a transaction
/// on it lands up to this many blocks later, its last valid height.
pub const BLOCKHASH_LIFE: u64 = 150;

/// **A blockhash is served only while this many blocks of its life are
/// left.**
pub const BLOCKHASH_LEAST_LEFT: u64 = 100;

/// **A blockhash is not served longer than this after it was taken**,
/// whatever the head says: the [`BLOCKHASH_LIFE`] less
/// [`BLOCKHASH_LEAST_LEFT`] slots it may age, at 400 ms a slot, under the
/// slot time the chain keeps, so that the count by time never lends life.
pub const BLOCKHASH_MOST_AGE: Duration = Duration::from_secs(20);

/// **The chain's price is read this often**: the chain's window of recent
/// fees is about 150 slots, read over three times.
pub const PRICE_EVERY: Duration = Duration::from_secs(20);

/// **A price read longer ago than this is not served**: the floor is.
pub const PRICE_MOST_AGE: Duration = Duration::from_secs(300);

/// **The percentile of the window served.** Each fee of the window is the
/// least a transaction that landed in its slot paid: at the 75th, a price
/// is above that least in three slots of four.
pub const PRICE_PERCENTILE: u64 = 75;

/// **The accounts the chain's price is asked on**: three of the most
/// written of the chain, a pool of each of two venues for its most traded
/// pair and a launch venue's global account. Asked on no account, the
/// window is all zeros, since some transaction lands free in every block;
/// a price exists only on an account transactions compete for. With more
/// than one account, each fee of the window is the highest of their
/// least fees, so one that cools down does not dilute the others.
pub const PRICE_PROBE: [Address; 3] = [
    Address::from_str_const("58oQChx4yWmvKdwLLZzBi4ChoCc2fqCUWBkwMihLYQo2"),
    Address::from_str_const("Czfq3xZZDmsdGdUyrNLtRhGc47cXcZtLG4crryfu44zE"),
    Address::from_str_const("4wTV1YmiEkRvAtNtsSGPtUrqRYQMe5SKy2uB4Jjaxnjf"),
];

/// **The newest blocks the chain's price is read on**, where the node
/// offers each block's prices: about a minute of the chain.
pub const PRICE_BLOCKS: u32 = 150;

/// **The price served of the newest blocks' prices**, each the price nine
/// in ten of its block's transactions paid at most: the middle one (the
/// price at place `ceil((n − 1) / 2)` of the sorted list), then the floor
/// and the ceiling ([`chain_price`]). A block's tenth that pays most is
/// the one a transaction priced so is ahead of; a single block's is
/// lumpy, the middle of a minute's is not. No block says nothing: `None`.
pub fn price_of_blocks(prices: &[u64]) -> Option<Price> {
    let mut sorted = prices.to_vec();
    sorted.sort_unstable();
    let middle = sorted.len().checked_sub(1)?.div_ceil(2);
    Some(chain_price(sorted.get(middle).copied()))
}

/// **The price served of a window of fees**, as the node answers them:
/// its [`PRICE_PERCENTILE`]th percentile (the fee at place
/// `ceil(75 × (n − 1) / 100)` of the sorted window), then the floor and
/// the ceiling ([`chain_price`]). The zeros stay in the window: they are
/// slots a transaction landed in for free, and leaving them out would
/// raise the price with no change in the market. An empty window says
/// nothing: the floor.
pub fn price_of_window(fees: &[u64]) -> Price {
    if fees.is_empty() {
        return chain_price(None);
    }
    let mut sorted = fees.to_vec();
    sorted.sort_unstable();
    let last = u64::try_from(sorted.len() - 1).unwrap_or(u64::MAX);
    let at = usize::try_from((PRICE_PERCENTILE * last).div_ceil(100)).unwrap_or(usize::MAX);
    chain_price(sorted.get(at).copied())
}

/// **The price a build is made with at `now`**, of the one `held` read at
/// its time: that one while it is [`PRICE_MOST_AGE`] old at most, else
/// the floor.
pub fn price_at(held: Option<(Price, Instant)>, now: Instant) -> Price {
    match held {
        Some((price, at)) if now.saturating_duration_since(at) <= PRICE_MOST_AGE => price,
        _ => chain_price(None),
    }
}

/// **The slots counted in `age`**, a slot every `most_age` / 50
/// (the slots a hash may age), rounded up: `most_age` is 50 slots.
pub fn slots_in(age: Duration, most_age: Duration) -> u64 {
    let aging = u128::from(BLOCKHASH_LIFE - BLOCKHASH_LEAST_LEFT);
    let most = most_age.as_nanos().max(1);
    u64::try_from((age.as_nanos() * aging).div_ceil(most)).unwrap_or(u64::MAX)
}

/// **The blocks of `hash`'s life left**, taken `age` ago with the head
/// then at `head_then` (0: none yet), the head now at `head`: its last
/// valid height less the height the chain is at most at, its own block's
/// ([`BLOCKHASH_LIFE`] below its last valid one) plus a block for each slot
/// passed, the more of the slots the head moved since (from the hash's
/// slot, or the head then where it was lower) and the slots in `age`
/// ([`slots_in`]).
pub fn blocks_left(
    hash: &Blockhash,
    head_then: u64,
    head: u64,
    age: Duration,
    most_age: Duration,
) -> u64 {
    let from = match head_then {
        0 => hash.slot,
        then => hash.slot.min(then),
    };
    let passed = head.saturating_sub(from).max(slots_in(age, most_age));
    let made = hash.last_valid_block_height.saturating_sub(BLOCKHASH_LIFE);
    let now = made.saturating_add(passed);
    hash.last_valid_block_height.saturating_sub(now)
}

/// Where a blockhash held came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Came {
    Feed,
    Node,
}

/// A blockhash held, where from, when it was taken and the head then.
#[derive(Debug, Clone, Copy)]
struct Held {
    hash: Blockhash,
    from: Came,
    at: Instant,
    head: u64,
}

impl Held {
    fn left(&self, head: u64, now: Instant, most_age: Duration) -> u64 {
        blocks_left(
            &self.hash,
            self.head,
            head,
            now.saturating_duration_since(self.at),
            most_age,
        )
    }
}

/// The task of the blockhash and the chain's price.
pub(crate) struct Fresh {
    born: Instant,
    /// Whether the feed of record streams block meta.
    block_meta: AtomicBool,
    /// When the feed last pushed a block, in milliseconds since `born`,
    /// plus one; 0: never.
    block_at: AtomicU64,
    hash: Mutex<Option<Held>>,
    price: Mutex<Option<(Price, Instant)>>,
    /// Blocks taken from the feed; reads of the node, and those that
    /// failed.
    blocks: AtomicU64,
    /// Hashes dropped as their slot was said dead.
    dropped: AtomicU64,
    hash_reads: AtomicU64,
    hash_failed: AtomicU64,
    price_reads: AtomicU64,
    price_failed: AtomicU64,
    /// Whether the price held was read from the blocks' prices.
    price_by_blocks: AtomicBool,
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

fn ms(d: Duration) -> u64 {
    u64::try_from(d.as_millis()).unwrap_or(u64::MAX)
}

impl Fresh {
    pub fn new() -> Fresh {
        Fresh {
            born: Instant::now(),
            block_meta: AtomicBool::new(false),
            block_at: AtomicU64::new(0),
            hash: Mutex::new(None),
            price: Mutex::new(None),
            blocks: AtomicU64::new(0),
            dropped: AtomicU64::new(0),
            hash_reads: AtomicU64::new(0),
            hash_failed: AtomicU64::new(0),
            price_reads: AtomicU64::new(0),
            price_failed: AtomicU64::new(0),
            price_by_blocks: AtomicBool::new(false),
        }
    }

    /// **The blockhash a build is made on now**, with the head at `head`
    /// and a hash aging 50 slots in `most_age`: the one held while
    /// [`BLOCKHASH_LEAST_LEFT`] blocks of its life are left; else none.
    pub fn blockhash(&self, head: u64, most_age: Duration) -> Option<Blockhash> {
        let now = Instant::now();
        lock(&self.hash)
            .filter(|held| held.left(head, now, most_age) >= BLOCKHASH_LEAST_LEFT)
            .map(|held| held.hash)
    }

    /// **The chain's price a build that delegates its fee is made with
    /// now.**
    pub fn price(&self) -> Price {
        price_at(*lock(&self.price), Instant::now())
    }

    /// Takes `hash`, the head at `head`, where its last valid height is
    /// later than the one held's, or the same at a later slot.
    fn take(&self, hash: Blockhash, from: Came, head: u64) -> bool {
        let mut held = lock(&self.hash);
        let newer = held.is_none_or(|h| {
            (hash.last_valid_block_height, hash.slot)
                > (h.hash.last_valid_block_height, h.hash.slot)
        });
        if newer {
            *held = Some(Held {
                hash,
                from,
                at: Instant::now(),
                head,
            });
        }
        newer
    }

    /// The slot `slot` is dead: a hash of it is dropped.
    fn dead(&self, slot: u64) -> bool {
        let mut held = lock(&self.hash);
        let dropped = held.is_some_and(|h| h.hash.slot == slot);
        if dropped {
            *held = None;
        }
        dropped
    }

    /// What the node answered for the chain's price, read at `now` from
    /// the blocks' prices (`by_blocks`) or the recent fees; a read that
    /// failed keeps the last price, which ages to the floor in
    /// [`PRICE_MOST_AGE`].
    fn priced(&self, read: Result<Price, ReadError>, by_blocks: bool, now: Instant) {
        match read {
            Ok(price) => {
                *lock(&self.price) = Some((price, now));
                self.price_by_blocks.store(by_blocks, Ordering::Release);
            }
            Err(_) => {
                self.price_failed.fetch_add(1, Ordering::Relaxed);
            }
        }
    }

    /// Whether the node is asked for a blockhash now: the feed gives no
    /// block meta, or gave no block for `every` (from the start, where
    /// none came yet).
    fn ask_node(&self, every: Duration) -> bool {
        if !self.block_meta.load(Ordering::Acquire) {
            return true;
        }
        let last = self.block_at.load(Ordering::Acquire).saturating_sub(1);
        ms(self.born.elapsed()).saturating_sub(last) >= ms(every)
    }
}

impl Task for Fresh {
    fn feeds(&self, abilities: &[Abilities]) -> Result<(), StartError> {
        let block_meta = abilities.first().is_some_and(|a| a.block_meta);
        self.block_meta.store(block_meta, Ordering::Release);
        Ok(())
    }

    /// A block's meta: its hash, whose last valid height is its height
    /// and [`BLOCKHASH_LIFE`], aged from its own slot. A slot said dead:
    /// the hash of its block is dropped.
    fn pushed(&self, e: &Event) {
        match e {
            Event::Block(b) => {
                let hash = Blockhash {
                    hash: b.blockhash,
                    last_valid_block_height: b.height.saturating_add(BLOCKHASH_LIFE),
                    slot: b.slot,
                };
                if self.take(hash, Came::Feed, b.slot) {
                    self.blocks.fetch_add(1, Ordering::Relaxed);
                }
                self.block_at
                    .store(ms(self.born.elapsed()).saturating_add(1), Ordering::Release);
            }
            Event::Slot(s) if s.status == SlotStatus::Dead && self.dead(s.slot) => {
                self.dropped.fetch_add(1, Ordering::Relaxed);
            }
            _ => {}
        }
    }

    /// Two loops on the background workers: the blockhash read every
    /// [`BLOCKHASH_EVERY`] while the feed gives none, and the price every
    /// [`PRICE_EVERY`], each from the start.
    fn spawn(&self, ctx: &Arc<Ctx>, threads: &Threads) -> Result<(), StartError> {
        let (task, timer) = (ctx.clone(), threads.timer());
        threads.task(async move {
            let ctx = task;
            let fresh = &ctx.tasks.fresh;
            let every = ctx.times.blockhash_every;
            loop {
                if ctx.stop.is_stopped() {
                    return;
                }
                if fresh.ask_node(every) {
                    fresh.hash_reads.fetch_add(1, Ordering::Relaxed);
                    match ctx.reader.blockhash().await {
                        Ok(hash) => {
                            fresh.take(hash, Came::Node, ctx.store.head());
                        }
                        Err(_) => {
                            fresh.hash_failed.fetch_add(1, Ordering::Relaxed);
                        }
                    }
                }
                timer.sleep(every).await;
            }
        });
        let (task, timer) = (ctx.clone(), threads.timer());
        threads.task(async move {
            let ctx = task;
            let fresh = &ctx.tasks.fresh;
            loop {
                if ctx.stop.is_stopped() {
                    return;
                }
                fresh.price_reads.fetch_add(1, Ordering::Relaxed);
                let blocks = match ctx.reader.abilities().block_stats {
                    true => ctx.reader.block_prices(PRICE_BLOCKS).await.ok(),
                    false => None,
                };
                match blocks.as_deref().and_then(price_of_blocks) {
                    Some(price) => fresh.priced(Ok(price), true, Instant::now()),
                    None => {
                        let read = ctx.reader.priority_fees(&PRICE_PROBE).await;
                        let price = read.map(|fees| price_of_window(&fees));
                        fresh.priced(price, false, Instant::now());
                    }
                }
                timer.sleep(ctx.times.price_every).await;
            }
        });
        Ok(())
    }

    fn report(&self, ctx: &Ctx, out: &mut dyn Report) {
        let now = Instant::now();
        let held = *lock(&self.hash);
        let age =
            |at: Instant| i64::try_from(ms(now.saturating_duration_since(at))).unwrap_or(i64::MAX);
        out.gauge(
            "blockhash_age_ms",
            "Milliseconds since the blockhash held was taken; -1: none.",
            &[],
            held.map_or(-1, |h| age(h.at)),
        );
        out.gauge(
            "blockhash_blocks_left",
            "Blocks of the held blockhash's life left, at least, by the head and by the time since it was taken; under 100 it is not served. -1: none.",
            &[],
            held.map_or(-1, |h| {
                let left = h.left(ctx.store.head(), now, ctx.times.blockhash_most_age);
                i64::try_from(left).unwrap_or(i64::MAX)
            }),
        );
        for (from, word) in [(Came::Feed, "feed"), (Came::Node, "node")] {
            out.gauge(
                "blockhash_from",
                "1 for where the blockhash held came from: the feed's block meta or the node.",
                &[("from", word)],
                i64::from(held.is_some_and(|h| h.from == from)),
            );
        }
        out.counter(
            "blockhash_blocks_total",
            "Blockhashes taken from the feed's block meta.",
            &[],
            self.blocks.load(Ordering::Relaxed),
        );
        out.counter(
            "blockhash_dead_total",
            "Blockhashes dropped as the feed said their slot dead.",
            &[],
            self.dropped.load(Ordering::Relaxed),
        );
        out.counter(
            "blockhash_reads_total",
            "Blockhashes asked of the node.",
            &[],
            self.hash_reads.load(Ordering::Relaxed),
        );
        out.counter(
            "blockhash_reads_failed_total",
            "Blockhashes asked of the node that it did not answer.",
            &[],
            self.hash_failed.load(Ordering::Relaxed),
        );
        let read = *lock(&self.price);
        let price = price_at(read, now);
        out.gauge(
            "priority_micro_lamports_per_cu",
            "Micro-lamports a compute unit a build that delegates its priority fee is made with now.",
            &[],
            i64::try_from(price.micro_lamports).unwrap_or(i64::MAX),
        );
        for source in [Source::Chain, Source::Floor, Source::Ceiling] {
            out.gauge(
                "priority_source",
                "1 for what the price a build that delegates its fee is made with now is: the chain's, the floor or the ceiling.",
                &[("source", source.label())],
                i64::from(price.source == source),
            );
        }
        let by_blocks = self.price_by_blocks.load(Ordering::Acquire);
        for (from, word) in [(true, "blocks"), (false, "fees")] {
            out.gauge(
                "priority_read_from",
                "1 for what the chain's price last read was read from: the newest blocks' prices or the recent fees of a few accounts.",
                &[("from", word)],
                i64::from(read.is_some() && by_blocks == from),
            );
        }
        out.gauge(
            "priority_age_ms",
            "Milliseconds since the chain's price was last read; -1: never. Over 300 s the floor is served.",
            &[],
            read.map_or(-1, |(_, at)| age(at)),
        );
        out.counter(
            "priority_reads_total",
            "The chain's recent fees asked of the node.",
            &[],
            self.price_reads.load(Ordering::Relaxed),
        );
        out.counter(
            "priority_reads_failed_total",
            "The chain's recent fees asked of the node that it did not answer.",
            &[],
            self.price_failed.load(Ordering::Relaxed),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hash(last_valid: u64, slot: u64) -> Blockhash {
        Blockhash {
            hash: [1; 32],
            last_valid_block_height: last_valid,
            slot,
        }
    }

    /// **The constants of the design**: a hash read every 2 s, served with
    /// 100 blocks of its 150 left; the price read every 20 s, at its 75th
    /// percentile, served 300 s.
    #[test]
    fn the_constants_are_the_designs() {
        assert_eq!(BLOCKHASH_EVERY, Duration::from_secs(2));
        assert_eq!((BLOCKHASH_LIFE, BLOCKHASH_LEAST_LEFT), (150, 100));
        assert_eq!(PRICE_EVERY, Duration::from_secs(20));
        assert_eq!(PRICE_MOST_AGE, Duration::from_secs(300));
        assert_eq!(PRICE_PERCENTILE, 75);
        assert_eq!(BLOCKHASH_MOST_AGE, Duration::from_secs(20));
        assert_eq!(slots_in(BLOCKHASH_MOST_AGE, BLOCKHASH_MOST_AGE), 50);
        assert_eq!(slots_in(Duration::from_millis(400), BLOCKHASH_MOST_AGE), 1);
        assert_eq!(slots_in(Duration::from_millis(401), BLOCKHASH_MOST_AGE), 2);
    }

    /// **A blockhash with 100 blocks left is served, one with 99 is
    /// not**, counted in blocks: its own height, and a block for each slot
    /// the head moved past its slot.
    #[test]
    fn a_hash_with_99_blocks_left_is_not_served() {
        let most = BLOCKHASH_MOST_AGE;
        let fresh = Fresh::new();
        assert_eq!(fresh.blockhash(1_000, most), None, "none held");
        assert!(fresh.take(hash(10_150, 1_000), Came::Feed, 1_000));
        let left = |head| blocks_left(&hash(10_150, 1_000), 1_000, head, Duration::ZERO, most);
        assert_eq!(left(1_000), 150);
        assert_eq!(left(1_050), 100);
        assert_eq!(left(1_051), 99);
        assert_eq!(fresh.blockhash(1_050, most), Some(hash(10_150, 1_000)));
        assert_eq!(fresh.blockhash(1_051, most), None);
        // A head behind the hash's own slot takes no life from it.
        assert_eq!(fresh.blockhash(900, most), Some(hash(10_150, 1_000)));
        // Long dead.
        assert_eq!(left(5_000), 0);
    }

    /// **A hash ages by time too**: with a head that does not move, 50
    /// slots of its life go in [`BLOCKHASH_MOST_AGE`], and it is not served
    /// past it; the more of the two counts is taken.
    #[test]
    fn a_hash_is_not_served_past_its_time_whatever_the_head() {
        let most = BLOCKHASH_MOST_AGE;
        let h = hash(10_150, 1_000);
        let left = |head, age| blocks_left(&h, 1_000, head, age, most);
        assert_eq!(left(1_000, Duration::from_secs(20)), 100);
        assert_eq!(left(1_000, Duration::from_millis(20_001)), 99);
        assert_eq!(left(1_000, Duration::from_secs(60)), 0);
        // The head's count, where it is more.
        assert_eq!(left(1_040, Duration::from_secs(4)), 110);
        // The time's, where it is more.
        assert_eq!(left(1_005, Duration::from_secs(4)), 140);
        let fresh = Fresh::new();
        fresh.take(h, Came::Node, 1_000);
        lock(&fresh.hash).as_mut().expect("held").at -= Duration::from_millis(20_100);
        assert_eq!(fresh.blockhash(1_000, most), None, "past its time");
        assert_eq!(fresh.blockhash(1_000, Duration::from_secs(40)), Some(h));
    }

    /// **A hash from a node ahead of the feed is aged from where the feed
    /// was**: taken with the head 120 slots behind its slot, it is not
    /// served once the head moved 51 slots, though the head is still far
    /// behind the hash's own slot.
    #[test]
    fn a_hash_ahead_of_the_head_is_aged_from_the_head_then() {
        let most = BLOCKHASH_MOST_AGE;
        let ahead = hash(1_170, 1_120);
        assert_eq!(blocks_left(&ahead, 1_000, 1_050, Duration::ZERO, most), 100);
        assert_eq!(blocks_left(&ahead, 1_000, 1_051, Duration::ZERO, most), 99);
        // No head when it was taken: from its own slot.
        assert_eq!(blocks_left(&ahead, 0, 1_051, Duration::ZERO, most), 150);
        let fresh = Fresh::new();
        fresh.take(ahead, Came::Node, 1_000);
        assert_eq!(fresh.blockhash(1_050, most), Some(ahead));
        assert_eq!(fresh.blockhash(1_051, most), None);
    }

    /// **A hash whose slot is said dead is dropped**; a dead slot of
    /// another block drops nothing.
    #[test]
    fn a_hash_of_a_dead_slot_is_dropped() {
        let fresh = Fresh::new();
        let block = |slot, height| {
            Event::Block(dad_source::BlockSeen {
                slot,
                height,
                blockhash: [3; 32],
                unix_timestamp: None,
            })
        };
        let dead = |slot| {
            Event::Slot(dad_source::SlotSeen {
                slot,
                parent: None,
                status: SlotStatus::Dead,
            })
        };
        fresh.pushed(&block(1_004, 904));
        fresh.pushed(&dead(1_003));
        assert!(fresh.blockhash(1_004, BLOCKHASH_MOST_AGE).is_some());
        fresh.pushed(&dead(1_004));
        assert_eq!(fresh.blockhash(1_004, BLOCKHASH_MOST_AGE), None);
        // The main fork's block of the same height is taken again.
        fresh.pushed(&block(1_008, 904));
        assert_eq!(
            fresh.blockhash(1_008, BLOCKHASH_MOST_AGE).map(|h| h.slot),
            Some(1_008)
        );
    }

    /// **The blocks' price is their middle one's**, within the floor and the
    /// ceiling: a few blocks that pay a lot, or nothing, do not move it;
    /// no block says nothing.
    #[test]
    fn the_blocks_price_is_their_middle_ones() {
        assert_eq!(PRICE_BLOCKS, 150);
        let price = |prices: &[u64]| price_of_blocks(prices).map(|p| (p.micro_lamports, p.source));
        assert_eq!(price(&[]), None);
        assert_eq!(price(&[600_000]), Some((600_000, Source::Chain)));
        assert_eq!(
            price(&[1_000_000, 0, 596_491, 2_000_000_000, 243_169]),
            Some((596_491, Source::Chain))
        );
        // Of an even count, the higher of the middle two.
        assert_eq!(price(&[100_000, 200_000]), Some((200_000, Source::Chain)));
        assert_eq!(price(&[0, 0, 5_000]), Some((10_000, Source::Floor)));
        assert_eq!(
            price(&[2_000_000, 3_000_000]),
            Some((1_000_000, Source::Ceiling))
        );
    }

    /// **A failed read keeps the last price**, served as the chain's until
    /// it is 300 s old, then the floor.
    #[test]
    fn a_failed_read_keeps_the_last_price() {
        let fresh = Fresh::new();
        let t0 = Instant::now();
        fresh.priced(Ok(price_of_window(&[50_000; 150])), false, t0);
        fresh.priced(Err(ReadError::Timeout), true, t0 + Duration::from_secs(20));
        assert!(!fresh.price_by_blocks.load(Ordering::Relaxed));
        let held = *lock(&fresh.price);
        assert_eq!(fresh.price().source, Source::Chain);
        assert_eq!(
            price_at(held, t0 + Duration::from_secs(300)).micro_lamports,
            50_000
        );
        assert_eq!(
            price_at(held, t0 + Duration::from_secs(301)).source,
            Source::Floor
        );
        assert_eq!(fresh.price_failed.load(Ordering::Relaxed), 1);
    }

    /// **The newest blockhash is held**: one replaces it only with a later
    /// last valid height, or the same at a later slot, whoever gives it.
    #[test]
    fn only_a_later_blockhash_replaces_the_one_held() {
        let fresh = Fresh::new();
        assert!(fresh.take(hash(10_150, 1_000), Came::Node, 1_000));
        assert!(!fresh.take(hash(10_150, 1_000), Came::Feed, 1_000));
        assert!(!fresh.take(hash(10_150, 999), Came::Feed, 1_000));
        assert!(!fresh.take(hash(10_100, 990), Came::Feed, 1_000));
        assert!(fresh.take(hash(10_150, 1_001), Came::Feed, 1_001));
        assert!(fresh.take(hash(10_151, 1_002), Came::Node, 1_002));
        let held = lock(&fresh.hash).expect("held");
        assert_eq!((held.hash.slot, held.from), (1_002, Came::Node));
    }

    /// **The node is asked for a blockhash** on every turn where the feed
    /// gives no block meta; where it does, only once it gave no block for
    /// the period, counted from the start where none came yet.
    #[test]
    fn the_node_is_asked_only_while_the_feed_gives_no_block() {
        let every = Duration::from_secs(2);
        let mut fresh = Fresh::new();
        assert!(fresh.ask_node(every), "a feed with no block meta");
        let meta = Abilities {
            block_meta: true,
            ..Abilities::baseline()
        };
        fresh.feeds(&[meta]).expect("taken");
        assert!(!fresh.ask_node(every), "at the start, no block yet");
        fresh.born = Instant::now() - Duration::from_secs(3);
        assert!(fresh.ask_node(every), "3 s from the start, no block");
        let block = dad_source::BlockSeen {
            slot: 7,
            height: 5,
            blockhash: [2; 32],
            unix_timestamp: None,
        };
        fresh.pushed(&Event::Block(block));
        assert!(!fresh.ask_node(every), "a block now");
        assert_eq!(
            fresh
                .blockhash(7, BLOCKHASH_MOST_AGE)
                .map(|h| h.last_valid_block_height),
            Some(155)
        );
        fresh.born -= Duration::from_secs(2);
        assert!(fresh.ask_node(every), "the last block 2 s ago");
    }

    /// **No price read is the floor; one read is served 300 s, and at
    /// 301 s it is the floor again**, said `floor`.
    #[test]
    fn a_price_301_s_old_is_the_floor() {
        let t0 = Instant::now();
        let floor = Price {
            micro_lamports: 10_000,
            source: Source::Floor,
        };
        assert_eq!(price_at(None, t0), floor);
        let read = Price {
            micro_lamports: 50_000,
            source: Source::Chain,
        };
        assert_eq!(price_at(Some((read, t0)), t0), read);
        assert_eq!(
            price_at(Some((read, t0)), t0 + Duration::from_secs(300)),
            read
        );
        assert_eq!(
            price_at(Some((read, t0)), t0 + Duration::from_secs(301)),
            floor
        );
        assert_eq!(Fresh::new().price(), floor);
    }

    /// **The price of a window**: its 75th percentile, the zeros kept;
    /// the floor for an empty window, a window of zeros, or a percentile
    /// at the floor; the ceiling over it.
    #[test]
    fn the_price_of_a_window_is_its_75th_percentile_within_the_bounds() {
        let floor = (10_000, Source::Floor);
        let of = |fees: &[u64]| {
            let p = price_of_window(fees);
            (p.micro_lamports, p.source)
        };
        assert_eq!(of(&[]), floor);
        assert_eq!(of(&[0; 150]), floor);
        assert_eq!(of(&[10_000; 150]), floor);
        assert_eq!(of(&[50_000; 150]), (50_000, Source::Chain));
        // Five fees: place ceil(75 × 4 / 100) = 3 of the sorted window.
        assert_eq!(
            of(&[90_000, 0, 30_000, 20_000, 40_000]),
            (40_000, Source::Chain)
        );
        // Four fees: place ceil(75 × 3 / 100) = 3, the highest.
        assert_eq!(of(&[0, 0, 0, 70_000]), (70_000, Source::Chain));
        // A hundred and one: place 75 exactly.
        let window: Vec<u64> = (0..=100).map(|n| n * 1_000).collect();
        assert_eq!(of(&window), (75_000, Source::Chain));
        assert_eq!(
            of(&[0, 0, 5_000_000, 5_000_000]),
            (1_000_000, Source::Ceiling)
        );
        assert_eq!(of(&[1]), floor);
    }
}
