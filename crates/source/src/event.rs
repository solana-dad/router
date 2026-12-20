//! What a feed pushes.

use std::cmp::Ordering;
use std::ops::RangeInclusive;
use std::sync::Arc;

use dad_venue::Address;

/// Where a write stands among the writes of its session: the session's
/// number in the high 16 bits, the write's place in the session's order in
/// the low 48. `0` is not known: the provider gives no order, and at one
/// slot the last write to arrive wins.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct WriteOrder(pub u64);

impl WriteOrder {
    /// No order.
    pub const UNKNOWN: WriteOrder = WriteOrder(0);
    /// The most writes one session numbers.
    pub const SEQUENCES: u64 = 1 << 48;

    /// The `sequence`-th write of session `session`; `None` for session 0,
    /// which is no session, and for a sequence past 48 bits.
    pub fn new(session: u16, sequence: u64) -> Option<WriteOrder> {
        (session != 0 && sequence < Self::SEQUENCES)
            .then_some(WriteOrder(u64::from(session) << 48 | sequence))
    }

    /// Its session; 0 for a write of no order.
    pub fn session(self) -> u16 {
        (self.0 >> 48) as u16
    }

    pub fn sequence(self) -> u64 {
        self.0 & (Self::SEQUENCES - 1)
    }

    pub fn is_known(self) -> bool {
        self.session() != 0
    }

    /// How two writes are ordered, where they can be: both of an order and
    /// of one session. Otherwise `None`, and the last to arrive wins.
    pub fn within_session(self, other: WriteOrder) -> Option<Ordering> {
        (self.is_known() && self.session() == other.session())
            .then(|| self.sequence().cmp(&other.sequence()))
    }
}

/// An account as the chain wrote it, at a slot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccountWrite {
    pub key: Address,
    pub owner: Address,
    pub lamports: u64,
    /// Copied once, by the feed, from what it read.
    pub data: Arc<[u8]>,
    pub slot: u64,
    pub order: WriteOrder,
    /// The first bytes of the signature of the transaction that wrote it,
    /// where the provider says.
    pub cause: Option<[u8; 8]>,
}

/// A token account's balance after a transaction.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BalanceWrite {
    pub account: Address,
    pub mint: Address,
    pub wallet: Address,
    pub token_program: Address,
    pub amount: u64,
    /// The balance before it; `None`: the transaction created the account.
    pub before: Option<u64>,
    pub slot: u64,
    /// The transaction's place in its slot.
    pub tx_index: u32,
}

/// An instruction a transaction ran, top level or inner.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IxSeen {
    /// The program, by its place in the transaction's keys.
    pub program: u8,
    /// Its accounts, by their places in the transaction's keys.
    pub accounts: Vec<u8>,
    pub data: Vec<u8>,
    /// The top-level instruction it is, or was called from.
    pub outer: u16,
    /// `None` for the top-level instruction itself; else its place among
    /// the inner instructions of `outer`.
    pub inner: Option<u16>,
    /// How deep in calls it ran, 1 at the top, where the provider says.
    pub stack_height: Option<u32>,
}

/// A transaction as the chain ran it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TxSeen {
    pub signature: [u8; 64],
    pub slot: u64,
    /// Its place in its slot.
    pub index: u32,
    /// Whether it succeeded.
    pub ok: bool,
    /// Its keys, static and loaded, in the message's order.
    pub keys: Vec<Address>,
    /// Whether each key was writable, in the same order.
    pub writable: Vec<bool>,
    /// How many of its first keys signed, as its message's header says,
    /// where the source says: the signers the instructions sysvar flags,
    /// which a program that prices its caller reads.
    pub signers: Option<u8>,
    /// Top level and inner, in the order they ran.
    pub instructions: Vec<IxSeen>,
    /// The token balances it left.
    pub balances: Vec<BalanceWrite>,
}

/// How far a slot has gone.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SlotStatus {
    Processed,
    Confirmed,
    Finalized,
    /// On a fork the cluster left.
    Dead,
}

impl SlotStatus {
    pub const ALL: [SlotStatus; 4] = [
        SlotStatus::Processed,
        SlotStatus::Confirmed,
        SlotStatus::Finalized,
        SlotStatus::Dead,
    ];

    /// Its word, as a label says it.
    pub fn word(self) -> &'static str {
        match self {
            SlotStatus::Processed => "processed",
            SlotStatus::Confirmed => "confirmed",
            SlotStatus::Finalized => "finalized",
            SlotStatus::Dead => "dead",
        }
    }
}

/// A slot's news.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SlotSeen {
    pub slot: u64,
    /// Where the provider says.
    pub parent: Option<u64>,
    pub status: SlotStatus,
}

/// A block's meta.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BlockSeen {
    pub slot: u64,
    pub height: u64,
    pub blockhash: [u8; 32],
    pub unix_timestamp: Option<i64>,
}

/// Why writes may be missing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum GapCause {
    /// A session started: what was written before it was not streamed.
    Started,
    /// The stream ended or went silent.
    Detached,
    /// The provider said, in the stream, that it lost writes.
    Announced,
    /// A slot whose parent was never seen.
    ParentMissing,
    /// The router could not take what the stream sent fast enough.
    Overflow,
}

impl GapCause {
    pub const ALL: [GapCause; 5] = [
        GapCause::Started,
        GapCause::Detached,
        GapCause::Announced,
        GapCause::ParentMissing,
        GapCause::Overflow,
    ];

    /// Its word, as a label says it.
    pub fn word(self) -> &'static str {
        match self {
            GapCause::Started => "started",
            GapCause::Detached => "detached",
            GapCause::Announced => "announced",
            GapCause::ParentMissing => "parent_missing",
            GapCause::Overflow => "overflow",
        }
    }
}

/// Slots whose writes the router may not have: every slot after `last`, to
/// `resume` included. `last` is the last slot whose writes all came;
/// `resume` the first the stream gave again, which may itself lack the
/// writes made before it was streamed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Gap {
    pub last: u64,
    pub resume: u64,
    pub cause: GapCause,
}

impl Gap {
    /// The slots it may lack writes of; empty where `resume` is not past
    /// `last`.
    pub fn slots(&self) -> RangeInclusive<u64> {
        self.last.saturating_add(1)..=self.resume
    }
}

/// A session of a feed began.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SessionOpened {
    /// Its number, never 0; the session of each [`WriteOrder`] it gives.
    pub session: u16,
    /// The slot it replays from, where it was asked to and could.
    pub replays_from: Option<u64>,
}

/// Why a session ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Why {
    /// Told to stop.
    Stopped,
    /// No slot came for as long as a live stream allows.
    Silent,
    /// The provider ended the stream.
    Ended,
    /// The connection broke.
    Broken,
    /// The provider refused what was asked.
    Refused,
    /// The router took nothing for too long, and the feed cut the session.
    Cut,
}

impl Why {
    pub const ALL: [Why; 6] = [
        Why::Stopped,
        Why::Silent,
        Why::Ended,
        Why::Broken,
        Why::Refused,
        Why::Cut,
    ];

    /// Its word, as a label says it.
    pub fn word(self) -> &'static str {
        match self {
            Why::Stopped => "stopped",
            Why::Silent => "silent",
            Why::Ended => "ended",
            Why::Broken => "broken",
            Why::Refused => "refused",
            Why::Cut => "cut",
        }
    }
}

/// What a feed pushes, in the stream's own order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    Opened(SessionOpened),
    Account(AccountWrite),
    Transaction(TxSeen),
    Slot(SlotSeen),
    Block(BlockSeen),
    Gap(Gap),
    Closed(Why),
}
