//! **The loop**: what it does with each event of the feed of record and
//! each thing posted, and the thread it runs on.

use std::collections::{BTreeSet, VecDeque};
use std::sync::mpsc;
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use dad_source::{
    AccountWrite, BalanceWrite, Event, Gap, GapCause, Read, SlotStatus, Stop, Why, WriteOrder,
};
use dad_store::{Got, Origin, Put, Store, Writer, AHEAD};

use crate::api::{Ask, Follower, Stopped, SWEEP_ROWS};
use crate::inbox::Inbox;
use crate::journal::Journal;
use crate::queue::{Bell, Queue};
use crate::repair::{Answered, Plan, SETTLED};
use crate::supply::Supplied;

/// How long the loop sleeps at most with nothing to take, before it looks
/// at the standby, the repairs and the stop again. Anything given to a
/// lane wakes it at once.
const IDLE: Duration = Duration::from_millis(5);

/// Events between two looks at the repairs while the feed is busy.
const LOOK_EVERY: u32 = 256;

/// The slots of the node's answers remembered ([`Loop::hole`]): more than
/// a hole is told behind the answers.
const READ_SLOTS: usize = 256;

/// **The name of the writer's thread** ([`spawn`]).
pub const THREAD: &str = "dad-writer";

/// The loop's state between two events.
pub(crate) struct Loop {
    /// What changed since the last boundary: the slot and cause of what
    /// was written, or, with no cause, a moment to publish (the coverage
    /// or the head moved).
    pub pending: Option<(u64, Option<[u8; 8]>)>,
    pub inbox: Inbox,
    pub stopped: Stopped,
    queue: Queue,
    bell: Arc<Bell>,
    journal: Journal,
    plan: Plan,
    /// The supplies of mints the feed's transactions moved
    /// ([`crate::supply`]).
    supplied: Supplied,
    /// What the feed wrote that the store did not take: refused as older,
    /// or of a slot the chain left. Put again when the chain is seen to
    /// leave a fork, or come back to one ([`Loop::put_held_back`]).
    held_back: VecDeque<HeldBack>,
    /// The highest slot confirmed, and the highest the feed wrote.
    confirmed: u64,
    written: Option<u64>,
    /// The highest slot a write or a balance of the feed came of, before
    /// the event at hand.
    came: u64,
    /// The slots a node's answer put was of, the last [`READ_SLOTS`].
    read: BTreeSet<u64>,
    /// The last slot of the latest hole.
    ended: u64,
    record: usize,
    since_look: u32,
    /// When a boundary last gave the inbox its slice
    /// ([`crate::INBOX_SLICE`]).
    pub(crate) last_slice: Instant,
}

impl Loop {
    fn new(queue: Queue, inbox: Inbox) -> Loop {
        inbox.shared.ring_on(queue.bell.clone());
        let mut plan = Plan::new(inbox.desk.clone(), queue.abilities.blocks);
        plan.lost.mints_streamed = queue.mints;
        Loop {
            pending: None,
            stopped: Stopped::default(),
            bell: queue.bell.clone(),
            record: queue.standby.as_ref().map_or(0, |s| s.switch.record()),
            queue,
            inbox,
            journal: Journal::default(),
            plan,
            supplied: Supplied::default(),
            held_back: VecDeque::new(),
            confirmed: 0,
            written: None,
            came: 0,
            read: BTreeSet::new(),
            ended: 0,
            since_look: 0,
            last_slice: Instant::now(),
        }
    }

    /// The head, where the slot lane showed one.
    fn head(w: &Writer<'_>) -> Option<u64> {
        Some(w.store().head()).filter(|h| *h != 0)
    }

    /// **The slot the store takes a write of `slot` at**: the head's where
    /// it is more than [`AHEAD`] past it. The journal, the holes (the
    /// loop's own and those a feed or the queue says) and the lost writes
    /// speak of that slot: one write far past the head moves none of them
    /// there. Before the slot lane's first word there is no head, and a
    /// slot is taken as it is, as the store takes it: a far slot on the
    /// very first write still moves the coverage there.
    fn taken(w: &Writer<'_>, slot: u64) -> u64 {
        match Loop::head(w) {
            Some(head) if slot > head.saturating_add(AHEAD) => head,
            _ => slot,
        }
    }

