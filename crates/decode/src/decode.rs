//! **The contract a protocol's decoder meets** ([`Decode`]), and what it
//! is handed of a transaction ([`Cx`]).

use solana_address::Address;

use crate::record::Records;
use crate::transfer::{balance, lamports_owner, Opened, Transfer};
use crate::tx::{Call, CallAt, TokenBalance, Tx};
use crate::walk::{Heights, Logged, Walk, NONE};

/// **What a protocol is to a transaction.**
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Kind {
    /// It swaps against its own pools or curves.
    Venue,
    /// It routes a swap through venues: its legs are the trade, and the
    /// venues' under it say each hop's pool.
    Aggregator,
    /// It launches coins on curves.
    Launch,
    /// It fills a quote a maker signed.
    Rfq,
    /// It lends: a reserve it moves is never a side of a swap.
    Lending,
}

/// **What a decoder says of itself**: its names, its programs, what it
/// is, and the accounts of its that never trade (a pool's authority).
/// Where the protocol's folder has a venue module, it is the module's
/// `Info`: the same identifier, label and program.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Identity {
    /// One word of ASCII letters and digits.
    pub name: &'static str,
    /// Its name for people.
    pub label: &'static str,
    /// Other spellings it answers to.
    pub aliases: &'static [&'static str],
    /// The programs whose calls it reads.
    pub programs: &'static [Address],
    pub kind: Kind,
    pub never_traders: &'static [Address],
}

impl Identity {
    /// Its identifier, its label and its aliases.
    pub fn spellings(&self) -> impl Iterator<Item = &'static str> {
        [self.name, self.label]
            .into_iter()
            .chain(self.aliases.iter().copied())
    }

    /// Whether `name` is one of its spellings, compared without case or
    /// any character that is not an ASCII letter or digit. A name with no
    /// letter or digit is nobody's.
    pub fn answers_to(&self, name: &str) -> bool {
        folded(name).next().is_some() && self.spellings().any(|s| folded(s).eq(folded(name)))
    }
}

/// A name as it is compared: its ASCII letters and digits, lower case.
pub(crate) fn folded(name: &str) -> impl Iterator<Item = char> + Clone + '_ {
    name.chars()
        .filter(char::is_ascii_alphanumeric)
        .map(|c| c.to_ascii_lowercase())
}

/// **What a decoder reads besides the calls**, a set: the logs, the
/// lamports, the token balances.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct Needs(u8);

impl Needs {
    /// The calls alone, which every transaction has.
    pub const CALLS: Needs = Needs(0);
    pub const LOGS: Needs = Needs(1);
    pub const LAMPORTS: Needs = Needs(2);
    pub const TOKENS: Needs = Needs(4);

    /// What `tx` carries.
    pub fn of(tx: &Tx<'_>) -> Needs {
        let mut n = Needs::CALLS;
        if tx.logs.is_some() {
            n = n | Needs::LOGS;
        }
        if tx.lamports.is_some() {
            n = n | Needs::LAMPORTS;
        }
        if tx.tokens.is_some() {
            n = n | Needs::TOKENS;
        }
        n
    }

    pub const fn contains(self, other: Needs) -> bool {
        self.0 & other.0 == other.0
    }

    /// What of `self` is not in `have`.
    pub const fn missing(self, have: Needs) -> Needs {
        Needs(self.0 & !have.0)
    }

    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }
}

impl std::ops::BitOr for Needs {
    type Output = Needs;
    fn bitor(self, other: Needs) -> Needs {
        Needs(self.0 | other.0)
    }
}

/// **Why a call of a registered program gave nothing it should**: a
/// closed list, with fixed labels.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Undecoded {
    /// Its bytes do not read: nothing is read of them, and no default
    /// stands in for what is missing.
    Layout,
    /// It needs what the transaction does not carry.
    Needs(Needs),
    /// What it says does not agree with what moved.
    Unbalanced,
}

impl Undecoded {
    pub const fn label(self) -> &'static str {
        match self {
            Undecoded::Layout => "layout",
            Undecoded::Needs(_) => "needs",
            Undecoded::Unbalanced => "unbalanced",
        }
    }
}

impl std::fmt::Display for Undecoded {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.label())
    }
}

/// **A protocol's decoder.** One value, registered by whoever builds the
/// list ([`crate::Decoders`]).
pub trait Decode: Send + Sync + 'static {
    fn identity(&self) -> &'static Identity;

    /// What it reads besides the calls. A transaction without it is not
    /// handed over: each call of its is [`Undecoded::Needs`].
    fn needs(&self) -> Needs {
        Needs::CALLS
    }

    /// **One call of one of its programs**, top level or inner, but an
    /// event it logged by calling itself ([`Cx::events`]). It writes what
    /// it reads into `out`; where it answers an error, what it wrote of
    /// the call is taken back. A call it has nothing to say of (an
    /// instruction that is no swap, launch or liquidity) is `Ok` with
    /// nothing written.
    fn decode(&self, call: CallAt, cx: &Cx<'_>, out: &mut Records) -> Result<(), Undecoded>;
}

/// **One `Program data:` field a call logged**, and its place: the
/// payload of a [`crate::Span::Log`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Payload<'a> {
    pub index: u32,
    pub bytes: &'a [u8],
}

