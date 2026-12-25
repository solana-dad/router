//! **The chain's facts the router keeps**: the feed's life, and the
//! watched inputs, the `Clock` and `Rent` sysvars.
//!
//! - **The feed**: each slot it pushes is noted as it is pushed. No slot
//!   for [`SILENT`] (from the moment the feed started, where none came
//!   yet: it starts once the index was told what a snapshot loaded, and
//!   until then the router is `store_cold`) is red `feed_silent`,
//!   whatever the feed's sessions do: a session dies by
//!   itself after a while with no slot and connects again, and a feed that
//!   comes back with slots is green at once. A feed that stops for good
//!   because the provider refused its subscription, even narrowed once, is
//!   red `feed_refused`, until a restart.
//! - **How far behind the chain the store is**: once the feed pushed no
//!   slot for [`BEHIND_ASK`], the node is asked for the `Clock` at each
//!   turn ([`CLOCK_EVERY`]), and the slot of its answer is the chain's as
//!   the node sees it. While the feed is quiet, readiness is red
//!   `store_behind` where that slot is more than [`BEHIND_MOST`] slots past
//!   the store's head (the newest slot the feed pushed) and the node moved
//!   since its first answer of the quiet (the chain goes on without the
//!   feed), or where the node stated none for [`BLIND`] and the feed none
//!   either: no quote is
//!   answered on prices more than a few slots old, whatever the feed's
//!   sessions do. A feed that pushes slots again is green at once; what the
//!   chain wrote meanwhile is a hole, repaired from the node (blocks, or
//!   reading again) as every hole is, its pools refused by name until read.
//!   A node that stays where it first answered (a chain that halts, or a
//!   node stuck at a slot) is not red here: `feed_silent` says it.
//! - **A feed that speaks, late**: slots still come, but of seconds or
//!   minutes ago (the writer cannot keep up, or the provider sends late).
//!   The node is asked for its slot every [`LATE_ASK`] whatever the feed
//!   does, and readiness is red `store_behind` where that slot is more than
//!   [`LATE_MOST`] past the store's head. Green once the head is back
//!   within it. A node that answers nothing says nothing of a feed that
//!   speaks.
//! - **The watched inputs** are the store's pinned rows, subscribed by
//!   key (the profile asks for them), and **read from the node at the
//!   start** until each is held, since the feed brings an account only
//!   when it is written and `Rent` hardly ever is. `clock_missing` is red
//!   while the store holds no `Clock` or one more than 256 slots behind
//!   the head ([`dad_store::Store::clock`]); `rent_unreadable` while the
//!   `Rent` held gives no rate ([`dad_store::Store::rent`]): legs that pay
//!   rent decline rather than overpay. After the start, **the node is
//!   asked for the `Clock` only while the slot the store's copy states is
//!   more than [`CLOCK_READ_BEHIND`] slots behind the head, and at most
//!   once every [`CLOCK_EVERY`]**: a feed that brings it every slot costs
//!   no read, and a node that answers an old clock is asked again at the
//!   next turn, however fresh its answer's own slot.
//!   Every read is posted to the writer, which puts it as it puts any
//!   read: never over a fresher write.
//!
//! The blockhash and the chain's price a build is made with are kept by
//! a task of their own ([`super::fresh`]). Not in this router yet: a feed
//! on standby, which a start refuses, since nothing would follow it.