    /// Whether the feed of record has events waiting, and whether so many
    /// that the writer is behind it ([`crate::queue::BEHIND_AT`]).
    pub(crate) fn feed_waits(&self) -> (bool, bool) {
        let held = self.queue.lanes[self.record].held();
        (held.is_some(), held.is_some_and(|b| b > self.queue.behind))
    }

    /// Whether what the feed of record has waiting is enough for the writer
    /// to pass over boundaries ([`crate::queue::LATE_AT`]).
    pub(crate) fn late(&self) -> bool {
        let held = self.queue.lanes[self.record].held();
        held.is_some_and(|b| b > self.queue.late)
    }

    /// The next event of the feed of record: `Err(true)` where none is
    /// left and none will come from any feed.
    fn take(&mut self) -> Result<Event, bool> {
        match self.queue.lanes[self.record].take() {
            Ok(e) => Ok(e),
            Err(closed) => Err(closed && self.queue.lanes.iter().all(|l| l.closed())),
        }
    }

    pub(crate) fn write<F: Follower>(
        &mut self,
        w: &mut Writer<'_>,
        f: &mut F,
        write: AccountWrite,
        o: Origin,
    ) -> Put {
        let role = f.role(&write);
        let store = w.store();
        // Room first: what the store holds is under its bound when the
        // follower is told.
        let put = w.put_room(write.clone(), role, o, &mut |victim| {
            f.forget(store, victim)
        });
        f.written(w, &put, &write);
        put
    }

    /// **A hole**: noted in the store, its repair planned, and a moment to
    /// publish.
    ///
    /// Its last slot may lack writes too ([`Gap::slots`]). Where the feed
    /// gave writes of that slot before the hole was told, what they left may
    /// lack those lost after them: the store follows the chain from the slot
    /// after it. Else every write held of that slot comes after the hole; so
    /// does it where a slot's parent never came, which is seen at the slot's
    /// end, once its writes came. A node's answer of that slot may lack them
    /// whatever the cause, as the node may have been running it still: one
    /// put before the hole was told moves the store past the slot too, one
    /// put later is taken below it ([`Loop::whole_at`]).
    fn hole(&mut self, w: &mut Writer<'_>, g: &Gap, reread: bool) {
        let begun = g.cause != GapCause::ParentMissing && self.came >= g.resume;
        let begun = begun || self.read.contains(&g.resume);
        self.ended = self.ended.max(g.resume);
        w.gap(&Gap {
            resume: g.resume.saturating_add(u64::from(begun)),
            ..*g
        });
        if let Some(at) = GapCause::ALL.iter().position(|c| *c == g.cause) {
            self.plan.report.gaps[at] += 1;
        }
        self.plan.hole(g, w.store(), reread);
        self.moment(g.resume);
        self.look(w);
    }

    /// **A node's answer, at the slot it is whole to**: while a hole is
    /// repaired, the one before its own where that is the hole's last slot.
    /// The node may have been running that slot still, and what it wrote
    /// after the answer the feed may have lost: the answer is below the
    /// hole's end, and read again. Of any later slot the feed gives what the
    /// answer lacks.
    fn whole_at(&mut self, w: &Writer<'_>, read: &mut Read) {
        let repairing = w.store().coverage().repairing();
        if repairing && read.slot != 0 && read.slot == self.ended {
            read.slot -= 1;
        }
        self.read.insert(read.slot);
        if self.read.len() > READ_SLOTS {
            self.read.pop_first();
        }
    }

    /// **A slot the chain left**: its writes unverified and read again,
    /// planned; the repair is looked at by the caller, once what was held
    /// back is put.
    fn leave(&mut self, w: &mut Writer<'_>, slot: u64) {
        let fate = self.journal.fate(slot);
        if !self.plan.dead(slot, fate, w.store()) {
            return;
        }
        if !w.dead(slot) {
            // As many slots as the journal holds wait to be read: a hole
            // of this one, read again with what is held below it.
            let g = Gap {
                last: slot.saturating_sub(1),
                resume: slot.saturating_add(1),
                cause: GapCause::ParentMissing,
            };
            self.hole(w, &g, true);
        }
        self.moment(slot);
    }

