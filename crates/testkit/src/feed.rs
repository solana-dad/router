//! **A made-up feed**: what a provider says, as a script, run through
//! `dad_source::Feed`; and a sink that records what it is pushed.
//!
//! A [`Script`] is written in the order a provider says things: the
//! sessions it opens and closes, the accounts it writes, the transactions,
//! slots and blocks it streams, the holes it knows of, and the times it is
//! silent. What a provider of the script's [`Abilities`] does not say is
//! not said, so that one script plays on any provider:
//!
//! - a write carries the session's order where the provider orders writes
//!   (`write_order`), and no order where it does not; its cause only where
//!   the provider names one (`cause`);
//! - a transaction only where it streams them (`transactions`); a block
//!   only with `block_meta`; a slot's parent only with `slot_parents`, and
//!   a dead slot only with `dead_slots`;
//! - a hole the stream announces only with `gap_notice`, and one of a
//!   slot whose parent was never seen only with `slot_parents`; the holes
//!   a feed knows by itself (a session that started, a stream that
//!   detached, an overflow) always;
//! - a session replays from a slot only where the provider can
//!   (`from_slot`).
//!
//! What no provider says, a script cannot say: it panics on an event said
//! outside a session, on a session opened before the last one closed or
//! closed when none is open, and on a replay from further back than the
//! provider reaches (`from_slot` slots behind the latest slot the script
//! said).
//!
//! Run, it pushes what its caller's `Want` takes (accounts by address and
//! by owner, transactions by program), following the want as it changes,
//! and every other event as it is; where the sink is full it waits and
//! pushes again, and never cuts a session. After its last event a script
//! whose session is open stays open, saying nothing, until it is told to
//! stop; it then closes the session ([`Why::Stopped`]), waiting a second
//! at most for a sink that is full. One whose last session was closed has
//! ended, and returns.

use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use dad_source::{
    Abilities, AccountWrite, BlockSeen, Event, Feed, FeedError, Gap, GapCause, Pushed,
    SessionOpened, Sink, SlotSeen, SlotStatus, Stop, TxSeen, Want, WantCell, Why, WriteOrder,
};
use dad_venue::{Account, Address};

use crate::accounts::Chain;

/// What a script says: an event, or nothing for a while.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Said {
    Event(Event),
    Silent(Duration),
}

/// **What a provider says**, in order. See [the module](self).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Script {
    abilities: Abilities,
    said: Vec<Said>,
    /// The session opened last, the place of the next write in it, and
    /// whether it is open.
    session: u16,
    sequence: u64,
    open: bool,
    /// The latest slot said.
    head: Option<u64>,
}

impl Script {
    /// A provider of `abilities`, which opens its first session.
    pub fn new(abilities: Abilities) -> Script {
        Script {
            abilities,
            said: Vec::new(),
            session: 0,
            sequence: 0,
            open: false,
            head: None,
        }
        .open()
    }

    pub fn abilities(&self) -> &Abilities {
        &self.abilities
    }

    /// The session opened last: the one its writes are ordered in.
    pub fn session(&self) -> u16 {
        self.session
    }

    fn say(mut self, event: Event) -> Script {
        self.said.push(Said::Event(event));
        self
    }

    /// What a provider says inside a session, of `slot`.
    ///
    /// # Panics
    ///
    /// Where no session is open: no provider says anything outside one.
    fn within(mut self, slot: u64) -> Script {
        assert!(
            self.open,
            "a provider says nothing outside a session: open one first"
        );
        self.head = Some(self.head.map_or(slot, |head| head.max(slot)));
        self
    }

    /// Whether a session is open.
    pub fn is_open(&self) -> bool {
        self.open
    }

    /// Opens the next session, replaying nothing.
    ///
    /// # Panics
    ///
    /// Where a session is open.
    pub fn open(self) -> Script {
        self.open_from(None)
    }