use std::sync::atomic::{AtomicU64, AtomicU8, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use dad_api::{Code, ReadyView, Said};
use dad_ingest::{AccountWrite, Ask, Writer};
use dad_metrics::Report;
use dad_source::{Event, Feed, FeedError, Lane, Outcome, Tally};
use dad_store::{Got, Put};
use dad_token::address::{CLOCK_SYSVAR, RENT_SYSVAR};
use dad_venue::Address;

use crate::ctx::{Ctx, Task};
use crate::start::StartError;
use crate::threads::{Signal, Threads};

/// **No slot from the feed for this long is red `feed_silent`.**
pub const SILENT: Duration = Duration::from_secs(60);

/// **The node is asked for the `Clock` at most this often**, while the
/// store's copy is behind or the feed is quiet.
pub const CLOCK_EVERY: Duration = Duration::from_secs(1);

/// **A feed quiet this long has the node asked how far the chain is.**
pub const BEHIND_ASK: Duration = Duration::from_secs(1);

/// **A store more than this many slots behind the node's slot is red
/// `store_behind`**, while the feed is quiet: about 3 s of the chain.
pub const BEHIND_MOST: u64 = 8;

/// **No slot from the feed nor the node for this long is red
/// `store_behind`**: [`BEHIND_MOST`] slots at 400 ms, the slowest slot
/// the chain keeps.
pub const BLIND: Duration = Duration::from_millis(BEHIND_MOST * 400);

/// **The node is asked for its slot this often while the feed speaks.**
pub const LATE_ASK: Duration = Duration::from_secs(2);

/// **A store more than this many slots behind the node's slot is red
/// `store_behind`, slots coming from the feed or not**: about 5 s of the
/// chain at 200 ms a slot. More than [`BEHIND_MOST`]: a burst that the
/// writer works off in a second or two is no reason to refuse.
pub const LATE_MOST: u64 = 25;

/// **A `Clock` more than this many slots behind the head is read from
/// the node.**
pub const CLOCK_READ_BEHIND: u64 = 8;

/// The task of the chain's facts.
pub(crate) struct Chain {
    born: Instant,
    /// When the feed last pushed a slot, in milliseconds since `born`, plus
    /// one; 0: never.
    slot_at: AtomicU64,
    /// When the feed started, the same way; 0: not yet.
    fed_at: AtomicU64,
    /// The newest slot the node answered at, and when, the same way; and
    /// the first it answered at since the feed's last slot (0: none yet).
    node_slot: AtomicU64,
    node_at: AtomicU64,
    node_first: AtomicU64,
    /// The slot of the node's last answer, higher or not than those before:
    /// one wrong answer is gone at the next. 0: none yet.
    node_last: AtomicU64,
    /// Why the provider refused the feed for good.
    refused: Mutex<Option<String>>,
    /// The node asked for the `Clock` and for `Rent`, and the reads that
    /// failed.
    clock_reads: AtomicU64,
    rent_reads: AtomicU64,
    failed: AtomicU64,
    /// Whether the clock was held and fresh (1) and the rent gave a rate
    /// (2), at the last write of either: a change wakes readiness.
    inputs: AtomicU8,
    /// What wakes readiness, once the router is made.
    woken: OnceLock<Arc<Signal>>,
}

fn ms(d: Duration) -> u64 {
    u64::try_from(d.as_millis()).unwrap_or(u64::MAX)
}

/// **`feed_silent`**: red where the last slot (`None`: none since the
/// start) is `silent` or more ago, at `now`; how long, in milliseconds.
fn silent_for(last_slot_ms: Option<u64>, now_ms: u64, silent: Duration) -> Option<u64> {
    let quiet = now_ms.saturating_sub(last_slot_ms.unwrap_or(0));
    (quiet >= ms(silent)).then_some(quiet)
}

/// **`feed_silent` of the feed's life**: silent since the last slot
/// (`slot_at`), else since the feed started (`fed_at`), each in
/// milliseconds plus one, 0 for never; never before the feed started,
/// which waits for the index to be told what a snapshot loaded.
fn quiet_for(slot_at: u64, fed_at: u64, now_ms: u64, silent: Duration) -> Option<u64> {
    let since = if slot_at != 0 { slot_at } else { fed_at };
    (since != 0)
        .then(|| silent_for(Some(since - 1), now_ms, silent))
        .flatten()
}

/// **`store_behind`**, where the feed has been quiet for `quiet`
/// milliseconds (`None`: not started): the store's `head`, and the
/// node's newest slot with how long ago it was stated (`None`: never) and
/// the first it stated since the feed's last slot (0: none yet, and
/// nothing said of whether the chain goes on). Red while quiet
/// [`BEHIND_ASK`] or longer, where the node's slot is more than
/// [`BEHIND_MOST`] past the head and moved since that first answer (the
/// chain goes on without the feed), or where the node stated none for
/// `blind` and the feed was quiet as long; how far, said. A node that
/// stays where it was is a chain that stopped, or one that agrees with
/// nothing: `feed_silent` says the rest.
fn behind(
    quiet: Option<u64>,
    head: u64,
    node: Option<(u64, u64)>,
    first: u64,
    ask: Duration,
    blind: Duration,
) -> Option<String> {
    let quiet = quiet.filter(|q| *q >= ms(ask))?;
    match node.filter(|(_, age)| *age < ms(blind)) {
        Some((slot, _))
            if slot > head.saturating_add(BEHIND_MOST) && first != 0 && slot > first =>
        {
            Some(format!(
                "{} slots: the store at slot {head}, the node at {slot}",
                slot - head
            ))
        }
        Some(_) => None,
        None if quiet >= ms(blind) => Some(format!(
            "no slot from the feed for {quiet} ms, none from the node"
        )),
        None => None,
    }
}

/// **`store_behind` while slots still come**: the store's `head` more than
/// [`LATE_MOST`] slots behind `node`, the slot of the node's last answer (0:
/// none yet). However old that answer: the chain is no nearer since. Never
/// before a head: `store_cold` says that.
fn late(head: u64, node: u64) -> Option<String> {
    (head != 0 && node > head.saturating_add(LATE_MOST)).then(|| {
        format!(
            "{} slots: the store at slot {head}, the node at {node}",
            node - head
        )
    })
}

/// **Whether the node is asked for the `Clock`**: none held, or a copy
/// whose own slot (`stated`) is more than [`CLOCK_READ_BEHIND`] slots
/// behind the head; never one behind no head.
fn clock_behind(head: u64, stated: Option<u64>) -> bool {
    stated.is_none_or(|slot| head != 0 && head.saturating_sub(slot) > CLOCK_READ_BEHIND)
}

/// The slot the store's `Clock` states of itself, where it holds one that
/// reads.
fn clock_slot(ctx: &Ctx) -> Option<u64> {
    match ctx.store.get(&CLOCK_SYSVAR) {
        Got::Present(a, _, _) => Some(u64::from_le_bytes(a.data.get(..8)?.try_into().ok()?)),
        _ => None,
    }
}

/// The slot of the store's copy of `key`, where it holds one.
fn held(ctx: &Ctx, key: &Address) -> Option<u64> {
    match ctx.store.get(key) {
        Got::Present(_, slot, _) => Some(slot),
        _ => None,
    }
}

impl Chain {
    pub fn new() -> Chain {
        Chain {
            born: Instant::now(),
            slot_at: AtomicU64::new(0),
            fed_at: AtomicU64::new(0),
            node_slot: AtomicU64::new(0),
            node_at: AtomicU64::new(0),
            node_first: AtomicU64::new(0),
            node_last: AtomicU64::new(0),
            refused: Mutex::new(None),
            clock_reads: AtomicU64::new(0),
            rent_reads: AtomicU64::new(0),
            failed: AtomicU64::new(0),
            inputs: AtomicU8::new(0),
            woken: OnceLock::new(),
        }
    }

    /// The feed on standby, if one is given.
    pub fn standby(&self, feed: Option<Box<dyn Feed>>) -> Result<(), StartError> {
        match feed {
            None => Ok(()),
            Some(_) => Err(StartError::Unsupported(
                "a feed on standby is not followed by this router yet: give it one feed",
            )),
        }
    }

    fn now_ms(&self) -> u64 {
        ms(self.born.elapsed())
    }

    /// How long the feed has pushed no slot, in milliseconds: since the
    /// last, else since it started; `None` before it started.
    fn quiet(&self) -> Option<u64> {
        let since = match self.slot_at.load(Ordering::Acquire) {
            0 => self.fed_at.load(Ordering::Acquire),
            at => at,
        };
        (since != 0).then(|| self.now_ms().saturating_sub(since - 1))
    }

    /// The node's newest slot and how long ago it was stated.
    fn node(&self) -> Option<(u64, u64)> {
        match self.node_at.load(Ordering::Acquire) {
            0 => None,
            at => Some((
                self.node_slot.load(Ordering::Acquire),
                self.now_ms().saturating_sub(at - 1),
            )),
        }
    }

    /// Reads `keys` from the node and, where `put`, posts what it answers
    /// to the writer; else its slot alone is kept, and the `Clock` stays the
    /// feed's. Whether it answered.
    async fn read(&self, ctx: &Ctx, keys: &[Address], put: bool) -> bool {
        for key in keys {
            let asked = if *key == CLOCK_SYSVAR {
                &self.clock_reads
            } else {
                &self.rent_reads
            };
            asked.fetch_add(1, Ordering::Relaxed);
        }
        match ctx.reader.accounts(keys, Lane::Background).await {
            Ok(reads) => {
                if let Some(slot) = reads.iter().map(|r| r.slot).max() {
                    let _ = self.node_first.compare_exchange(
                        0,
                        slot,
                        Ordering::AcqRel,
                        Ordering::Acquire,
                    );
                    self.node_slot.fetch_max(slot, Ordering::AcqRel);
                    self.node_last.store(slot, Ordering::Release);
                    self.node_at
                        .store(self.now_ms().saturating_add(1), Ordering::Release);
                    // How far behind the store is may have changed.
                    if let Some(signal) = self.woken.get() {
                        signal.give();
                    }
                }
                if put {
                    ctx.poster.post(Ask::Read(reads));
                }
                true
            }
            Err(_) => {
                self.failed.fetch_add(1, Ordering::Relaxed);
                false
            }
        }
    }
}

impl Task for Chain {
    /// Before the writer's loop: what wakes readiness, for the first
    /// write of a watched input.
    fn load(&self, ctx: &Ctx, _w: &mut Writer<'_>) {
        let _ = self.woken.set(ctx.ready.signal.clone());
    }

    fn pushed(&self, e: &Event) {
        if let Event::Slot(_) = e {
            self.slot_at
                .store(self.now_ms().saturating_add(1), Ordering::Release);
            self.node_first.store(0, Ordering::Release);
        }
    }

    /// A write of a watched input that turns its red on or off wakes
    /// readiness at once.
    fn written(&self, w: &mut Writer<'_>, _put: &Put, write: &AccountWrite) {
        if write.key != CLOCK_SYSVAR && write.key != RENT_SYSVAR {
            return;
        }
        let store = w.store();
        let now = u8::from(store.clock().is_some()) | u8::from(store.rent().is_ok()) << 1;
        if self.inputs.swap(now, Ordering::AcqRel) != now {
            if let Some(signal) = self.woken.get() {
                signal.give();
            }
        }
    }

    fn feed_started(&self) {
        self.fed_at
            .store(self.now_ms().saturating_add(1), Ordering::Release);
    }

    fn feed_ended(&self, ended: &Result<(), FeedError>) {
        if let Err(FeedError::Refused(why)) = ended {
            *self.refused.lock().unwrap_or_else(PoisonError::into_inner) = Some(why.clone());
        }
    }

    /// The watched inputs read from the start: `Rent` until it is held,
    /// the `Clock` while none is held or the one held is behind; else the
    /// node's slot alone, every [`LATE_ASK`]. A turn every [`CLOCK_EVERY`],
    /// longer after a failure.
    fn spawn(&self, ctx: &Arc<Ctx>, threads: &Threads) -> Result<(), StartError> {
        let (task, timer) = (ctx.clone(), threads.timer());
        threads.task(async move {
            let ctx = task;
            let chain = &ctx.tasks.chain;
            let mut failures = 0;
            loop {
                if ctx.stop.is_stopped() {
                    return;
                }
                let mut wanted = Vec::with_capacity(2);
                if held(&ctx, &RENT_SYSVAR).is_none() {
                    wanted.push(RENT_SYSVAR);
                }
                let quiet = chain.quiet().is_some_and(|q| q >= ms(ctx.times.behind_ask));
                if quiet || clock_behind(ctx.store.head(), clock_slot(&ctx)) {
                    wanted.push(CLOCK_SYSVAR);
                }
                let put = !wanted.is_empty();
                let due = |(_, age): (u64, u64)| age >= ms(ctx.times.late_ask);
                if !put && chain.node().is_none_or(due) {
                    wanted.push(CLOCK_SYSVAR);
                }
                let mut wait = ctx.times.clock_every;
                if !wanted.is_empty() {
                    if chain.read(&ctx, &wanted, put).await {
                        failures = 0;
                    } else {
                        failures += 1;
                        wait = wait.max(ctx.times.backoff(failures));
                    }
                }
                // The writer puts a read before the next look.
                timer.sleep(wait).await;
            }
        });
        Ok(())
    }

    fn said(&self, ctx: &Ctx, view: &mut ReadyView) {
        let quiet = quiet_for(
            self.slot_at.load(Ordering::Acquire),
            self.fed_at.load(Ordering::Acquire),
            self.now_ms(),
            ctx.times.silent,
        );
        if let Some(quiet) = quiet {
            view.reds.push(Said {
                code: Code::FeedSilent,
                name: None,
                detail: format!("for {} s", quiet / 1_000),
            });
        }
        let behind = behind(
            self.quiet(),
            ctx.store.head(),
            self.node(),
            self.node_first.load(Ordering::Acquire),
            ctx.times.behind_ask,
            ctx.times.blind,
        )
        .or_else(|| late(ctx.store.head(), self.node_last.load(Ordering::Acquire)));
        if let Some(detail) = behind {
            view.reds.push(Said {
                code: Code::StoreBehind,
                name: None,
                detail,
            });
        }
        if let Some(why) = self
            .refused
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_ref()
        {
            view.reds.push(Said {
                code: Code::FeedRefused,
                name: None,
                detail: why.clone(),
            });
        }
        if ctx.store.clock().is_none() {
            let detail = match clock_slot(ctx) {
                Some(slot) => format!(
                    "the clock held is of slot {slot}, the head {}",
                    ctx.store.head()
                ),
                None => "no clock held".to_string(),
            };
            view.reds.push(Said {
                code: Code::ClockMissing,
                name: None,
                detail,
            });
        }
        if let Err(no) = ctx.store.rent() {
            view.reds.push(Said {
                code: Code::RentUnreadable,
                name: None,
                detail: no.reason().to_string(),
            });
        }
    }

    fn report(&self, ctx: &Ctx, out: &mut dyn Report) {
        let quiet = match self.slot_at.load(Ordering::Acquire) {
            0 => -1,
            at => i64::try_from(self.now_ms().saturating_sub(at - 1)).unwrap_or(i64::MAX),
        };
        out.gauge(
            "feed_slot_age_ms",
            "Milliseconds since the feed last pushed a slot; -1: none since the start.",
            &[],
            quiet,
        );
        for (input, n) in [("clock", &self.clock_reads), ("rent", &self.rent_reads)] {
            out.counter(
                "watched_reads_total",
                "Watched inputs asked of the node.",
                &[("input", input)],
                n.load(Ordering::Relaxed),
            );
        }
        out.counter(
            "watched_reads_failed_total",
            "Reads of the watched inputs the node did not answer.",
            &[],
            self.failed.load(Ordering::Relaxed),
        );
        if let Some(tally) = ctx.reader.tally() {
            reader_report(&tally, out);
        }
    }
}

/// **What the reader counted of its calls to the node**: an endpoint that
/// refuses, cuts or limits every call shows here, where readiness says only
/// what is not read yet.
fn reader_report(tally: &Tally, out: &mut dyn Report) {
    for lane in Lane::ALL {
        for outcome in Outcome::ALL {
            out.counter(
                "reader_calls_total",
                "Calls the reader made to the node, by lane and by how each ended.",
                &[("lane", lane.word()), ("outcome", outcome.word())],
                tally.calls(lane, outcome),
            );
        }
    }
    out.counter(
        "reader_limited_wait_ms_total",
        "Milliseconds the node's limited answers asked the reader to wait, all told.",
        &[],
        tally.limited_wait_ms,
    );
    out.counter(
        "reader_splits_total",
        "Blocks of accounts the node refused whole, or answered unread, asked again in pieces.",
        &[],
        tally.split,
    );
    out.gauge(
        "reader_last_refusal_code",
        "The code of the node's last refusal; 0: none since the start.",
        &[],
        tally.last_refusal,
    );
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    /// **The reader's tally is reported** by lane and outcome, with its
    /// waits, its splits and the code of its last refusal.
    #[test]
    fn the_readers_tally_is_reported() {
        let mut tally = Tally::default();
        tally.calls[1][0] = 25;
        tally.calls[1][2] = 4;
        tally.calls[0][6] = 3;
        tally.split = 4;
        tally.limited_wait_ms = 1_500;
        tally.last_refusal = -32_054;
        let mut text = dad_metrics::Text::new("dad_router_");
        reader_report(&tally, &mut text);
        let text = text.finish().expect("the report");
        for line in [
            "dad_router_reader_calls_total{lane=\"background\",outcome=\"answered\"} 25",
            "dad_router_reader_calls_total{lane=\"background\",outcome=\"too_large\"} 4",
            "dad_router_reader_calls_total{lane=\"immediate\",outcome=\"busy\"} 3",
            "dad_router_reader_calls_total{lane=\"immediate\",outcome=\"limited\"} 0",
            "dad_router_reader_limited_wait_ms_total 1500",
            "dad_router_reader_splits_total 4",
            "dad_router_reader_last_refusal_code -32054",
        ] {
            assert!(text.lines().any(|l| l == line), "{line}\n{text}");
        }
    }

    /// **`store_behind` at its constants**: green while the feed was quiet
    /// under a second, or the node is at most 8 slots past the store's
    /// head; red at 9 where the node moved since its first answer of the
    /// quiet, and where neither the feed nor the node stated a slot for
    /// 3.2 s; green where the node stays where it first answered (a chain
    /// that stopped, a world that agrees with nothing) or at the head.
    /// Red without the rule: a feed silent for a minute served quotes on
    /// its last prices all along.
    #[test]
    fn store_behind_is_red_more_than_8_slots_behind_a_node_that_moves() {
        let b = |quiet, node, first| behind(quiet, 1_000, node, first, BEHIND_ASK, BLIND);
        assert_eq!(b(None, Some((2_000, 0)), 1_001), None);
        assert_eq!(b(Some(999), Some((2_000, 0)), 1_001), None);
        assert_eq!(b(Some(1_000), Some((1_008, 0)), 1_001), None);
        assert_eq!(
            b(Some(1_000), Some((1_009, 0)), 1_003).as_deref(),
            Some("9 slots: the store at slot 1000, the node at 1009")
        );
        assert_eq!(b(Some(5_000), Some((5_000, 0)), 5_000), None);
        assert!(b(Some(5_000), Some((5_001, 0)), 5_000).is_some());
        // No answer yet in this quiet: one from before it says nothing of
        // whether the chain goes on.
        assert_eq!(b(Some(1_000), Some((5_000, 500)), 0), None);
        assert_eq!(b(Some(3_199), None, 0), None);
        assert!(b(Some(3_200), None, 0).is_some());
        assert!(b(Some(60_000), Some((1_009, 3_200)), 1_001).is_some());
        assert_eq!(b(Some(60_000), Some((1_000, 10)), 1_000), None);
        assert_eq!(
            (BEHIND_ASK, BLIND),
            (Duration::from_secs(1), Duration::from_millis(3_200))
        );
    }

    /// **`store_behind` while slots still come**: green at 25 slots behind
    /// the node's last answer, red at 26; nothing before a head or before
    /// the node answered. Red without the rule: a writer that
    /// cannot keep up is ready on prices of long ago.
    #[test]
    fn a_store_is_late_more_than_25_slots_behind_the_node() {
        assert_eq!(late(1_000, 1_025), None);
        assert_eq!(
            late(1_000, 1_026).as_deref(),
            Some("26 slots: the store at slot 1000, the node at 1026")
        );
        assert_eq!(late(1_000, 0), None);
        assert_eq!(late(0, 5_000), None);
        assert_eq!(late(2_000, 1_000), None);
        assert_eq!(LATE_ASK, Duration::from_secs(2));
    }

    /// The feed is said silent from the moment it started, not from the
    /// router's start: a snapshot's pass, before the feed runs, may take
    /// longer than the silence it is given.
    #[test]
    fn the_feed_is_not_silent_before_it_started() {
        // Not started, for as long as the start takes.
        assert_eq!(quiet_for(0, 0, 600_000, SILENT), None);
        // Started at 90 s: red 60 s later, not before.
        assert_eq!(quiet_for(0, 90_001, 149_999, SILENT), None);
        assert_eq!(quiet_for(0, 90_001, 150_000, SILENT), Some(60_000));
        // A slot since: counted from it.
        assert_eq!(quiet_for(100_001, 90_001, 150_000, SILENT), None);
        assert_eq!(quiet_for(100_001, 90_001, 160_000, SILENT), Some(60_000));
    }

    /// **`feed_silent` both ways at its constant**: green 59.999 s after
    /// the last slot, red at 60 s; with no slot since the start, the start
    /// counts as the last.
    #[test]
    fn feed_silent_is_red_at_60_s_with_no_slot_and_not_before() {
        assert_eq!(silent_for(Some(1_000), 60_999, SILENT), None);
        assert_eq!(silent_for(Some(1_000), 61_000, SILENT), Some(60_000));
        assert_eq!(silent_for(None, 59_999, SILENT), None);
        assert_eq!(silent_for(None, 60_000, SILENT), Some(60_000));
        assert_eq!(SILENT, Duration::from_secs(60));
    }

    /// **The clock is asked of the node only while the slot the store's
    /// copy states is more than 8 slots behind the head**, or none is held
    /// (from the start, before a head); a copy is never behind no head.
    #[test]
    fn the_clock_is_read_only_more_than_8_slots_behind() {
        assert!(!clock_behind(1_000, Some(992)));
        assert!(clock_behind(1_000, Some(991)));
        assert!(clock_behind(1_000, None));
        assert!(clock_behind(0, None));
        assert!(!clock_behind(0, Some(5)));
        assert!(!clock_behind(1_000, Some(2_000)));
    }
}