    pub(crate) fn event<F: Follower>(&mut self, w: &mut Writer<'_>, f: &mut F, e: Event) {
        self.stopped.events += 1;
        match e {
            Event::Account(write) => {
                let (slot, cause) = (write.slot, write.cause);
                self.part(w, f, slot, cause);
                let at = Loop::taken(w, slot);
                if let Some(g) = self.journal.tip(at, true) {
                    self.hole(w, &g, false);
                }
                if self.journal.is_gone(slot) {
                    self.plan.report.fork_writes_late += 1;
                } else if w.store().is_left(slot) || self.journal.is_off(slot) {
                    self.hold_back(HeldBack::Write(write));
                } else {
                    let put = self.write(w, f, write.clone(), Origin::Feed);
                    match (put, put.row()) {
                        (Put::Older(_), _) => self.hold_back(HeldBack::Write(write)),
                        (_, Some(row)) if put.changed() => self.journal.wrote(at, row),
                        _ => {}
                    }
                }
                self.written = Some(self.written.map_or(at, |s| s.max(at)));
                self.came = self.came.max(at);
                self.pending = Some((slot, cause));
            }
            Event::Transaction(tx) => {
                let mut cause = [0u8; 8];
                cause.copy_from_slice(&tx.signature[..8]);
                self.part(w, f, tx.slot, Some(cause));
                let at = Loop::taken(w, tx.slot);
                if let Some(g) = self.journal.tip(at, true) {
                    self.hole(w, &g, false);
                }
                // Its place first: the writes it made that come after it
                // are put at it, against the balances of the slot.
                w.place(cause, tx.slot, tx.index);
                self.came = self.came.max(at);
                for b in &tx.balances {
                    if self.journal.is_gone(b.slot) {
                        self.plan.report.fork_writes_late += 1;
                    } else if w.store().is_left(b.slot)
                        || self.journal.is_off(b.slot)
                        || matches!(w.put_balance(b), Put::Older(_))
                    {
                        self.hold_back(HeldBack::Balance(*b));
                    }
                }
                // The supplies it moved, which no feed streams.
                for write in self.supplied.writes(&tx, w.store()) {
                    let put = self.write(w, f, write, Origin::Feed);
                    if let (true, Some(row)) = (put.changed(), put.row()) {
                        self.journal.wrote(at, row);
                    }
                }
                f.transaction(w, &tx);
                let plan = &mut self.plan;
                plan.lost
                    .transaction(&tx, at, w.store(), &*f, &mut plan.report);
                self.pending = Some((tx.slot, Some(cause)));
            }
            // The slot lane's news never splits a transaction: the next
            // write of another slot does. A head moved with nothing
            // pending is a moment to publish.
            Event::Slot(s) => {
                if s.status == SlotStatus::Processed {
                    if let Some(g) = self.journal.tip(s.slot, false) {
                        self.hole(w, &g, false);
                    }
                }
                let news = self.journal.slot(&s);
                if let Some(g) = news.missing {
                    self.hole(w, &g, false);
                }
                // Alive again first: what it wrote, held back while it was
                // left, is put with the rest below.
                for slot in &news.alive {
                    self.plan.report.forks_alive += 1;
                    self.plan.revive(*slot);
                    w.alive(*slot);
                }
                let moved = !news.left.is_empty() || !news.alive.is_empty();
                for slot in news.left {
                    match s.status {
                        SlotStatus::Dead => self.plan.report.dead_slots += 1,
                        SlotStatus::Processed => self.plan.report.forks_at_tip += 1,
                        _ => self.plan.report.forks += 1,
                    }
                    self.leave(w, slot);
                }
                // The fork taken put before the repair reads what is left.
                if moved {
                    self.put_held_back(w, f);
                    self.look(w);
                }
                match s.status {
                    SlotStatus::Dead => {}
                    SlotStatus::Confirmed | SlotStatus::Finalized => {
                        self.confirmed = self.confirmed.max(s.slot);
                        self.seen_slot();
                    }
                    SlotStatus::Processed => self.seen_slot(),
                }
                let verdict = w.slot(&s);
                if verdict.advanced {
                    let plan = &mut self.plan;
                    plan.lost.judge(verdict.head, w.store(), &mut plan.report);
                    self.settle(w, verdict.head);
                    self.journal.trim(verdict.head);
                    self.moment(s.slot);
                }
            }
            Event::Block(_) => {}
            // A hole the feed says splits nothing: a transaction pending
            // stays pending, and its own boundary carries the coverage the
            // hole moved. With nothing pending, the coverage moved is a
            // moment of its own, told at the next boundary.
            // Its end is the slot the store takes a write of it at: a feed
            // that says a hole before the write ending it says the write's
            // own slot, which may be far past the head.
            Event::Gap(g) => {
                let resume = Loop::taken(w, g.resume);
                let g = Gap {
                    last: g.last.min(resume),
                    resume,
                    cause: g.cause,
                };
                if let Some(g) = self.journal.said(&g) {
                    self.hole(w, &g, false);
                }
            }
            Event::Opened(o) => {
                self.boundary(w, f);
                // Before the slot lane's first word, a snapshot loaded whole
                // says where the store is known to follow the chain from:
                // the start's hole begins there, not at slot 0.
                let head = Loop::head(w).or_else(|| w.store().resume_from());
                self.journal.opened(&o, head);
            }
            Event::Closed(why) => {
                self.boundary(w, f);
                let head = Loop::head(w);
                self.journal.closed(why, head, self.written);
                if let (Some(head), true) = (head, why != Why::Stopped) {
                    self.plan.closed(head);
                }
            }
        }
    }