/// **What a decoder is handed of a transaction**: the transaction, and
/// what the walk read of it. No call allocates.
pub struct Cx<'a> {
    tx: &'a Tx<'a>,
    walk: &'a Walk,
    of: &'a [u16],
    opened: &'a [Opened],
    transfers: &'a [Transfer],
}

impl<'a> Cx<'a> {
    pub(crate) fn new(
        tx: &'a Tx<'a>,
        walk: &'a Walk,
        (of, opened): (&'a [u16], &'a [Opened]),
        transfers: &'a [Transfer],
    ) -> Cx<'a> {
        Cx {
            tx,
            walk,
            of,
            opened,
            transfers,
        }
    }

    pub fn tx(&self) -> &'a Tx<'a> {
        self.tx
    }

    pub fn call(&self, at: CallAt) -> Option<&'a Call<'a>> {
        self.tx.calls.get(self.walk.index(at)? as usize)
    }

    pub fn program(&self, at: CallAt) -> Option<&'a Address> {
        self.tx.key(self.call(at)?.program)
    }

    pub fn data(&self, at: CallAt) -> Option<&'a [u8]> {
        self.call(at).map(|c| c.data)
    }

    /// The `i`-th account the call names.
    pub fn account(&self, at: CallAt, i: usize) -> Option<&'a Address> {
        self.tx.key(*self.call(at)?.accounts.get(i)?)
    }

    /// The call that made it; `None` for a top-level instruction.
    pub fn caller(&self, at: CallAt) -> Option<CallAt> {
        let node = self.walk.node(at)?;
        (node.caller != NONE)
            .then(|| self.walk.at(node.caller))
            .flatten()
    }

    /// Where the heights of the calls under its top-level instruction
    /// came from: where [`Heights::Guessed`], its caller, its callees and
    /// the transfers it is for are a guess.
    pub fn heights(&self, at: CallAt) -> Option<Heights> {
        self.walk.heights.get(at.outer as usize).copied()
    }

    /// The calls it made itself, in order, but its events.
    pub fn callees(&self, at: CallAt) -> impl Iterator<Item = CallAt> + 'a {
        let walk = self.walk;
        let i = walk.index(at);
        walk.nodes
            .iter()
            .filter(move |n| !n.event && i.is_some_and(|i| n.caller == i))
            .map(|n| n.at)
    }

    /// **The events it logged by calling itself**, in order: each one's
    /// position and its data past [`crate::EVENT_TAG`] (the event's own
    /// discriminator, then its fields).
    pub fn events(&self, at: CallAt) -> impl Iterator<Item = (CallAt, &'a [u8])> + 'a {
        let (walk, calls) = (self.walk, self.tx.calls);
        let i = walk.index(at);
        walk.nodes
            .iter()
            .zip(calls)
            .filter(move |(n, _)| n.event && i.is_some_and(|i| n.caller == i))
            .map(|(n, c)| (n.at, c.data.get(8..).unwrap_or_default()))
    }

    /// **Its own `Program log:` lines**, the prefix taken off. `None`
    /// where the transaction has no logs or they cannot be told to be all
    /// of this call's ([`crate::walk`]).
    pub fn logs(&self, at: CallAt) -> Option<impl Iterator<Item = &'a str> + 'a> {
        let lines = self.tx.logs?;
        let i = self.complete(at)?;
        Some(self.walk.lines_of(i).iter().map(move |&(_, n)| {
            lines
                .get(n as usize)
                .and_then(|l| l.strip_prefix("Program log: "))
                .unwrap_or_default()
        }))
    }

    /// **Its own `Program data:` payloads**, a field each, in order.
    /// `None` as for [`Cx::logs`], and where one of them does not read.
    pub fn log_data(&self, at: CallAt) -> Option<impl Iterator<Item = Payload<'a>> + 'a> {
        let i = self.complete(at)?;
        let walk = self.walk;
        let (first, payloads) = walk.payloads_of(i);
        Some(payloads.iter().enumerate().map(move |(k, p)| Payload {
            index: (first + k) as u32,
            bytes: walk.payload(p),
        }))
    }

    /// The node of `at` where all its lines were read.
    fn complete(&self, at: CallAt) -> Option<u32> {
        self.tx.logs?;
        let i = self.walk.index(at)?;
        (self.walk.nodes[i as usize].logged == Logged::Closed).then_some(i)
    }

    /// **The transfers it was for** ([`Transfer::by`]), in order.
    pub fn transfers(&self, at: CallAt) -> impl Iterator<Item = &'a Transfer> + 'a {
        self.transfers.iter().filter(move |t| t.by == Some(at))
    }

    /// Every transfer of the transaction, in order.
    pub fn all_transfers(&self) -> &'a [Transfer] {
        self.transfers
    }

    /// The token balance of the key at `key`.
    pub fn balance(&self, key: u8) -> Option<&'a TokenBalance> {
        balance(self.tx, self.of, key)
    }

    /// The lamports of the key at `key`, before and after.
    pub fn lamports(&self, key: u8) -> Option<(u64, u64)> {
        let l = self.tx.lamports?;
        Some((*l.before.get(key as usize)?, *l.after.get(key as usize)?))
    }

    /// The owner of the key at `key` as a lamport's side has one: the
    /// account, or its token balance's owner.
    pub fn owner(&self, key: u8) -> Option<Address> {
        lamports_owner(self.tx, self.of, self.opened, key)
    }
}
