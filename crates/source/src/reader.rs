//! A reader and what it answers.

use std::fmt;
use std::future::Future;
use std::pin::Pin;

use dad_venue::{Account, Address};

use crate::abilities::Abilities;
use crate::note::PoolNote;
use crate::want::ScanFilter;

/// A reader's answer to come: a future the caller awaits. Dropped before
/// it is sent, it gives back what it took of the pacer.
pub type Reading<'a, T> = Pin<Box<dyn Future<Output = Result<T, ReadError>> + Send + 'a>>;

/// An account as read, with the slot of its own read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Read {
    pub key: Address,
    pub slot: u64,
    /// `None`: not on chain at that slot.
    pub account: Option<Account>,
}

/// **The first bytes of an account**, and how long the whole of it is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Head {
    /// The account as read, its data the first bytes alone.
    pub read: Read,
    /// The length of the account's whole data; `None` where the provider
    /// does not say it.
    pub len: Option<usize>,
}

/// How a call waits for the provider.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Lane {
    /// A request waits on it: it never queues and is never asked again;
    /// refused where the provider cannot take it now.
    Immediate,
    /// Work nobody waits on: it waits its turn and is asked again.
    Background,
}

impl Lane {
    pub const ALL: [Lane; 2] = [Lane::Immediate, Lane::Background];

    /// Its word, as a label says it.
    pub fn word(self) -> &'static str {
        match self {
            Lane::Immediate => "immediate",
            Lane::Background => "background",
        }
    }
}

/// **How a call to the provider ended**, as a reader counts it ([`Tally`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Outcome {
    /// It answered what was asked.
    Answered,
    /// It refused with an error of its own ([`Tally::last_refusal`] holds
    /// the code), other than for the size of the answer.
    Refused,
    /// It refused, or cut, an answer for its size.
    TooLarge,
    /// It answered that it is limited, and to wait.
    Limited,
    /// No answer in time.
    Timeout,
    /// No answer that reads: the connection, a server's error, a body that
    /// is not the call's answer.
    Failed,
    /// An immediate call the pacer did not let go: never sent.
    Busy,
}

impl Outcome {
    pub const ALL: [Outcome; 7] = [
        Outcome::Answered,
        Outcome::Refused,
        Outcome::TooLarge,
        Outcome::Limited,
        Outcome::Timeout,
        Outcome::Failed,
        Outcome::Busy,
    ];

    /// Its word, as a label says it.
    pub fn word(self) -> &'static str {
        match self {
            Outcome::Answered => "answered",
            Outcome::Refused => "refused",
            Outcome::TooLarge => "too_large",
            Outcome::Limited => "limited",
            Outcome::Timeout => "timeout",
            Outcome::Failed => "failed",
            Outcome::Busy => "busy",
        }
    }
}

/// **What a reader counts of its calls** since it was made, for the
/// router's metrics: an endpoint that refuses or limits every call shows
/// here before anything else says why.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Tally {
    /// Calls by lane, in the order of [`Lane::ALL`], and by outcome, in the
    /// order of [`Outcome::ALL`]. A call asked again counts each time.
    pub calls: [[u64; 7]; 2],
    /// The milliseconds the limited answers asked to wait, all told.
    pub limited_wait_ms: u64,
    /// Blocks of keys refused whole and asked again in pieces.
    pub split: u64,
    /// The code of the provider's last refusal; 0: none yet.
    pub last_refusal: i64,
}

impl Tally {
    /// The calls of `lane` that ended `outcome`.
    pub fn calls(&self, lane: Lane, outcome: Outcome) -> u64 {
        let l = Lane::ALL.iter().position(|x| *x == lane).unwrap_or(0);
        let o = Outcome::ALL.iter().position(|x| *x == outcome).unwrap_or(0);
        self.calls[l][o]
    }
}

/// The latest blockhash, and how long it lives.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Blockhash {
    pub hash: [u8; 32],
    /// The last block height a transaction on it can land at.
    pub last_valid_block_height: u64,
    /// The slot it was read at.
    pub slot: u64,
}

/// **What a node said of a transaction it ran and did not send**
/// ([`Reader::simulate`]).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Simulated {
    /// The slot of the state it ran on.
    pub slot: u64,
    /// Why it failed, as the node wrote it; `None`: it ran to its end.
    pub err: Option<String>,
    /// What its programs logged, a line each.
    pub logs: Vec<String>,
    /// The compute units it took; `None` where the node does not say.
    pub units: Option<u64>,
}