    /// Opens the next session, replaying from `slot` where the provider
    /// can (`from_slot`); a provider that cannot replay replays nothing.
    /// Sessions are numbered from 1, and never 0.
    ///
    /// # Panics
    ///
    /// Where a session is open, and where `slot` is further back than the
    /// provider reaches: `from_slot` slots behind the latest slot said.
    pub fn open_from(mut self, slot: Option<u64>) -> Script {
        assert!(
            !self.open,
            "a provider opens a session once the last one is closed"
        );
        if let (Some(slot), Some(reach), Some(head)) = (slot, self.abilities.from_slot, self.head) {
            assert!(
                slot >= head.saturating_sub(reach),
                "a provider replays {reach} slots back at most: {slot} is further back than {head}"
            );
        }
        self.session = self.session.checked_add(1).unwrap_or(1);
        self.sequence = 0;
        self.open = true;
        let replays_from = slot.filter(|_| self.abilities.from_slot.is_some());
        let session = self.session;
        self.say(Event::Opened(SessionOpened {
            session,
            replays_from,
        }))
    }

    /// Ends the session, for `why`.
    ///
    /// # Panics
    ///
    /// Where no session is open.
    pub fn close(mut self, why: Why) -> Script {
        assert!(self.open, "a provider closes only the session it opened");
        self.open = false;
        self.say(Event::Closed(why))
    }

    /// Ends the session for `why`, and opens the next: a reconnect.
    pub fn restart(self, why: Why) -> Script {
        self.close(why).open()
    }

    /// `account`, written at `key` at `slot`.
    pub fn write(self, key: Address, account: &Account, slot: u64) -> Script {
        self.account(AccountWrite {
            key,
            owner: account.owner,
            lamports: account.lamports,
            data: account.data.clone(),
            slot,
            order: WriteOrder::UNKNOWN,
            cause: None,
        })
    }

    /// Every account `chain` holds, written at `slot`, in the order of
    /// their addresses.
    pub fn chain(self, chain: &Chain, slot: u64) -> Script {
        let mut held: Vec<(Address, Account)> = chain
            .iter()
            .map(|(key, account)| (*key, account.clone()))
            .collect();
        held.sort_unstable_by_key(|(key, _)| *key);
        held.into_iter().fold(self, |script, (key, account)| {
            script.write(key, &account, slot)
        })
    }

    /// A write as given: in the session's order where the provider orders
    /// writes and in none where it does not, its cause dropped where the
    /// provider names none.
    ///
    /// # Panics
    ///
    /// Where no session is open, as every event but a session's opening
    /// does.
    pub fn account(self, mut write: AccountWrite) -> Script {
        let mut this = self.within(write.slot);
        write.order = WriteOrder::new(this.session, this.sequence)
            .filter(|_| this.abilities.write_order)
            .unwrap_or(WriteOrder::UNKNOWN);
        this.sequence += 1;
        if !this.abilities.cause {
            write.cause = None;
        }
        this.say(Event::Account(write))
    }

    /// A transaction, where the provider streams them.
    pub fn transaction(self, tx: TxSeen) -> Script {
        let slot = tx.slot;
        let this = self.within(slot);
        if !this.abilities.transactions {
            return this;
        }
        this.say(Event::Transaction(tx))
    }

    /// A slot's news: its parent where the provider says it, and a dead
    /// slot where it says them.
    pub fn slot(self, slot: u64, parent: Option<u64>, status: SlotStatus) -> Script {
        let this = self.within(slot);
        if status == SlotStatus::Dead && !this.abilities.dead_slots {
            return this;
        }
        let parent = parent.filter(|_| this.abilities.slot_parents);
        this.say(Event::Slot(SlotSeen {
            slot,
            parent,
            status,
        }))
    }

    /// A block's meta, where the provider streams it.
    pub fn block(self, block: BlockSeen) -> Script {
        let this = self.within(block.slot);
        if !this.abilities.block_meta {
            return this;
        }
        this.say(Event::Block(block))
    }

    /// A hole of the slots after `last` to `resume`: one the stream
    /// announces only where the provider announces them, one of a slot
    /// whose parent was never seen only where it says parents.
    pub fn gap(self, last: u64, resume: u64, cause: GapCause) -> Script {
        let this = self.within(resume);
        let said = match cause {
            GapCause::Announced => this.abilities.gap_notice,
            GapCause::ParentMissing => this.abilities.slot_parents,
            GapCause::Started | GapCause::Detached | GapCause::Overflow => true,
        };
        if !said {
            return this;
        }
        this.say(Event::Gap(Gap {
            last,
            resume,
            cause,
        }))
    }