    /// **Tells the store the slot it follows the chain whole to**, for a
    /// save to write: the highest confirmed (or [`SETTLED`] slots behind
    /// the head where the provider says none), below the least write
    /// judged missed and not read yet.
    fn settle(&self, w: &mut Writer<'_>, head: u64) {
        let confirmed = match self.confirmed {
            0 => head.saturating_sub(SETTLED),
            c => c.min(head),
        };
        let settled = match self.plan.lost.missed_from() {
            Some(slot) => confirmed.min(slot.saturating_sub(1)),
            None => confirmed,
        };
        w.settled(settled);
    }

    /// The feed of record gave a slot.
    fn seen_slot(&mut self) {
        if let Some(standby) = self.queue.standby.as_mut() {
            standby.record_at = Instant::now();
        }
    }

    /// An ask, applied with nothing pending, and its boundary.
    pub(crate) fn ask<F: Follower>(&mut self, w: &mut Writer<'_>, f: &mut F, ask: Ask) {
        self.stopped.asks += 1;
        match ask {
            Ask::Read(reads) => {
                // An account read not on chain no later than the end of the last
                // hole in the feed is no absence: made in the hole, it was
                // not fed, and the hole's repair, done, read again only
                // what the store held. That end as it is now, where the
                // read is applied (whoever judged the read may have seen
                // an earlier one): such a read is not put, and the key is
                // read again from a node past the end.
                let from = w.store().coverage().read_from();
                for mut read in reads {
                    self.whole_at(w, &mut read);
                    if read.account.is_none() && read.slot < from {
                        continue;
                    }
                    let (key, slot) = (read.key, read.slot);
                    let put = self.write(w, f, as_write(read), Origin::Read);
                    if put.changed() {
                        self.plan.put_below(key, slot);
                    }
                }
            }
            Ask::Opened(work) => work(w, f),
            Ask::Answer(answer) => {
                let (job, mut answered) = answer.parts();
                let lost = self.plan.reads_lost(job);
                // A read below a hole's end, of a lost write or a dead slot
                // as of the hole's own, is read again by the repair.
                if let Answered::Reads(reads) = &mut answered {
                    for read in reads {
                        self.whole_at(w, read);
                        // A lost write read as the store held it: the
                        // transaction passed the account writable and left
                        // it as it was, and no feed streams such an
                        // account. Not a write the feed lost.
                        if lost && holds(w.store(), read) {
                            self.plan.report.lost_unchanged += 1;
                        }
                        let put = self.write(w, f, as_write(read.clone()), Origin::Read);
                        if put.changed() {
                            self.plan.put_below(read.key, read.slot);
                        }
                    }
                }
                self.plan.answered(job, answered, w.store());
                self.look(w);
            }
        }
        self.pending = Some((0, None));
        self.tell(w, f);
    }

    /// **Looks at the repairs**: what to give the background, what is done.
    fn look(&mut self, w: &mut Writer<'_>) {
        self.since_look = 0;
        self.plan.refill(w, self.confirmed);
        self.plan.publish();
    }

    /// Between two events: the standby, and now and then the repairs.
    fn tick<F: Follower>(&mut self, w: &mut Writer<'_>, f: &mut F) {
        if let Some(standby) = self.queue.standby.as_mut() {
            let other = 1 - self.record;
            crate::drop::standby(
                &self.queue.lanes[other],
                &mut standby.standby_at,
                &mut self.plan.report,
            );
            let now = Instant::now();
            if standby.due(now) {
                let old = self.record;
                self.record = standby.switch(now);
                crate::drop::switched(&self.queue.lanes[old], &mut self.plan.report);
                self.plan.report.switches += 1;
                self.boundary(w, f);
                self.journal.switched(Loop::head(w));
                self.look(w);
            }
        }
        self.since_look += 1;
        if self.since_look >= LOOK_EVERY {
            self.look(w);
        }
    }