/// Questions a provider answers.
pub trait Reader: Send + Sync {
    fn abilities(&self) -> Abilities;

    /// The accounts at `keys`, in their order, each with the slot of its
    /// own read. An answer that lacks one is an error, never an absence.
    fn accounts<'a>(&'a self, keys: &'a [Address], lane: Lane) -> Reading<'a, Vec<Read>>;

    /// **The first `most` bytes of the accounts at `keys`**, in their
    /// order, on the background lane: what tells a program's deploy without
    /// its code. Not offered by default: the accounts are then read whole.
    fn heads<'a>(&'a self, _keys: &'a [Address], _most: usize) -> Reading<'a, Vec<Head>> {
        Box::pin(async { Err(ReadError::NotOffered) })
    }

    /// The keys the successful transactions of `slot` wrote; `None`: the
    /// slot was skipped.
    fn block_writes<'a>(&'a self, slot: u64) -> Reading<'a, Option<Vec<Address>>>;

    /// The addresses of the accounts `f` takes.
    fn scan<'a>(&'a self, f: &'a ScanFilter) -> Reading<'a, Vec<Address>>;

    /// The pools of `mint`, where the provider offers it; `None`: not
    /// offered.
    fn pools_of<'a>(&'a self, mint: &'a Address) -> Reading<'a, Option<Vec<PoolNote>>>;

    fn blockhash<'a>(&'a self) -> Reading<'a, Blockhash>;

    /// Recent priority fees of transactions that wrote `accounts`, in
    /// micro-lamports a compute unit.
    fn priority_fees<'a>(&'a self, accounts: &'a [Address]) -> Reading<'a, Vec<u64>>;

    /// **The price nine in ten of each recent block's transactions paid at
    /// most**, where the provider offers it ([`Abilities::block_stats`]): for
    /// each of the newest `blocks` blocks it holds, the 90th percentile of
    /// the price a compute unit its non-vote transactions paid, in
    /// micro-lamports, in no order the caller relies on. Not offered by
    /// default.
    fn block_prices<'a>(&'a self, _blocks: u32) -> Reading<'a, Vec<u64>> {
        Box::pin(async { Err(ReadError::NotOffered) })
    }

    /// **`transaction` run by the node on its state now, and not sent**: no
    /// signature is checked, and its blockhash is the node's. On the
    /// background lane. Not offered by default.
    fn simulate<'a>(&'a self, _transaction: &'a [u8]) -> Reading<'a, Simulated> {
        Box::pin(async { Err(ReadError::NotOffered) })
    }

    /// **What it counted of its calls**, where it counts them; `None` by
    /// default.
    fn tally(&self) -> Option<Tally> {
        None
    }
}

/// Why a read has no answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReadError {
    /// The pacer did not let an immediate call go: the provider asked to
    /// wait, or the lane is as far in debt as it may go.
    Busy,
    /// The provider answered that it is limited, and to wait so long.
    Limited { wait_ms: u64 },
    /// No answer in time.
    Timeout,
    /// What is worth asking again (a transport error, a server's error, a
    /// code the provider says is), after the lane's tries.
    Transient(String),
    /// What asking again will not change: a refusal, an answer that does
    /// not read, a short answer.
    Failed(String),
    /// The provider does not offer the call.
    NotOffered,
}

impl ReadError {
    pub const WORDS: [&'static str; 6] = [
        "busy",
        "limited",
        "timeout",
        "transient",
        "failed",
        "not_offered",
    ];

    /// Its word, as a label says it.
    pub fn word(&self) -> &'static str {
        match self {
            ReadError::Busy => Self::WORDS[0],
            ReadError::Limited { .. } => Self::WORDS[1],
            ReadError::Timeout => Self::WORDS[2],
            ReadError::Transient(_) => Self::WORDS[3],
            ReadError::Failed(_) => Self::WORDS[4],
            ReadError::NotOffered => Self::WORDS[5],
        }
    }
}

impl fmt::Display for ReadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ReadError::Busy => write!(f, "the provider cannot take a call now"),
            ReadError::Limited { wait_ms } => {
                write!(f, "the provider is limited, for {wait_ms} ms")
            }
            ReadError::Timeout => write!(f, "the provider did not answer in time"),
            ReadError::Transient(why) => write!(f, "the provider failed, and may not again: {why}"),
            ReadError::Failed(why) => write!(f, "the provider's answer is no answer: {why}"),
            ReadError::NotOffered => write!(f, "the provider does not offer this call"),
        }
    }
}

impl std::error::Error for ReadError {}
