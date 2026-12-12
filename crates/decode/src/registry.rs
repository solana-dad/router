//! **The decoders of a build** ([`Decoders`]), and what they read of one
//! transaction ([`Decoded`]), in lists a [`Scratch`] keeps.
//!
//! A registry is an explicit value: the build lists the decoders it links
//! and hands the list over. Nothing registers itself, and a decoder that
//! lives outside this repository registers the same way.
//!
//! ```
//! use dad_decode::{Decode, Decoders, RegistryError, Scratch};
//!
//! fn decoders(
//!     public: Vec<&'static dyn Decode>,
//!     mine: Vec<&'static dyn Decode>,
//! ) -> Result<Decoders, RegistryError> {
//!     Decoders::new(public.into_iter().chain(mine))
//! }
//!
//! let decoders = decoders(Vec::new(), Vec::new())?;
//! assert!(decoders.is_empty());
//! let _scratch = Scratch::default();
//! # Ok::<(), RegistryError>(())
//! ```

use solana_address::Address;

use crate::balance::{Balances, Closed, OwnerChange, SolChange, TokenChange, Withheld};
use crate::decode::{folded, Cx, Decode, Kind, Needs, Undecoded};
use crate::emptied::{self, Emptied};
use crate::record::{Agent, Launch, Leg, Liquidity, Records, Span};
use crate::trade::{self, Trade, TradeLeg, Trades};
use crate::transfer::{index_balances, opened, transfers, Opened, Transfer};
use crate::tx::{CallAt, Malformed, Tx};
use crate::walk::{self, Heights, Walk, NATIVE_MINT, NONE};

/// **Two decoders that cannot be in one build, or one that cannot be in
/// any.**
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RegistryError {
    /// Two decoders of one program, or one that names a program twice:
    /// a call is read by one decoder.
    Program(Address, &'static str, &'static str),
    /// A spelling two decoders answer to, folded.
    Name(String, &'static str, &'static str),
    /// An identifier that is not one word of ASCII letters and digits, or
    /// a spelling with no letter or digit at all: every name would
    /// answer to it, or none.
    Spelling(&'static str, &'static str),
    /// A decoder of no program.
    NoProgram(&'static str),
    /// More decoders than a list of this build holds.
    TooMany,
}

impl std::fmt::Display for RegistryError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            RegistryError::Program(p, a, b) => write!(f, "{a} and {b} both read the program {p}"),
            RegistryError::Name(n, a, b) => write!(f, "{a} and {b} both answer to \"{n}\""),
            RegistryError::Spelling(name, s) => {
                write!(f, "{name}: \"{s}\" cannot be a decoder's spelling")
            }
            RegistryError::NoProgram(name) => write!(f, "{name} reads no program"),
            RegistryError::TooMany => write!(f, "more decoders than a build holds"),
        }
    }
}

impl std::error::Error for RegistryError {}

/// **The decoders of a build**, checked once, and the mints its trades
/// are priced in.
pub struct Decoders {
    list: Vec<&'static dyn Decode>,
    /// Every program, sorted, with its decoder's place in `list`.
    programs: Vec<(Address, u16)>,
    /// Every account a decoder says never trades, sorted.
    never: Vec<Address>,
    quotes: &'static [Address],
}

impl std::fmt::Debug for Decoders {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_list()
            .entries(self.list.iter().map(|d| d.identity().name))
            .finish()
    }
}