    /// Makes room in the store, telling the follower of each unit first.
    pub(crate) fn sweep<F: Follower>(w: &mut Writer<'_>, f: &mut F) {
        let store = w.store();
        w.sweep(SWEEP_ROWS, &mut |victim| f.forget(store, victim));
    }
}

/// An account read from the node as a write: one not on chain, a write of
/// no lamports, its absence.
fn as_write(read: Read) -> AccountWrite {
    let (owner, lamports, data) = match read.account {
        Some(a) => (a.owner, a.lamports, a.data),
        None => (Default::default(), 0, Arc::from(Vec::new())),
    };
    AccountWrite {
        key: read.key,
        owner,
        lamports,
        data,
        slot: read.slot,
        order: WriteOrder::UNKNOWN,
        cause: None,
    }
}

/// **Whether the store holds `read`'s account as it was read**: its bytes,
/// owner and lamports, or its absence.
fn holds(store: &Store, read: &Read) -> bool {
    match (store.get(&read.key), &read.account) {
        (Got::Present(held, ..), Some(account)) => {
            held.owner == account.owner
                && held.lamports == account.lamports
                && held.data == account.data
        }
        (Got::Absent(_), None) => true,
        _ => false,
    }
}

/// **The writes held back at most**, and the slots behind the head past
/// which one is let go.
pub const HELD_BACK: usize = 16_384;
pub const HELD_BACK_SLOTS: u64 = 64;

/// A write or a balance of the feed the store did not take.
#[derive(Debug, Clone)]
enum HeldBack {
    Write(AccountWrite),
    Balance(BalanceWrite),
}

impl HeldBack {
    fn slot(&self) -> u64 {
        match self {
            HeldBack::Write(w) => w.slot,
            HeldBack::Balance(b) => b.slot,
        }
    }
}

impl Loop {
    /// Holds back `h`, the oldest let go past [`HELD_BACK`].
    fn hold_back(&mut self, h: HeldBack) {
        if self.held_back.len() >= HELD_BACK {
            self.held_back.pop_front();
            self.plan.report.held_back_lost += 1;
        }
        self.held_back.push_back(h);
    }

    /// **Puts again what was held back**, in the order it came, where the
    /// row it was refused for now holds a slot the chain left, or a lower
    /// slot than it: the store takes it, and the follower is told. One of a slot left, or whose row
    /// holds no slot left, stays held; one older than [`HELD_BACK_SLOTS`]
    /// is let go.
    fn put_held_back<F: Follower>(&mut self, w: &mut Writer<'_>, f: &mut F) {
        let head = w.store().head();
        let held = std::mem::take(&mut self.held_back);
        for h in held {
            // Older than the hold, or of a slot settled as left: let go.
            if h.slot().saturating_add(HELD_BACK_SLOTS) < head || self.journal.is_gone(h.slot()) {
                continue;
            }
            // Of a slot left, or refused by a row that holds no slot left:
            // held still, nothing to put yet.
            let key = match &h {
                HeldBack::Write(write) => write.key,
                HeldBack::Balance(b) => b.account,
            };
            // Taken now: its row holds a slot left, or one below it (a
            // write held back before it was put first).
            let taken = match w.store().get(&key) {
                Got::Present(_, held, _) | Got::Absent(held) => {
                    w.store().is_left(held) || held < h.slot()
                }
                Got::NotHeld => false,
            };
            let off = w.store().is_left(h.slot()) || self.journal.is_off(h.slot());
            if off || !taken {
                self.held_back.push_back(h);
                continue;
            }
            match h {
                HeldBack::Write(write) => {
                    let at = Loop::taken(w, write.slot);
                    let put = self.write(w, f, write, Origin::Feed);
                    if let (true, Some(row)) = (put.changed(), put.row()) {
                        self.journal.wrote(at, row);
                        self.plan.report.fork_writes_taken += 1;
                    }
                }
                HeldBack::Balance(b) => {
                    let put = w.put_balance(&b);
                    if put.changed() {
                        self.plan.report.fork_writes_taken += 1;
                        // Told as a write of the account as it is now.
                        if let Got::Present(account, slot, _) = w.store().get(&b.account) {
                            let write = AccountWrite {
                                key: b.account,
                                owner: account.owner,
                                lamports: account.lamports,
                                data: account.data,
                                slot,
                                order: WriteOrder::UNKNOWN,
                                cause: None,
                            };
                            f.written(w, &put, &write);
                        }
                    }
                }
            }
        }
        self.moment(head);
    }
}