    /// Nothing, for `time`.
    pub fn silent(mut self, time: Duration) -> Script {
        self.said.push(Said::Silent(time));
        self
    }

    /// What the script says, in order, its silences left out.
    pub fn events(&self) -> impl Iterator<Item = &Event> {
        self.said.iter().filter_map(|said| match said {
            Said::Event(event) => Some(event),
            Said::Silent(_) => None,
        })
    }
}

/// Whether `want` takes `event`: an account or a transaction it asks
/// for, and every other event.
fn takes(want: &Want, event: &Event) -> bool {
    match event {
        Event::Account(w) => want.takes(&w.key, &w.owner, &w.data),
        Event::Transaction(tx) => want.takes_transaction(&tx.keys),
        _ => true,
    }
}

/// Pushes `event` until it is taken; `false` where the feed is told to stop
/// first.
fn push(sink: &mut dyn Sink, mut event: Event, stop: &Stop) -> bool {
    loop {
        match sink.push(event) {
            Pushed::Taken => return true,
            Pushed::Full(again) => {
                if stop.sleep(Duration::from_millis(1)) {
                    return false;
                }
                event = again;
            }
        }
    }
}

/// The most a stopped feed waits for a full sink to take the close of its
/// session.
const CLOSING: Duration = Duration::from_secs(1);

/// Pushes the close of a session told to stop, while the sink is full for
/// [`CLOSING`] at most.
fn close(sink: &mut dyn Sink) {
    let until = std::time::Instant::now() + CLOSING;
    let mut event = Event::Closed(Why::Stopped);
    while let Pushed::Full(again) = sink.push(event) {
        if std::time::Instant::now() >= until {
            return;
        }
        std::thread::sleep(Duration::from_millis(1));
        event = again;
    }
}

impl Feed for Script {
    fn abilities(&self) -> Abilities {
        self.abilities.clone()
    }

    fn run(
        self: Box<Self>,
        want: Arc<WantCell>,
        mut sink: Box<dyn Sink>,
        stop: Stop,
    ) -> Result<(), FeedError> {
        let (mut version, mut wanted) = want.get();
        let mut open = false;
        for said in self.said {
            if stop.is_stopped() {
                break;
            }
            let event = match said {
                Said::Silent(time) => {
                    stop.sleep(time);
                    continue;
                }
                Said::Event(event) => event,
            };
            if want.version() != version {
                (version, wanted) = want.get();
            }
            if !takes(&wanted, &event) {
                continue;
            }
            match event {
                Event::Opened(_) => open = true,
                Event::Closed(_) => open = false,
                _ => {}
            }
            if !push(&mut *sink, event, &stop) {
                break;
            }
        }
        if open {
            // A live stream says nothing more until it is told to stop,
            // and then closes its session.
            stop.sleep(Duration::MAX);
            close(&mut *sink);
        }
        Ok(())
    }
}

/// **A sink that records what it takes**, and is full at every
/// `full_every`-th push where it is given one. Its clones share what it
/// took: a test keeps one and hands the other to a feed.
#[derive(Debug, Clone, Default)]
pub struct Record {
    taken: Arc<Mutex<Vec<Event>>>,
    full_every: u32,
    pushes: u32,
}

impl Record {
    pub fn new() -> Record {
        Record::default()
    }

    /// A sink full at every `n`-th push; never full for `n` under 2.
    pub fn full_every(n: u32) -> Record {
        Record {
            full_every: if n < 2 { 0 } else { n },
            ..Record::default()
        }
    }

    /// What it took so far, in order.
    pub fn events(&self) -> Vec<Event> {
        self.taken
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// How many events it took so far.
    pub fn taken(&self) -> usize {
        self.taken
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .len()
    }
}

impl Sink for Record {
    fn push(&mut self, e: Event) -> Pushed {
        self.pushes = self.pushes.wrapping_add(1);
        if self.full_every != 0 && self.pushes.is_multiple_of(self.full_every) {
            return Pushed::Full(e);
        }
        self.taken
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(e);
        Pushed::Taken
    }
}