impl Decoders {
    /// **The registry of `list`**, or the first thing that keeps them out
    /// of one build: a program or a spelling two of them claim, an
    /// identifier or a spelling that cannot be compared, a decoder of no
    /// program.
    pub fn new<I>(list: I) -> Result<Decoders, RegistryError>
    where
        I: IntoIterator<Item = &'static dyn Decode>,
    {
        let list: Vec<&'static dyn Decode> = list.into_iter().collect();
        if list.len() > usize::from(u16::MAX) {
            return Err(RegistryError::TooMany);
        }
        let mut programs: Vec<(Address, u16)> = Vec::new();
        for (i, d) in list.iter().enumerate() {
            let a = d.identity();
            if a.name.is_empty() || !a.name.chars().all(|c| c.is_ascii_alphanumeric()) {
                return Err(RegistryError::Spelling(a.name, a.name));
            }
            if let Some(blank) = a.spellings().find(|s| folded(s).next().is_none()) {
                return Err(RegistryError::Spelling(a.name, blank));
            }
            if a.programs.is_empty() {
                return Err(RegistryError::NoProgram(a.name));
            }
            for &program in a.programs {
                if let Some(&(_, j)) = programs.iter().find(|(p, _)| *p == program) {
                    return Err(RegistryError::Program(
                        program,
                        list[j as usize].identity().name,
                        a.name,
                    ));
                }
                programs.push((program, i as u16));
            }
            for earlier in &list[..i] {
                let b = earlier.identity();
                if let Some(n) = a.spellings().find(|n| b.answers_to(n)) {
                    return Err(RegistryError::Name(folded(n).collect(), b.name, a.name));
                }
            }
        }
        programs.sort_unstable();
        let mut never: Vec<Address> = list
            .iter()
            .flat_map(|d| d.identity().never_traders.iter().copied())
            .collect();
        never.sort_unstable();
        never.dedup();
        Ok(Decoders {
            list,
            programs,
            never,
            quotes: &[NATIVE_MINT],
        })
    }

    /// **The mints a trade is priced in**, the most a quote first: of a
    /// swap between two of them, the earlier is the quote; of one between
    /// one of them and another mint, it is. The native mint alone unless a
    /// build says otherwise.
    pub fn with_quotes(mut self, quotes: &'static [Address]) -> Decoders {
        self.quotes = quotes;
        self
    }

    pub fn quotes(&self) -> &'static [Address] {
        self.quotes
    }

    /// Whether a decoder reads `program`'s calls.
    pub fn reads(&self, program: &Address) -> bool {
        self.place(program).is_some()
    }

    /// Whether a decoder says `account` never trades.
    pub fn never_trades(&self, account: &Address) -> bool {
        self.never.binary_search(account).is_ok()
    }

    /// The kind of the decoder of `program`'s calls.
    pub(crate) fn kind(&self, program: &Address) -> Option<Kind> {
        self.place(program)
            .map(|i| self.list[i as usize].identity().kind)
    }

    pub fn decoders(&self) -> &[&'static dyn Decode] {
        &self.list
    }

    pub fn len(&self) -> usize {
        self.list.len()
    }

    pub fn is_empty(&self) -> bool {
        self.list.is_empty()
    }

    /// The decoder of `program`'s calls.
    pub fn by_program(&self, program: &Address) -> Option<&'static dyn Decode> {
        self.place(program).map(|i| self.list[i as usize])
    }

    /// The decoder that answers to `name` ([`crate::Identity::answers_to`]).
    pub fn by_name(&self, name: &str) -> Option<&'static dyn Decode> {
        self.list
            .iter()
            .copied()
            .find(|d| d.identity().answers_to(name))
    }

    fn place(&self, program: &Address) -> Option<u16> {
        self.programs
            .binary_search_by(|(p, _)| p.cmp(program))
            .ok()
            .map(|i| self.programs[i].1)
    }

    /// **Reads `tx`**: the walk of its calls and logs, its transfers and
    /// balances, then each call of a registered program by its decoder,
    /// in the order they ran. Nothing allocates once `s` has read a
    /// transaction as large.
    ///
    /// A transaction whose parts do not agree is read no further
    /// ([`Decoded::malformed`]). Of one that failed, nothing but the
    /// balances is read: its calls moved nothing that stayed.
    pub fn decode<'s>(&self, tx: &Tx<'_>, s: &'s mut Scratch) -> &'s Decoded {
        let d = &mut s.decoded;
        d.clear();
        if let Err(m) = tx.check() {
            d.malformed = Some(m);
            return d;
        }
        walk::nodes(tx, &mut d.walk);
        if let Some(lines) = tx.logs {
            walk::logs(tx, lines, &mut d.walk);
        }
        walk::tree(tx, &mut d.walk);
        index_balances(tx, &mut d.of);
        if tx.ok {
            opened(tx, &mut d.opened);
            transfers(
                tx,
                &d.walk,
                &d.of,
                &d.opened,
                &mut d.transfers,
                &mut d.closes,
                &mut d.undecoded,
            );
            emptied::read(tx, &d.of, &d.opened, &mut d.emptied);
        }
        d.balances
            .read(tx, &d.of, &d.opened, &d.transfers, &d.closes);
        if !tx.ok {
            return d;
        }
        let have = Needs::of(tx);
        let cx = Cx::new(tx, &d.walk, (&d.of, &d.opened), &d.transfers);
        let calls = if self.is_empty() { &[][..] } else { tx.calls };
        for (call, node) in calls.iter().zip(&d.walk.nodes) {
            if node.event {
                continue;
            }
            let Some(decoder) = tx
                .key(call.program)
                .and_then(|p| self.place(p))
                .map(|i| self.list[i as usize])
            else {
                continue;
            };
            let missing = decoder.needs().missing(have);
            if !missing.is_empty() {
                d.undecoded.push((node.at, Undecoded::Needs(missing)));
                continue;
            }
            let mark = d.records.mark();
            if let Err(why) = decoder.decode(node.at, &cx, &mut d.records) {
                d.records.back_to(mark);
                d.undecoded.push((node.at, why));
            }
        }
        let x = trade::In {
            tx,
            walk: &d.walk,
            of: &d.of,
            transfers: &d.transfers,
            emptied: &d.emptied,
            by_owner: &d.balances.by_owner,
            records: &d.records,
            undecoded: &d.undecoded,
            decoders: self,
        };
        trade::read(&x, &mut d.trades);
        d
    }
}