/// **The writer's loop**: until `stop` says stop, or every feed's side of
/// the queue is gone and the queue of record empty, it applies the next
/// event of the feed of record, then makes room. See the [crate](crate)
/// for what the follower is told and when. What the inbox holds is
/// applied at a boundary, with nothing pending: between two transactions,
/// and at once while the queue is empty, woken by the post itself: the
/// feed first, the inbox while the feed has nothing waiting, a slice of
/// the writer's time a boundary ([`crate::INBOX_SLICE`]), so that neither
/// the feed nor the stop waits for a node that answers faster than the
/// writer applies. At its end, told to stop or closed, it applies what the
/// inbox holds at that moment, and no more: a read received is never
/// dropped, and what the asks it applies give out is not waited for.
///
/// An account of the feed is put with [`Origin::Feed`], one read from the
/// node with [`Origin::Read`] (one not on chain as a write of no
/// lamports, its absence, none below the end of the last hole in the
/// feed); a transaction's balances with [`Writer::put_balance`] before the
/// follower is told of it. A slot moves the head, a hole the coverage;
/// each hole, each slot the chain left and each lost write is repaired
/// through the inbox's [`crate::Repairs`].
pub fn run<F: Follower>(
    queue: Queue,
    inbox: Inbox,
    mut writer: Writer<'_>,
    mut follower: F,
    stop: Stop,
) -> Stopped {
    let (w, f) = (&mut writer, &mut follower);
    let mut lp = Loop::new(queue, inbox);
    loop {
        if lp.pending.is_none() {
            lp.boundary(w, f);
        }
        if stop.is_stopped() {
            lp.received(w, f);
            lp.tell(w, f);
            lp.plan.publish();
            lp.stopped.told = true;
            return lp.stopped;
        }
        let rung = lp.bell.count();
        lp.tick(w, f);
        match lp.take() {
            Ok(e) => lp.event(w, f, e),
            Err(closed) => {
                // The queue is empty: a boundary, and the repairs.
                lp.boundary(w, f);
                lp.look(w);
                if closed {
                    lp.received(w, f);
                    lp.tell(w, f);
                    lp.plan.publish();
                    return lp.stopped;
                }
                // What a boundary left of the inbox is applied at once.
                if !lp.inbox_waits() {
                    lp.bell.wait(rung, IDLE);
                }
            }
        }
        Loop::sweep(w, f);
    }
}

/// **Why the loop did not start** ([`spawn`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NotStarted {
    /// The store's writer was handed out already: one loop a store.
    Taken,
    /// The thread could not be made.
    Thread(String),
}

impl std::fmt::Display for NotStarted {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            NotStarted::Taken => write!(f, "the store's writer was handed out already"),
            NotStarted::Thread(why) => write!(f, "the writer's thread could not start: {why}"),
        }
    }
}

impl std::error::Error for NotStarted {}

/// **Starts the loop on a thread of its own**, named [`THREAD`]: never a
/// worker that serves requests or runs a feed. The store's one writer is
/// taken on that thread; where it was handed out already, nothing starts.
/// The thread's handle gives back how the loop ended.
pub fn spawn<F: Follower + Send + 'static>(
    store: Arc<Store>,
    queue: Queue,
    inbox: Inbox,
    follower: F,
    stop: Stop,
) -> Result<JoinHandle<Stopped>, NotStarted> {
    let (said, heard) = mpsc::channel();
    let thread = std::thread::Builder::new()
        .name(THREAD.to_string())
        .spawn(move || {
            let Some(writer) = store.writer() else {
                let _ = said.send(false);
                return Stopped::default();
            };
            let _ = said.send(true);
            run(queue, inbox, writer, follower, stop)
        })
        .map_err(|e| NotStarted::Thread(e.to_string()))?;
    match heard.recv() {
        Ok(true) => Ok(thread),
        _ => {
            let _ = thread.join();
            Err(NotStarted::Taken)
        }
    }
}