/// **The lists one transaction is read into**, kept from one to the
/// next: hand the same one to [`Decoders::decode`] every time.
#[derive(Debug, Default)]
pub struct Scratch {
    decoded: Decoded,
}

/// **What the decoders and the walk read of one transaction.**
#[derive(Debug, Default)]
pub struct Decoded {
    malformed: Option<Malformed>,
    walk: Walk,
    of: Vec<u16>,
    /// The token accounts the transaction opened.
    opened: Vec<Opened>,
    transfers: Vec<Transfer>,
    closes: Vec<(u8, u8)>,
    emptied: Vec<Emptied>,
    balances: Balances,
    records: Records,
    undecoded: Vec<(CallAt, Undecoded)>,
    trades: Trades,
}

impl Decoded {
    fn clear(&mut self) {
        self.malformed = None;
        self.walk.clear();
        self.of.clear();
        self.opened.clear();
        self.transfers.clear();
        self.closes.clear();
        self.emptied.clear();
        self.balances.clear();
        self.records.clear();
        self.undecoded.clear();
        self.trades.clear();
    }

    /// **What a decoder is handed, after the fact**: the same view of
    /// `tx`, which must be the transaction this was read from. `None`
    /// where it was not read ([`Decoded::malformed`]).
    pub fn cx<'x>(&'x self, tx: &'x Tx<'x>) -> Option<Cx<'x>> {
        (self.malformed.is_none() && self.walk.nodes.len() == tx.calls.len())
            .then(|| Cx::new(tx, &self.walk, (&self.of, &self.opened), &self.transfers))
    }

    /// Why the transaction was not read, where it was not.
    pub fn malformed(&self) -> Option<Malformed> {
        self.malformed
    }

    pub fn legs(&self) -> &[Leg] {
        self.records.legs()
    }

    pub fn launches(&self) -> &[Launch] {
        self.records.launches()
    }

    pub fn liquidities(&self) -> &[Liquidity] {
        self.records.liquidities()
    }

    pub fn agents(&self) -> &[Agent] {
        self.records.agents()
    }

    /// **Every leg the trades were read from**, in the order the calls
    /// ran: the decoders' and those read from transfers, each with its
    /// role and its wallet ([`mod@crate::trade`]).
    pub fn trade_legs(&self) -> &[TradeLeg] {
        &self.trades.legs
    }

    /// **Each wallet's trades**, in the order of their wallets' first
    /// legs.
    pub fn trades(&self) -> &[Trade] {
        &self.trades.trades
    }

    /// **The transaction's own trade**: the fee payer's first, else the
    /// first.
    pub fn main(&self) -> Option<&Trade> {
        self.trades.trades.get(self.trades.main? as usize)
    }

    /// **The trades beside the main one**, in order.
    pub fn co_trades(&self) -> impl Iterator<Item = &Trade> {
        let main = self.trades.main;
        self.trades
            .trades
            .iter()
            .enumerate()
            .filter(move |(i, _)| Some(*i as u32) != main)
            .map(|(_, t)| t)
    }

    /// **The legs `trade` is made of**, in the order they ran.
    pub fn legs_of<'x>(&'x self, trade: &Trade) -> impl Iterator<Item = &'x TradeLeg> + 'x {
        let (start, end) = trade.legs;
        self.trades
            .of
            .get(start as usize..end as usize)
            .unwrap_or_default()
            .iter()
            .filter_map(|&i| self.trades.legs.get(i as usize))
    }

    /// **The funding candidates**: lamports into a wallet that had none
    /// ([`mod@crate::generic`]).
    pub fn funding(&self) -> impl Iterator<Item = &Transfer> {
        self.trades
            .funding
            .iter()
            .filter_map(|&i| self.transfers.get(i as usize))
    }

    /// **The funding candidates no transfer made**: accounts emptied into
    /// a wallet that had no lamports, by the rules of
    /// [`Decoded::funding`] ([`mod@crate::emptied`]).
    pub fn funding_emptied(&self) -> impl Iterator<Item = &Emptied> {
        self.trades
            .funding_emptied
            .iter()
            .filter_map(|&i| self.emptied.get(i as usize))
    }

    /// **Every account the transaction emptied into another**, in the
    /// order the calls ran ([`mod@crate::emptied`]).
    pub fn emptied(&self) -> &[Emptied] {
        &self.emptied
    }

    /// **The holder edges**: transfers between two wallets of a
    /// transaction that made no leg ([`mod@crate::generic`]).
    pub fn holder_edges(&self) -> impl Iterator<Item = &Transfer> {
        self.trades
            .edges
            .iter()
            .filter_map(|&i| self.transfers.get(i as usize))
    }

    pub fn records(&self) -> &Records {
        &self.records
    }

    /// The calls of registered programs that gave nothing they should,
    /// and why, in the order they ran; and a transfer whose bytes do not
    /// read ([`Undecoded::Layout`]).
    pub fn undecoded(&self) -> &[(CallAt, Undecoded)] {
        &self.undecoded
    }

    pub fn transfers(&self) -> &[Transfer] {
        &self.transfers
    }

    pub fn sol(&self) -> &[SolChange] {
        &self.balances.sol
    }

    pub fn tokens(&self) -> &[TokenChange] {
        &self.balances.tokens
    }

    pub fn by_owner(&self) -> &[OwnerChange] {
        &self.balances.by_owner
    }

    pub fn closed(&self) -> &[Closed] {
        &self.balances.closed
    }

    pub fn withheld(&self) -> &[Withheld] {
        &self.balances.withheld
    }

    /// The call that made the call at `at`.
    pub fn caller(&self, at: CallAt) -> Option<CallAt> {
        let node = self.walk.node(at)?;
        (node.caller != NONE)
            .then(|| self.walk.at(node.caller))
            .flatten()
    }

    /// **Where the heights of the calls under the top-level instruction
    /// `outer` came from** ([`Heights`]): where they were guessed, who
    /// called whom under it, and what a transfer is for, are a guess.
    pub fn heights(&self, outer: u16) -> Option<Heights> {
        self.walk.heights.get(outer as usize).copied()
    }

    /// Whether the call at `at` is an event its caller logged by calling
    /// itself.
    pub fn is_event(&self, at: CallAt) -> bool {
        self.walk.node(at).is_some_and(|n| n.event)
    }

    /// How deep the call at `at` ran: as the transaction says, or, where
    /// it does not, one below its caller as the walk read it.
    pub fn height(&self, at: CallAt) -> Option<u8> {
        self.walk.node(at).map(|n| n.height)
    }

    /// **The bytes of `span`**, of `tx`'s call data or of a payload.
    pub fn bytes<'x>(&'x self, tx: &'x Tx<'x>, span: Span) -> Option<&'x [u8]> {
        let (all, start, end) = match span {
            Span::Data { call, start, end } => (
                tx.calls.get(self.walk.index(call)? as usize)?.data,
                start,
                end,
            ),
            Span::Log {
                payload,
                start,
                end,
            } => (
                self.walk.payload(self.walk.payloads.get(payload as usize)?),
                start,
                end,
            ),
        };
        all.get(start as usize..end as usize)
    }

    /// **The text of `span`**, where its bytes are UTF-8.
    pub fn text<'x>(&'x self, tx: &'x Tx<'x>, span: Span) -> Option<&'x str> {
        std::str::from_utf8(self.bytes(tx, span)?).ok()
    }
}
