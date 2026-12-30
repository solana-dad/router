//! **A fill, and the module's quote against it** ([`judge`]).
//!
//! A **fill** ([`Fill`]) is one swap on one pool as the chain ran it, at
//! the trader's boundary: what left the trader and what reached them, the
//! amounts [`dad_venue::Query`] and [`dad_venue::Quoted`] speak. It comes
//! from one of four sources ([`Source`]), in this order:
//!
//! - the **module's decoder** ([`decoded`]): the legs a `dad_decode`
//!   decoder reads of the transaction, its events and its calls, on the
//!   pool;
//! - a **provider's decoded trades**: the same, as a provider that decodes
//!   trades hands them over;
//! - the **balances of a one-instruction swap between two tokens**
//!   ([`from_balances`]): in a transaction whose only swap is the trade, what
//!   the fee payer's token accounts of the pool's two mints gave and got;
//! - the **transfers the swap's own call made** ([`from_transfers`]), where
//!   the balances say none: a leg of a route, a swap that pays a fee to a
//!   third account, one that mints or burns a side.
//!
//! Where none gives one the fill is not judged, and that is counted
//! ([`Abstain`]): so is a pool traded twice in one transaction, whose two
//! legs no state before can tell apart, and a fill whose state before is
//! not proven (the router says why).
//!
//! **To the atom.** The module's quote on the state before, for the fill's
//! own amount, against what the program did ([`judge`]). Which side the
//! program's instruction pinned is not in the fill: both are tried, the
//! input exact (what the input paid) and, where the module inverts the
//! side, the output exact (what the output cost). A fill matched to the
//! atom either way is exact; else the smaller of the two differences is
//! judged, which is the one of the side the instruction pinned or a
//! smaller one. Where the program pins the output on that side and the
//! module does not invert it, an over-quote of the input's side may be the
//! program's rounding of an output it was asked for, and is not judged
//! ([`Abstain::Mode`]); an under-quote cannot be, and is.
//!
//! A judged fill ([`Judged`]) is told in the sense of the bars
//! ([`crate::bars`]): a quote over the truth promises the trader more than
//! the program gave. On the input's side the module's input is the
//! measure: a module that asks less than the program took reads over.

use dad_decode::walk::TOKEN_2022_PROGRAM;
use dad_decode::{
    Call, CallAt, Decoded, Decoders, Header, Heights, Move, Needs, Scratch, TokenBalance, Transfer,
    Tx,
};
use dad_source::TxSeen;
use dad_venue::{Accounts, Address, Called, Clock, Mode, Pool, Query, Refusal, Walk};

use crate::bars::{signed_bps, FLOOR_UNITS};

/// **Where a fill came from.**
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Source {
    Decoder,
    Provider,
    Balances,
    Transfers,
}

impl Source {
    pub const ALL: [Source; 4] = [
        Source::Decoder,
        Source::Provider,
        Source::Balances,
        Source::Transfers,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Source::Decoder => "decoder",
            Source::Provider => "provider",
            Source::Balances => "balances",
            Source::Transfers => "transfers",
        }
    }
}

/// **One swap on one pool, as the chain ran it**, at the trader's
/// boundary.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Fill {
    pub source: Source,
    pub pool: Address,
    /// What left the trader.
    pub input: Address,
    pub amount_in: u64,
    /// What reached the trader.
    pub output: Address,
    pub amount_out: u64,
    /// The side the program's instruction pinned, where it is known: the
    /// one side judged. `None`: either may be.
    pub side: Option<Mode>,
    /// Why the module's quote is not the measure of it, where it is not:
    /// the program priced it on a rule the module does not quote.
    pub unquoted: Option<Abstain>,
    /// Its swap may have ended before all of the input it took was
    /// priced ([`may_stop`]).
    pub may_stop: bool,
}

/// **What a module says of its program's swaps**, beside their list
/// (`Venue::swaps`), each by the first bytes of an instruction's data:
/// those whose input is pinned and those whose output is, which say the
/// side a fill is judged on; those that say their side in a byte past
/// their first ones (`by_byte`); those that name the amount they pin
/// (`named`), which a fill that moved less on that side stopped short
/// of; those that may end before the amount they name without showing it
/// (`stops`); those the module's quote does not price (a hop the program runs
/// for another program, on another rule); those that name a cut of their
/// own on top of the venue's fees (`surcharged`), which the module's quote
/// does not price where it is more than nothing; the programs that,
/// calling the venue's, trade on a rule the module does not quote; and
/// the account that names whose rates a trade is charged at (`partner`);
/// those that name who a share of the fee goes to (`shared`); and those
/// charged none where they pay out of the account of the fees (`waived`).
/// A swap in none of the lists is judged on either side.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SwapCalls {
    pub exact_in: &'static [&'static [u8]],
    pub exact_out: &'static [&'static [u8]],
    pub by_byte: &'static [SideByte],
    pub named: &'static [Named],
    /// Where a call may end before the amount it names and take, for what
    /// it did, an input rounded up: a fill of one that differs from the
    /// module's quote by no more than an atom of its input buys is not
    /// judged ([`Abstain::Short`]).
    pub stops: &'static [Stop],
    pub unquoted: &'static [&'static [u8]],
    /// Where a call names a rate it pays on top of the venue's fees, as a
    /// sharer's cut a trader's front end sets: eight bytes little-endian
    /// at `at`. A call whose rate is not zero was priced on a rule the
    /// module does not quote ([`Abstain::UnquotedCall`]).
    pub surcharged: &'static [Named],
    pub unquoted_routes: &'static [Address],
    /// Where every call of the program names a partner whose own rates it
    /// is charged at, and the module quotes the trade that names none: a
    /// call that names one is not the module's to quote
    /// ([`Abstain::UnquotedCall`]).
    pub partner: Option<Partner>,
    /// Where a call names the account a share of the venue's fee goes to,
    /// and the module quotes the trade that names its own: a call whose
    /// share went to another account paid its trader less, and is not the
    /// module's to quote ([`Abstain::UnquotedCall`]).
    pub shared: &'static [Shared],
    /// Where the program charges no fee to a call paid out of the account
    /// its fees go to, and the module quotes the fee: such a call is not
    /// the module's to quote ([`Abstain::UnquotedCall`]).
    pub waived: &'static [Waived],
}

/// **A swap whose fee is waived where its payer is who gets it**: the call
/// whose data starts with `call`, the places among its accounts of the one
/// that pays (`from`) and of the one the fee goes to (`fee`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Waived {
    pub call: &'static [u8],
    pub from: usize,
    pub fee: usize,
}

/// **A swap that names who a share of its fee goes to** (a referrer): the
/// call whose data starts with `call`, the place of that account among its
/// accounts (`to`), and the place of the one the swap pays (`paid`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Shared {
    pub call: &'static [u8],
    pub to: usize,
    pub paid: usize,
}

/// **The account a program's swaps name their partner in**: its place
/// among the accounts of the call, and the address that says none.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Partner {
    pub at: usize,
    pub none: Address,
}

/// **A swap that says its side in one byte of its data**, past its first
/// ones (a mode, or a flag of which amount is the input): the call whose
/// data starts with `call`, the byte at `at`, and the values that pin its
/// input and its output. A mode that fills what it can of its input
/// (`partial`) is judged on the input it took: what came out is no more
/// than that buys, and may cost less. Any other value, or data too short
/// to hold the byte, states no side.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SideByte {
    pub call: &'static [u8],
    pub at: usize,
    pub exact_in: u8,
    pub exact_out: u8,
    pub partial: Option<u8>,
}

/// **A swap that names the amount it pins**: the call whose data starts
/// with `call`, the amount eight bytes little-endian at `at`. A fill that
/// moved less than that on the side the call pins is not judged
/// ([`Abstain::Short`]): the program stopped short of the amount, at the
/// swap's price limit, or paid part of it back to the trader (a host's
/// share of the fee sent to the trader's own account), and priced what
/// the fill does not show.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Named {
    pub call: &'static [u8],
    pub at: usize,
}

/// **A swap that may end before the amount it names**: the call whose
/// data starts with `call`, its input eight bytes little-endian at
/// `amount`, and the price it stops at sixteen at `limit`, where it names
/// one. It ended there where it took less than it named, as a launch
/// curve's last buy, which gets the tokens left; or, with a limit,
/// wherever the price came to it, on an input that rounds up to all of
/// what it named.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Stop {
    pub call: &'static [u8],
    pub amount: usize,
    pub limit: Option<usize>,
}

impl SwapCalls {
    /// No swap stated: what a module's own list is filled up with.
    pub const NONE: SwapCalls = SwapCalls {
        exact_in: &[],
        exact_out: &[],
        by_byte: &[],
        named: &[],
        stops: &[],
        unquoted: &[],
        surcharged: &[],
        unquoted_routes: &[],
        partner: None,
        shared: &[],
        waived: &[],
    };

    /// Whether a call of `data` that took `amount_in` may have ended
    /// before the amount it names ([`Stop`]). Data too short to say, no.
    pub fn may_stop(&self, data: &[u8], amount_in: u64) -> bool {
        let Some(stop) = self.stops.iter().find(|s| data.starts_with(s.call)) else {
            return false;
        };
        let at = |at: usize, len: usize| data.get(at..at.checked_add(len)?);
        let less = at(stop.amount, 8)
            .and_then(|b| b.try_into().ok())
            .is_some_and(|b| amount_in < u64::from_le_bytes(b));
        let limited = (stop.limit)
            .and_then(|limit| at(limit, 16))
            .is_some_and(|b| b.iter().any(|b| *b != 0));
        less || limited
    }

    /// The amount a call of `data` names, where the lists say where it is
    /// and the data holds it.
    pub fn named_amount(&self, data: &[u8]) -> Option<u64> {
        let named = self.named.iter().find(|n| data.starts_with(n.call))?;
        let bytes = data.get(named.at..named.at.checked_add(8)?)?;
        Some(u64::from_le_bytes(bytes.try_into().ok()?))
    }

    /// Whether `data` is a call of the lists: a swap they state a side or
    /// a rule of.
    pub fn names(&self, data: &[u8]) -> bool {
        self.exact_in
            .iter()
            .chain(self.exact_out)
            .chain(self.by_byte.iter().map(|b| &b.call))
            .chain(self.unquoted)
            .chain(self.surcharged.iter().map(|s| &s.call))
            .any(|d| data.starts_with(d))
    }

    /// The side an instruction of `data` pins, where the lists say: by
    /// its first bytes, else by the byte its call says it in.
    pub fn side(&self, data: &[u8]) -> Option<Mode> {
        if self.exact_in.iter().any(|d| data.starts_with(d)) {
            return Some(Mode::ExactIn);
        }
        if self.exact_out.iter().any(|d| data.starts_with(d)) {
            return Some(Mode::ExactOut);
        }
        let by = self.by_byte.iter().find(|b| data.starts_with(b.call))?;
        match data.get(by.at).copied()? {
            v if v == by.exact_in => Some(Mode::ExactIn),
            v if v == by.exact_out => Some(Mode::ExactOut),
            v if Some(v) == by.partial => Some(Mode::ExactIn),
            _ => None,
        }
    }

    /// Whether a call of `data` names a rate of its own on top of the
    /// venue's fees that is more than nothing ([`SwapCalls::surcharged`]).
    /// Data too short to hold the rate names none.
    pub fn surcharged(&self, data: &[u8]) -> bool {
        self.surcharged.iter().any(|s| {
            data.starts_with(s.call)
                && s.at
                    .checked_add(8)
                    .and_then(|end| data.get(s.at..end))
                    .is_some_and(|rate| rate.iter().any(|b| *b != 0))
        })
    }

    /// Why a call of `data`, under a top-level instruction of the program
    /// `route` (the venue's own where `None`), is not the module's to
    /// quote, where it is not.
    pub fn unquoted(&self, data: &[u8], route: Option<&Address>) -> Option<Abstain> {
        if self.unquoted.iter().any(|d| data.starts_with(d)) {
            return Some(Abstain::UnquotedCall);
        }
        if self.surcharged(data) {
            return Some(Abstain::UnquotedCall);
        }
        route
            .filter(|r| self.unquoted_routes.contains(r))
            .map(|_| Abstain::UnquotedRoute)
    }

    /// Whether `swap`, a call of `tx`, names a partner whose rates the
    /// module does not quote ([`SwapCalls::partner`]). A call of none of
    /// the lists, or too short to name one, says nothing.
    pub fn partnered(&self, tx: &TxSeen, swap: &dad_source::IxSeen) -> bool {
        self.partner.is_some_and(|partner| {
            self.names(&swap.data)
                && swap
                    .accounts
                    .get(partner.at)
                    .and_then(|key| tx.keys.get(usize::from(*key)))
                    .is_some_and(|key| *key != partner.none)
        })
    }

    /// Whether `swap`, a call of `tx`, pays out of the account its fee goes
    /// to ([`SwapCalls::waived`]).
    pub fn waives(&self, tx: &TxSeen, swap: &dad_source::IxSeen) -> bool {
        let key = |at: usize| tx.keys.get(usize::from(*swap.accounts.get(at)?));
        (self.waived.iter())
            .filter(|w| swap.data.starts_with(w.call))
            .any(|w| key(w.from).is_some_and(|from| key(w.fee) == Some(from)))
    }

    /// Whether `swap`, a call of `tx`, may have sent a share of its fee to
    /// another account than the one it pays ([`SwapCalls::shared`]): it
    /// names another, whose balance the transaction moved or does not say.
    pub fn shared_away(&self, tx: &TxSeen, swap: &dad_source::IxSeen) -> bool {
        let key = |at: usize| tx.keys.get(usize::from(*swap.accounts.get(at)?));
        self.shared
            .iter()
            .filter(|s| swap.data.starts_with(s.call))
            .any(|s| {
                key(s.to).is_some_and(|to| {
                    key(s.paid) != Some(to)
                        && !(tx.balances.iter())
                            .any(|b| b.account == *to && b.before == Some(b.amount))
                })
            })
    }
}

/// **A trade a provider decoded**, as a build whose provider decodes
/// trades hands it over: the transaction's slot and the first bytes of
/// its signature, the venue, and the fill; how many legs the transaction
/// had on the pool, which one leg alone can be judged.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Provided {
    pub slot: u64,
    pub signature: [u8; 8],
    pub venue: dad_venue::VenueId,
    pub fill: Fill,
    pub legs_on_pool: u32,
}

/// **Why a fill was not judged.** A closed list: each is counted by its
/// label.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Abstain {
    /// No source gave a fill of the pool.
    NoFill,
    /// The pool was traded more than once in the transaction.
    Twice,
    /// The state before is not proven: the router's word for why.
    Before(&'static str),
    /// The state before reads an account the feed did not follow when the
    /// transaction came (a light profile's: the pool of a coin not
    /// chosen, a key the provider did not take): a write of it that never
    /// came is told by nothing, and the state may be older than the trade.
    Unfollowed,
    /// The transaction came when the head was already as far past its slot
    /// as the check waits for the slot's others: one of them, told later
    /// still, may have moved the pool before it.
    Late,
    /// No clock held at the fill's boundary.
    NoClock,
    /// The module answered no number on the state before, either way.
    Refused(&'static str),
    /// The program pins the output on that side, the module does not
    /// invert it, and the input's side reads over: maybe the program's
    /// rounding of an output it was asked for.
    Mode,
    /// The quote read an account outside the state before's list.
    Outside,
    /// The fill's mints are not the pool's.
    NotThePool,
    /// A call the module's quote does not price ([`SwapCalls::unquoted`]).
    UnquotedCall,
    /// A trade a program the module does not quote routed
    /// ([`SwapCalls::unquoted_routes`]).
    UnquotedRoute,
    /// The module panicked on the state before: counted, never judged.
    Panicked,
    /// The fill's slot, or the state before's, is not confirmed, or is of a
    /// fork the chain left.
    Unconfirmed,
    /// The pool's program was called on the pool again in the transaction
    /// (liquidity added or taken, fees claimed), or a call outside the
    /// swap's own names one of the pool's token accounts (a transfer
    /// straight into a vault): what the pool's accounts moved, read from
    /// the balances, is not the swap's alone. And a decoded swap that such
    /// a call ran before ([`named_before`]): the state the transaction
    /// found is not the one the swap found.
    OtherCall,
    /// The fill moved less on the side its swap pins than the swap named
    /// ([`Named`]): the program stopped short of the amount, or paid part
    /// of it back to the trader. Or its swap may have ended before it
    /// ([`Stop`]), and what it paid is off the quote by no more than an
    /// atom of the input buys.
    Short,
    /// The pool's program prices the transaction that calls it
    /// ([`Pool::prices_caller`]), and that transaction's top-level
    /// instructions are not known as the program read them: its signers
    /// not said by the source, or a trade a provider decoded.
    Caller,
    /// The swap paid a Token-2022 account the transaction closed and had
    /// not opened: the feed says the balances a transaction left, so not
    /// what that account held before, nor then how much of what reached it
    /// the mint withheld.
    Unsaid,
}

impl Abstain {
    /// Every label but those of the state before, which the router gives.
    pub const LABELS: [&'static str; 23] = [
        "no_fill",
        "twice",
        "unfollowed",
        "late",
        "no_clock",
        "refused:not_held",
        "refused:absent",
        "refused:not_the_pool",
        "refused:inactive",
        "refused:no_depth",
        "refused:unsupported",
        "refused:degenerate",
        "mode",
        "read_outside",
        "not_the_pool",
        "unquoted_call",
        "unquoted_route",
        "panicked",
        "unconfirmed",
        "other_call",
        "short",
        "caller",
        "unsaid",
    ];

    /// **Whether a build that charges otherwise could hide behind it**: the
    /// module says no price of the trade, for its call or the state it ran
    /// on, or no fill was read of it. The others are what else the chain
    /// did, or what the source did not say.
    pub const fn hides_the_price(self) -> bool {
        matches!(
            self,
            Abstain::NoFill
                | Abstain::Refused(_)
                | Abstain::Mode
                | Abstain::Outside
                | Abstain::NotThePool
                | Abstain::UnquotedCall
                | Abstain::UnquotedRoute
                | Abstain::Short
                | Abstain::Caller
        )
    }

    /// Its label, as a series counts it.
    pub const fn label(self) -> &'static str {
        match self {
            Abstain::NoFill => "no_fill",
            Abstain::Twice => "twice",
            Abstain::Before(why) => why,
            Abstain::Unfollowed => "unfollowed",
            Abstain::Late => "late",
            Abstain::NoClock => "no_clock",
            Abstain::Refused(why) => match why.as_bytes() {
                b"not_held" => "refused:not_held",
                b"absent" => "refused:absent",
                b"not_the_pool" => "refused:not_the_pool",
                b"inactive" => "refused:inactive",
                b"no_depth" => "refused:no_depth",
                b"unsupported" => "refused:unsupported",
                b"degenerate" => "refused:degenerate",
                _ => "refused",
            },
            Abstain::Mode => "mode",
            Abstain::Outside => "read_outside",
            Abstain::NotThePool => "not_the_pool",
            Abstain::UnquotedCall => "unquoted_call",
            Abstain::UnquotedRoute => "unquoted_route",
            Abstain::Panicked => "panicked",
            Abstain::Unconfirmed => "unconfirmed",
            Abstain::OtherCall => "other_call",
            Abstain::Short => "short",
            Abstain::Caller => "caller",
            Abstain::Unsaid => "unsaid",
        }
    }
}

/// **A fill judged**: which side was held exact, and the two numbers in
/// the sense of the bars.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Judged {
    /// The side held exact: [`Mode::ExactIn`], the input; [`Mode::ExactOut`],
    /// the output.
    pub mode: Mode,
    /// The module's number and the program's: the output for the input
    /// exact, the input for the output exact.
    pub module: u64,
    pub program: u64,
}

impl Judged {
    /// To the atom.
    pub fn exact(&self) -> bool {
        self.module == self.program
    }

    /// **`(quoted, truth)` in the sense of the bars**: over the truth is
    /// more promised than given. The input exact: the module's output
    /// against the program's. The output exact: the program's input
    /// against the module's, so that a module that asks less than the
    /// program took reads over.
    pub fn compared(&self) -> (u64, u64) {
        match self.mode {
            Mode::ExactIn => (self.module, self.program),
            Mode::ExactOut => (self.program, self.module),
        }
    }

    /// The difference in basis points, in the sense of the bars.
    pub fn bps(&self) -> Option<i64> {
        let (quoted, truth) = self.compared();
        signed_bps(quoted, truth)
    }

    /// The difference in base units of the side compared.
    pub fn units(&self) -> u64 {
        self.module.abs_diff(self.program)
    }
}

/// **The module's quote on the state before against `fill`**: see the
/// [module](self). `accounts` and `clock` are the state before's. A pool
/// whose program prices its caller is not judged ([`Abstain::Caller`]):
/// [`judge_called`] says in which transaction.
pub fn judge(
    pool: &dyn Pool,
    accounts: &dyn Accounts,
    clock: &Clock,
    fill: &Fill,
) -> Result<Judged, Abstain> {
    judge_called(pool, accounts, clock, fill, None)
}

/// **Whether `fill` shows what the program charges**: a basis point less in
/// moves the module's quote by more than the rounding the bars forgive
/// ([`FLOOR_UNITS`]). In a trade of a few atoms the rounding hides a fee,
/// and in one that takes all a pool has every fee pays the same. Where the
/// fill is judged on what went in (any but an exact-in one may be), a basis
/// point of that is more than the rounding too.
pub fn shows_price(
    pool: &dyn Pool,
    accounts: &dyn Accounts,
    clock: &Clock,
    fill: &Fill,
    called: Option<&Called<'_>>,
) -> bool {
    let paid = |amount| {
        let query = Query {
            accounts,
            clock,
            input: fill.input,
            amount,
            mode: Mode::ExactIn,
            walk: Walk::WIDEST,
        };
        match called {
            Some(called) if pool.prices_caller() => pool.quote_called(&query, called),
            _ => pool.quote(&query),
        }
        .map(|q| q.amount)
    };
    let point = fill.amount_in / 10_000;
    if fill.side != Some(Mode::ExactIn) && point <= FLOOR_UNITS {
        return false;
    }
    let less = fill.amount_in - point;
    matches!((paid(fill.amount_in), paid(less)), (Ok(a), Ok(b)) if a.abs_diff(b) > FLOOR_UNITS)
}

/// [`judge`], the call that ran the fill's swap `called` ([`call_seen`]):
/// a pool whose program prices the transaction that calls it
/// ([`Pool::prices_caller`]) is quoted as that call
/// ([`Pool::quote_called`]), and without it not judged
/// ([`Abstain::Caller`]). Any other pool, as [`judge`].
pub fn judge_called(
    pool: &dyn Pool,
    accounts: &dyn Accounts,
    clock: &Clock,
    fill: &Fill,
    called: Option<&Called<'_>>,
) -> Result<Judged, Abstain> {
    let pair = pool.pair();
    if pair.other(&fill.input).map(|s| s.mint) != Some(fill.output) {
        return Err(Abstain::NotThePool);
    }
    let called = match (pool.prices_caller(), called) {
        (false, _) => None,
        (true, None) => return Err(Abstain::Caller),
        (true, Some(called)) => Some(called),
    };
    let query = |mode, amount| Query {
        accounts,
        clock,
        input: fill.input,
        amount,
        mode,
        walk: Walk::WIDEST,
    };
    let quote = |q: &Query<'_>| match called {
        Some(called) => pool.quote_called(q, called),
        None => pool.quote(q),
    };
    let exact_in = || {
        quote(&query(Mode::ExactIn, fill.amount_in)).map(|q| Judged {
            mode: Mode::ExactIn,
            module: q.amount,
            program: fill.amount_out,
        })
    };
    let exact_out_of = || {
        quote(&query(Mode::ExactOut, fill.amount_out)).map(|q| Judged {
            mode: Mode::ExactOut,
            module: q.amount,
            program: fill.amount_in,
        })
    };
    // The side the instruction pinned, where it is known: that side alone.
    match fill.side {
        Some(Mode::ExactIn) => {
            let judged = exact_in().map_err(|r| match r {
                // It took the input to the end of what the pool sells,
                // rounded up: past it for the module.
                Refusal::NoDepth if fill.may_stop => Abstain::Short,
                r => Abstain::Refused(r.label()),
            })?;
            let off = judged.module.abs_diff(judged.program);
            if fill.may_stop && off > FLOOR_UNITS {
                // What the input's last atom buys.
                let less = quote(&query(Mode::ExactIn, fill.amount_in.saturating_sub(1)));
                if less.is_ok_and(|less| off <= judged.module.saturating_sub(less.amount)) {
                    return Err(Abstain::Short);
                }
            }
            return Ok(judged);
        }
        Some(Mode::ExactOut) if pool.quotes_exact_out(&fill.input) => {
            return exact_out_of().map_err(|r| Abstain::Refused(r.label()));
        }
        // An output pinned that the module does not invert: no number of
        // that side to judge.
        Some(Mode::ExactOut) => return Err(Abstain::Mode),
        None => {}
    }
    let exact_in = exact_in();
    let exact_out = pool.quotes_exact_out(&fill.input).then(exact_out_of);
    let tried: Vec<Judged> = [Some(&exact_in), exact_out.as_ref()]
        .into_iter()
        .flatten()
        .filter_map(|r| r.as_ref().ok().copied())
        .collect();
    if let Some(exact) = tried.iter().find(|j| j.exact()) {
        return Ok(*exact);
    }
    let Some(best) = tried
        .iter()
        .min_by_key(|j| j.bps().map_or(u64::MAX, i64::unsigned_abs))
        .copied()
    else {
        let refusal = match (&exact_in, &exact_out) {
            (Err(r), _) => r,
            (_, Some(Err(r))) => r,
            _ => &Refusal::Degenerate("no quote"),
        };
        return Err(Abstain::Refused(refusal.label()));
    };
    let pins = pool.info().pins(&pair, &fill.input);
    let inverted = exact_out.as_ref().is_some_and(Result::is_ok);
    if best.mode == Mode::ExactIn && pins && !inverted && best.module > best.program {
        return Err(Abstain::Mode);
    }
    Ok(best)
}

/// **The instructions sysvar of `tx` as its top-level instruction
/// `outer` reads it**: what the runtime writes in `Sysvar1nstructions…`,
/// each top-level instruction in order, its accounts flagged signer
/// (bit 0) and writable (bit 1) as the message says, its program and its
/// data, then the place of the one running. `None` where the source did
/// not say the signers ([`TxSeen::signers`]), or `outer` is not one of
/// its top-level instructions.
pub fn instructions_sysvar(tx: &TxSeen, outer: u16) -> Option<Vec<u8>> {
    let signers = usize::from(tx.signers?);
    let top: Vec<_> = tx
        .instructions
        .iter()
        .filter(|ix| ix.inner.is_none())
        .collect();
    if usize::from(outer) >= top.len() || top.len() > usize::from(u16::MAX) {
        return None;
    }
    let mut data = Vec::with_capacity(4 + top.len() * 64);
    data.extend_from_slice(&(top.len() as u16).to_le_bytes());
    data.resize(2 + 2 * top.len(), 0);
    for (n, ix) in top.iter().enumerate() {
        let at = u16::try_from(data.len()).ok()?;
        data[2 + 2 * n..4 + 2 * n].copy_from_slice(&at.to_le_bytes());
        data.extend_from_slice(&u16::try_from(ix.accounts.len()).ok()?.to_le_bytes());
        for &a in &ix.accounts {
            let i = usize::from(a);
            let signer = u8::from(i < signers);
            let writable = u8::from(tx.writable.get(i).copied().unwrap_or(false)) << 1;
            data.push(signer | writable);
            data.extend_from_slice(tx.keys.get(i)?.as_ref());
        }
        data.extend_from_slice(tx.keys.get(usize::from(ix.program))?.as_ref());
        data.extend_from_slice(&u16::try_from(ix.data.len()).ok()?.to_le_bytes());
        data.extend_from_slice(&ix.data);
    }
    data.extend_from_slice(&outer.to_le_bytes());
    Some(data)
}

/// **A swap's call as its program saw it**, owned: what [`Called`]
/// borrows ([`call_seen`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CallSeen {
    pub instructions: Vec<u8>,
    pub data: Vec<u8>,
    pub accounts: Vec<(Address, bool)>,
    pub height: Option<u8>,
    pub caller: Option<Address>,
}

impl CallSeen {
    /// The call, borrowed.
    pub fn called(&self) -> Called<'_> {
        Called {
            instructions: &self.instructions,
            data: &self.data,
            accounts: &self.accounts,
            height: self.height,
            caller: self.caller,
        }
    }
}

/// **The call of `program` in `tx` that names `pool`**, as that program
/// saw it: the instructions sysvar of the top-level instruction it ran
/// under ([`instructions_sysvar`]), its data, its accounts each with
/// whether the transaction signed it, how deep it ran, and the program
/// that called it (the nearest call before it, under the same top-level
/// instruction, one level up). `None` where the source did not say the
/// signers, or no call of `program` names `pool`, or more than one does.
pub fn call_seen(tx: &TxSeen, program: &Address, pool: &Address) -> Option<CallSeen> {
    let signers = usize::from(tx.signers?);
    let key = |i: u8| tx.keys.get(usize::from(i));
    let height_of = |ix: &dad_source::IxSeen| match ix.inner {
        None => Some(1),
        Some(_) => ix.stack_height.and_then(|h| u8::try_from(h).ok()),
    };
    let mut calls = tx.instructions.iter().enumerate().filter(|(_, ix)| {
        key(ix.program) == Some(program) && ix.accounts.iter().any(|a| key(*a) == Some(pool))
    });
    let (at, ix) = calls.next()?;
    if calls.next().is_some() {
        return None;
    }
    let accounts = ix
        .accounts
        .iter()
        .map(|&a| Some((*key(a)?, usize::from(a) < signers)))
        .collect::<Option<Vec<_>>>()?;
    let height = height_of(ix);
    let caller = match (ix.inner, height) {
        (Some(_), Some(h)) => tx.instructions[..at]
            .iter()
            .rev()
            .take_while(|up| up.outer == ix.outer)
            .find(|up| height_of(up) == h.checked_sub(1))
            .and_then(|up| key(up.program).copied()),
        _ => None,
    };
    Some(CallSeen {
        instructions: instructions_sysvar(tx, ix.outer)?,
        data: ix.data.clone(),
        accounts,
        height,
        caller,
    })
}

/// **`tx` as `dad_decode` reads it**: its calls, borrowed, in the order
/// they ran; what the feed does not carry (logs, lamports, the token
/// balances' decimals, the message's header) left out. Its token
/// balances are handed over only to a decoder that needs them
/// ([`balances`]).
pub fn calls(tx: &TxSeen) -> Vec<Call<'_>> {
    tx.instructions
        .iter()
        .map(|ix| Call {
            program: ix.program,
            accounts: &ix.accounts,
            data: &ix.data,
            outer: ix.outer,
            inner: ix.inner,
            height: ix.stack_height.and_then(|h| u8::try_from(h).ok()),
        })
        .collect()
}

/// **The fills the decoders of a build read of `tx` on `pool`**: each leg
/// a decoder wrote whose pool it is, at the trader's boundary (`vaults` the
/// pool's, [`named_before`]). None for a
/// transaction that failed, or whose parts do not agree.
pub fn decoded(
    decoders: &Decoders,
    scratch: &mut Scratch,
    tx: &TxSeen,
    pool: &Address,
    vaults: &[Address],
    calls_of: &SwapCalls,
) -> Vec<Fill> {
    if !tx.ok {
        return Vec::new();
    }
    let calls = calls(tx);
    // The token balances, where a decoder of a call that names the pool
    // reads them: the pool program whose swap names no mint, and the one
    // whose output's withholding only the balances say without the logs.
    let tokens = tx
        .instructions
        .iter()
        .any(|ix| {
            ix.accounts
                .iter()
                .any(|a| tx.keys.get(usize::from(*a)) == Some(pool))
                && tx
                    .keys
                    .get(usize::from(ix.program))
                    .and_then(|p| decoders.by_program(p))
                    .is_some_and(|d| d.needs().contains(Needs::TOKENS))
        })
        .then(|| balances(tx));
    let view = view(tx, &calls, tokens.as_deref());
    let decoded = decoders.decode(&view, scratch);
    if decoded.malformed().is_some() {
        return Vec::new();
    }
    decoded
        .legs()
        .iter()
        .filter(|leg| leg.pool == Some(*pool))
        .map(|leg| {
            let (side, unquoted) = stated(tx, leg.at.outer, leg.at.inner, &leg.program, calls_of);
            // Liquidity taken out of the pool before its swap, in the same
            // transaction, or coins given to a vault: the swap paid on what
            // it found then.
            let unquoted = unquoted.or_else(|| {
                named_before(tx, leg.at.outer, leg.at.inner, pool, vaults)
                    .then_some(Abstain::OtherCall)
            });
            // What its output withheld, read off balances that miss one.
            let unquoted = unquoted.or_else(|| {
                let swap = swap_of(tx, leg.at.outer, leg.at.inner, &leg.program, calls_of);
                let at = swap.map_or(leg.at, |(ix, _)| CallAt {
                    outer: ix.outer,
                    inner: ix.inner,
                });
                (tokens.is_some() && paid_unsaid(tx, decoded, at)).then_some(Abstain::Unsaid)
            });
            let mut fill = Fill {
                source: Source::Decoder,
                pool: *pool,
                input: leg.input.mint,
                amount_in: leg.input.atoms,
                output: leg.output.mint,
                amount_out: leg.output.atoms,
                side,
                unquoted,
                may_stop: false,
            };
            fill.may_stop = may_stop(
                tx,
                leg.at.outer,
                leg.at.inner,
                &leg.program,
                calls_of,
                &fill,
            );
            if fill.unquoted.is_none()
                && short(
                    tx,
                    leg.at.outer,
                    leg.at.inner,
                    &leg.program,
                    calls_of,
                    &fill,
                )
            {
                fill.unquoted = Some(Abstain::Short);
            }
            fill
        })
        .collect()
}

/// `tx` as `dad_decode` reads it, of its `calls` and its token balances.
fn view<'t>(tx: &'t TxSeen, calls: &'t [Call<'t>], tokens: Option<&'t [TokenBalance]>) -> Tx<'t> {
    Tx {
        signature: &tx.signature,
        slot: tx.slot,
        index: tx.index,
        block_time: None,
        ok: tx.ok,
        fee: 0,
        compute_units: None,
        keys: &tx.keys,
        header: Header::default(),
        calls,
        logs: None,
        lamports: None,
        tokens,
    }
}

/// **Whether the call at `swap` moved a Token-2022 mint into an account
/// whose balance before `tx` does not say** ([`Abstain::Unsaid`]): no
/// balance names it, so the transaction closed it, no call of the
/// transaction opened it, so it may have held some before, and what came in
/// is not what went out: some was there, or the mint withheld some.
fn paid_unsaid(tx: &TxSeen, decoded: &Decoded, swap: CallAt) -> bool {
    /// `InitializeAccount`, `InitializeAccount2` and `InitializeAccount3`.
    const OPENS: [u8; 3] = [1, 16, 18];
    let key = |at: u8| tx.keys.get(usize::from(at));
    let unsaid = |to: u8| {
        !tx.balances.iter().any(|b| key(to) == Some(&b.account))
            && !tx.instructions.iter().any(|ix| {
                key(ix.program) == Some(&TOKEN_2022_PROGRAM)
                    && ix.data.first().is_some_and(|d| OPENS.contains(d))
                    && ix.accounts.first() == Some(&to)
            })
            && {
                let moved = |of: fn(&Transfer) -> Option<u8>| -> u128 {
                    (decoded.transfers().iter())
                        .filter(|t| of(t) == Some(to))
                        .map(|t| u128::from(t.atoms))
                        .sum()
                };
                moved(|t| t.destination) != moved(|t| t.source)
            }
    };
    decoded.transfers().iter().any(|t| {
        t.program == TOKEN_2022_PROGRAM
            && t.destination.is_some_and(unsaid)
            && std::iter::successors(Some(t.at), |at| decoded.caller(*at)).any(|at| at == swap)
    })
}

/// **The token balances `tx` left, as `dad_decode` reads them**: each
/// account by its place among the keys, its mint, owner and program, and
/// its amount before and after. The feed carries no decimals: each says
/// 0, and a fill, which is in atoms, reads none. A balance of an account
/// that is no key is left out.
pub fn balances(tx: &TxSeen) -> Vec<TokenBalance> {
    tx.balances
        .iter()
        .filter_map(|b| {
            let account = tx.keys.iter().position(|k| *k == b.account)?;
            Some(TokenBalance {
                account: u8::try_from(account).ok()?,
                mint: b.mint,
                owner: Some(b.wallet),
                program: Some(b.token_program),
                decimals: 0,
                before: b.before,
                after: Some(b.amount),
            })
        })
        .collect()
}

/// **What `calls_of` says of the call of `tx` at `outer`, `inner`**: the
/// side its swap pins, and why it is not the module's to quote. Its swap
/// is the call itself or the nearest call it ran under, of the venue's
/// program `venue`, that the lists name (a leg a decoder reads at the
/// event its swap logged is the swap's; another program's call of the
/// same name is not); its route, the top-level instruction's program
/// where it is not the swap's own.
pub fn stated(
    tx: &TxSeen,
    outer: u16,
    inner: Option<u16>,
    venue: &Address,
    calls_of: &SwapCalls,
) -> (Option<Mode>, Option<Abstain>) {
    let Some((swap, route)) = swap_of(tx, outer, inner, venue, calls_of) else {
        return (None, None);
    };
    (
        calls_of.side(&swap.data),
        calls_of.unquoted(&swap.data, route).or_else(|| {
            let not_ours = calls_of.partnered(tx, swap)
                || calls_of.shared_away(tx, swap)
                || calls_of.waives(tx, swap);
            not_ours.then_some(Abstain::UnquotedCall)
        }),
    )
}

/// **Whether `fill` moved less on the side its swap pins than the swap
/// named** ([`Named`]): its swap the one [`stated`] reads, of the call of
/// `tx` at `outer`, `inner`.
pub fn short(
    tx: &TxSeen,
    outer: u16,
    inner: Option<u16>,
    venue: &Address,
    calls_of: &SwapCalls,
    fill: &Fill,
) -> bool {
    let Some(named) = swap_of(tx, outer, inner, venue, calls_of)
        .and_then(|(swap, _)| calls_of.named_amount(&swap.data))
    else {
        return false;
    };
    match fill.side {
        Some(Mode::ExactIn) => fill.amount_in < named,
        Some(Mode::ExactOut) => fill.amount_out < named,
        None => false,
    }
}

/// **Whether the swap of `fill` may have ended before the amount it
/// names** ([`SwapCalls::may_stop`]): its swap the one [`stated`] reads, of
/// the call of `tx` at `outer`, `inner`.
pub fn may_stop(
    tx: &TxSeen,
    outer: u16,
    inner: Option<u16>,
    venue: &Address,
    calls_of: &SwapCalls,
    fill: &Fill,
) -> bool {
    swap_of(tx, outer, inner, venue, calls_of)
        .is_some_and(|(swap, _)| calls_of.may_stop(&swap.data, fill.amount_in))
}

/// The swap [`stated`] reads, and its route.
fn swap_of<'t>(
    tx: &'t TxSeen,
    outer: u16,
    inner: Option<u16>,
    venue: &Address,
    calls_of: &SwapCalls,
) -> Option<(&'t dad_source::IxSeen, Option<&'t Address>)> {
    let program = |ix: &dad_source::IxSeen| tx.keys.get(usize::from(ix.program));
    let at = position(tx, outer, inner)?;
    let call = &tx.instructions[at];
    let under: Vec<&dad_source::IxSeen> = ran_under(tx, at)
        .into_iter()
        .map(|i| &tx.instructions[i])
        .collect();
    let swap = under
        .iter()
        .find(|ix| program(ix) == Some(venue) && calls_of.names(&ix.data))
        .copied()
        .unwrap_or(call);
    let top = under.last().filter(|ix| ix.inner.is_none());
    let route = top
        .and_then(|ix| program(ix))
        .filter(|p| Some(*p) != program(swap));
    Some((swap, route))
}

/// The place of the call of `tx` at `outer`, `inner` among its calls.
fn position(tx: &TxSeen, outer: u16, inner: Option<u16>) -> Option<usize> {
    tx.instructions
        .iter()
        .position(|ix| ix.outer == outer && ix.inner == inner)
}

/// **The call at `at`, then those it ran under**, nearest first, by their
/// places: each earlier call of its instruction less deep than the last,
/// and the top level.
fn ran_under(tx: &TxSeen, at: usize) -> Vec<usize> {
    let call = &tx.instructions[at];
    let mut under = vec![at];
    let mut height = call.stack_height;
    for (i, ix) in tx.instructions[..at].iter().enumerate().rev() {
        if ix.outer != call.outer {
            break;
        }
        match (ix.stack_height, height) {
            (Some(h), Some(below)) if h < below => {
                under.push(i);
                height = Some(h);
            }
            _ if ix.inner.is_none() => under.push(i),
            _ => {}
        }
    }
    under
}

/// **Whether `pool` or a token account of its (`vaults`, and those its
/// address owns) was named earlier in `tx` than the call at `outer`,
/// `inner`**, by a call that is neither that one nor one it ran under:
/// liquidity taken or added, fees claimed, a swap, a transfer straight
/// into a vault, by whatever program. The state the transaction found is
/// then not the one its swap found, and its fill is no measure of the
/// module on it ([`Abstain::OtherCall`]). A call after the swap changes
/// nothing it found.
pub fn named_before(
    tx: &TxSeen,
    outer: u16,
    inner: Option<u16>,
    pool: &Address,
    vaults: &[Address],
) -> bool {
    let Some(at) = position(tx, outer, inner) else {
        return false;
    };
    let under = ran_under(tx, at);
    let of_the_pool = |key: &Address| {
        key == pool
            || vaults.contains(key)
            || (tx.balances.iter()).any(|b| b.account == *key && b.wallet == *pool)
    };
    tx.instructions[..at].iter().enumerate().any(|(i, ix)| {
        !under.contains(&i)
            && (ix.accounts.iter())
                .filter_map(|a| tx.keys.get(usize::from(*a)))
                .any(of_the_pool)
    })
}

/// **Whether an account the pool reads may have moved in `tx` before the
/// swap on `pool`**: one of the pool's reads, whose owner `owner_of` says,
/// was handed writable to a call of that owner made before the first call
/// of the venue's `program` that names the pool, and not one it ran under
/// (a price its trader posts, then trades on). The state the transaction
/// found holds the account as it was before, and its fill is no measure of
/// the module on it ([`Abstain::OtherCall`]). The pool and its token
/// accounts are [`named_before`]'s.
pub fn moved_before(
    tx: &TxSeen,
    program: &Address,
    pool: &Address,
    owner_of: &dyn Fn(&Address) -> Option<Address>,
) -> bool {
    let key = |at: &u8| tx.keys.get(usize::from(*at));
    let Some(at) = tx.instructions.iter().position(|ix| {
        key(&ix.program) == Some(program) && ix.accounts.iter().any(|a| key(a) == Some(pool))
    }) else {
        return false;
    };
    let under = ran_under(tx, at);
    tx.instructions[..at].iter().enumerate().any(|(i, ix)| {
        !under.contains(&i)
            && (ix.accounts.iter())
                .filter(|a| tx.writable.get(usize::from(**a)).copied().unwrap_or(true))
                .filter_map(key)
                .any(|a| owner_of(a).as_ref() == key(&ix.program))
    })
}

/// **The fill of a one-instruction swap between two tokens on `pool`**,
/// of mints `pair`, from the token balances of `tx`: where its one swap
/// (`swaps`, every venue's, in the whole transaction) is the trade, and
/// what the fee payer's token accounts of the two mints gave and got is
/// exactly what the pool's got and gave. The pool's accounts are those its
/// own address owns and its vaults (`vaults`). None elsewhere: where any
/// other account of the two mints moved (a fee an aggregator took, a
/// second swap the venues' lists do not name, a transfer fee withheld),
/// what the payer moved is not the swap's; and a native side moves
/// lamports, which no token balance says: [`Abstain::NoFill`]. Nor where
/// the pool's `program` was called on the pool by more than the one call
/// (liquidity added or taken, fees claimed, a swap no list names, in the
/// same transaction): payer and pool then agree on a net the swap did
/// not move alone, which no balance splits ([`Abstain::OtherCall`]). The
/// same where a call outside the swap's, neither one it ran under nor one
/// it made, names a token account of the pool (a transfer straight into a
/// vault, by the payer or by another program): the pool's balance then
/// holds what the swap did not take (`beside_the_swap`).
pub fn from_balances(
    tx: &TxSeen,
    pool: &Address,
    program: &Address,
    pair: [Address; 2],
    vaults: &[Address],
    swaps: usize,
) -> Result<Fill, Abstain> {
    if !tx.ok || swaps != 1 {
        return Err(Abstain::NoFill);
    }
    let on_pool = tx
        .instructions
        .iter()
        .filter(|ix| {
            tx.keys.get(usize::from(ix.program)) == Some(program)
                && ix
                    .accounts
                    .iter()
                    .any(|a| tx.keys.get(usize::from(*a)) == Some(pool))
        })
        .count();
    if on_pool > 1 || beside_the_swap(tx, pool, program, vaults) {
        return Err(Abstain::OtherCall);
    }
    from_net(tx, pool, pair, vaults).ok_or(Abstain::NoFill)
}

/// The Stake program, and its `Withdraw`: lamports out of a stake account,
/// eight bytes little-endian past its tag. A pool of stake pays SOL so.
const STAKE_PROGRAM: Address =
    Address::from_str_const("Stake11111111111111111111111111111111111111");
const STAKE_WITHDRAW: [u8; 4] = [4, 0, 0, 0];

/// **The fills of `pool` read from what each swap's own call moved**: for
/// each call of `program` that names the pool and that `calls_of` lists,
/// the transfers, mints and burns of the pool's two mints made under it, at
/// whatever depth, and the lamports where a side of the `pair` is native
/// SOL (each mint with whether it is). So a leg of a route is read, a swap
/// that pays a fee to a third account, and one whose side is minted or
/// burnt, whatever else the transaction did.
///
/// **The trader** is told from the pool by who can move elsewhere: the
/// owner signed the transaction, or its accounts move outside the
/// program's calls too (a router's, at the hop before or after), and it is
/// neither the pool nor the owner of a vault. The fill is what the one
/// such owner gave of a mint, fees to third accounts in it, and got of the
/// other; or, where the output is delivered to another wallet, what the one
/// such owner gave and what the one other got. Where that leaves two
/// readings, where the trader got back some of what it gave or was paid in
/// more than one move, or got less of the output than another did (a
/// share of the fee sent to its own account, which
/// the balances do not tell from the price), where it gave in more than one
/// and the call does not name the sum, where a transfer's mint is not
/// known, or where the feed gives no depths to say which call made what,
/// none is read.
///
/// A swap a call named the pool or a vault before is not the module's to
/// measure ([`named_before`]), as for a decoder's leg.
#[expect(
    clippy::too_many_arguments,
    reason = "one pool of one transaction, and what its module says of it"
)]
pub fn from_transfers(
    decoders: &Decoders,
    scratch: &mut Scratch,
    tx: &TxSeen,
    pool: &Address,
    program: &Address,
    pair: [(Address, bool); 2],
    vaults: &[Address],
    calls_of: &SwapCalls,
) -> Vec<Fill> {
    if !tx.ok {
        return Vec::new();
    }
    let calls = calls(tx);
    let tokens = balances(tx);
    let decoded = decoders.decode(&view(tx, &calls, Some(&tokens)), scratch);
    if decoded.malformed().is_some() {
        return Vec::new();
    }
    let of_program = |at: CallAt| {
        position(tx, at.outer, at.inner)
            .and_then(|i| tx.keys.get(usize::from(tx.instructions[i].program)))
            == Some(program)
    };
    let mut fills = Vec::new();
    for (ix, at) in swaps_on(tx, decoded, pool, program, calls_of) {
        let Some((input, output)) = moved_by(tx, decoded, at, &of_program, pool, pair, vaults)
        else {
            continue;
        };
        let (side, unquoted) = stated(tx, ix.outer, ix.inner, program, calls_of);
        let unquoted = unquoted.or_else(|| {
            named_before(tx, ix.outer, ix.inner, pool, vaults).then_some(Abstain::OtherCall)
        });
        let unquoted = unquoted.or_else(|| paid_unsaid(tx, decoded, at).then_some(Abstain::Unsaid));
        let mut fill = Fill {
            source: Source::Transfers,
            pool: *pool,
            input: input.0,
            amount_in: input.1,
            output: output.0,
            amount_out: output.1,
            side,
            unquoted,
            may_stop: false,
        };
        fill.may_stop = may_stop(tx, ix.outer, ix.inner, program, calls_of, &fill);
        if fill.unquoted.is_none() && short(tx, ix.outer, ix.inner, program, calls_of, &fill) {
            fill.unquoted = Some(Abstain::Short);
        }
        fills.push(fill);
    }
    fills
}

/// **The mints the swaps of `pool` moved** in `tx`, each once: those of the
/// transfers, mints and burns made under the calls [`from_transfers`] reads.
/// Of a pool of several pairs they say which one was traded, whatever else
/// the transaction moved. None where a transfer's mint is not known, or the
/// feed gives no depths to say which call made what.
pub fn mints_traded(
    decoders: &Decoders,
    scratch: &mut Scratch,
    tx: &TxSeen,
    pool: &Address,
    program: &Address,
    calls_of: &SwapCalls,
) -> Vec<Address> {
    let calls = calls(tx);
    let tokens = balances(tx);
    let decoded = decoders.decode(&view(tx, &calls, Some(&tokens)), scratch);
    if !tx.ok || decoded.malformed().is_some() {
        return Vec::new();
    }
    let mut mints = Vec::new();
    for (_, swap) in swaps_on(tx, decoded, pool, program, calls_of) {
        let under = |at: CallAt| {
            std::iter::successors(Some(at), |at| decoded.caller(*at)).any(|at| at == swap)
        };
        for t in decoded.transfers() {
            if t.kind == Move::Lamports || !under(t.at) {
                continue;
            }
            match t.mint {
                Some(mint) if mints.contains(&mint) => {}
                Some(mint) => mints.push(mint),
                None => return Vec::new(),
            }
        }
    }
    mints
}

/// The calls of `program` that `calls_of` lists and that name `pool`, each
/// with where it stands, in the instructions whose depths the feed gave.
fn swaps_on<'t>(
    tx: &'t TxSeen,
    decoded: &'t Decoded,
    pool: &'t Address,
    program: &'t Address,
    calls_of: &'t SwapCalls,
) -> impl Iterator<Item = (&'t dad_source::IxSeen, CallAt)> {
    let key = |at: u8| tx.keys.get(usize::from(at));
    (tx.instructions.iter())
        .filter(move |ix| {
            key(ix.program) == Some(program)
                && calls_of.names(&ix.data)
                && ix.accounts.iter().any(|a| key(*a) == Some(pool))
                && !matches!(decoded.heights(ix.outer), None | Some(Heights::Guessed))
        })
        .map(|ix| {
            let at = CallAt {
                outer: ix.outer,
                inner: ix.inner,
            };
            (ix, at)
        })
}

/// What the trader gave and got under the call at `swap`
/// ([`from_transfers`]): each a mint and its atoms.
fn moved_by(
    tx: &TxSeen,
    decoded: &Decoded,
    swap: CallAt,
    of_program: &dyn Fn(CallAt) -> bool,
    pool: &Address,
    pair: [(Address, bool); 2],
    vaults: &[Address],
) -> Option<((Address, u64), (Address, u64))> {
    // The call at `at` and those it ran under, nearest first.
    let up = |at: CallAt| std::iter::successors(Some(at), |at| decoded.caller(*at));
    let key = |at: Option<u8>| tx.keys.get(usize::from(at?)).copied();
    let owns_a_vault = |owner: &Address| {
        vaults.contains(owner)
            || (tx.balances.iter()).any(|b| b.wallet == *owner && vaults.contains(&b.account))
    };
    let trades = |owner: &Address| {
        let signed = usize::from(tx.signers.unwrap_or(1));
        owner != pool
            && !owns_a_vault(owner)
            && (tx.keys.iter().take(signed).any(|k| k == owner)
                || decoded.transfers().iter().any(|t| {
                    (t.source_owner == Some(*owner) || t.destination_owner == Some(*owner))
                        && !up(t.at).any(of_program)
                }))
    };
    // What each owner gave and got of the pair's two mints.
    let mut owners: Vec<(Address, [Moved; 2])> = Vec::new();
    let mut moved = |owner: Address, side: usize, gave: u64, got: u64| {
        let at = match owners.iter().position(|(o, _)| *o == owner) {
            Some(at) => at,
            None => {
                owners.push((owner, Default::default()));
                owners.len() - 1
            }
        };
        let of = &mut owners[at].1[side];
        of.gave += u128::from(gave);
        of.got += u128::from(got);
        of.gives += usize::from(gave > 0);
        of.gets += usize::from(got > 0);
    };
    let native = pair.iter().position(|(_, native)| *native);
    for t in decoded.transfers() {
        if !up(t.at).any(|at| at == swap) {
            continue;
        }
        let side = match t.kind {
            Move::Lamports => native,
            _ => pair.iter().position(|(mint, _)| Some(*mint) == t.mint),
        };
        let Some(side) = side else {
            // A token move of no known mint may be a side.
            if t.kind != Move::Lamports && t.mint.is_none() {
                return None;
            }
            continue;
        };
        if let Some(from) = t.source {
            moved(t.source_owner.or(key(Some(from)))?, side, t.atoms, 0);
        }
        if let Some(to) = t.destination {
            // A Token-2022 mint's fee stays in the account, outside its
            // balance: what came in, where nothing else did.
            let withheld = match decoded.withheld().iter().find(|w| w.account == to) {
                Some(w) => {
                    let into = |t: &&Transfer| t.destination == Some(to);
                    if decoded.transfers().iter().filter(into).count() != 1 {
                        return None;
                    }
                    w.atoms
                }
                None => 0,
            };
            let got = t.atoms.checked_sub(withheld)?;
            moved(t.destination_owner.or(key(Some(to)))?, side, 0, got);
        }
    }
    if let Some(side) = native {
        for ix in &tx.instructions {
            let at = CallAt {
                outer: ix.outer,
                inner: ix.inner,
            };
            if key(Some(ix.program)) != Some(STAKE_PROGRAM)
                || !ix.data.starts_with(&STAKE_WITHDRAW)
                || !up(at).any(|at| at == swap)
            {
                continue;
            }
            let atoms = u64::from_le_bytes(ix.data.get(4..12)?.try_into().ok()?);
            let to = |i: usize| key(ix.accounts.get(i).copied());
            moved(to(0)?, side, atoms, 0);
            moved(to(1)?, side, 0, atoms);
        }
    }
    let everyone = owners.clone();
    owners.retain(|(owner, _)| trades(owner));
    // What `from` gave of a mint and `to` got of the other. Not where either
    // got some of what it gave, or was paid the other in more than one move:
    // a share of the fee sent back to the trader, or two swaps in one call,
    // which no move tells from the price. What was given in more than one
    // move is the input where the call names their sum: else one of them may
    // be a front end's cut on top of the venue's price.
    let named = |atoms: u64| {
        position(tx, swap.outer, swap.inner).is_some_and(|at| {
            (tx.instructions[at].data.windows(8)).any(|w| w == atoms.to_le_bytes())
        })
    };
    let read = |from: &[Moved; 2], (paid_to, to): &(Address, [Moved; 2])| {
        let of = (0..2).find(|&side| from[side].gave > 0 && to[1 - side].got > 0)?;
        let (paid, back) = (&from[of], &to[1 - of]);
        let mixed = paid.got > 0 || to[of].got > 0 || back.gave > 0 || back.gets != 1;
        (!mixed).then_some(())?;
        // More of the output went to another: this one's part is a share of
        // the fee, and the swap was that other's.
        let more =
            |(o, moved): &(Address, [Moved; 2])| o != paid_to && moved[1 - of].got > back.got;
        (!everyone.iter().any(more)).then_some(())?;
        let gave = u64::try_from(paid.gave).ok()?;
        (paid.gives == 1 || named(gave)).then_some(())?;
        Some((
            (pair[of].0, gave),
            (pair[1 - of].0, u64::try_from(back.got).ok()?),
        ))
    };
    let crosses = |of: &[Moved; 2]| (0..2).any(|side| of[side].gave > 0 && of[1 - side].got > 0);
    let mut crossed = owners.iter().filter(|(_, of)| crosses(of));
    match (crossed.next(), crossed.next()) {
        // One who crosses beside another who paid may be the pool's own
        // authority, which moves elsewhere too: the swap read backwards.
        (Some(one @ (who, of)), None) => {
            let paid =
                |(o, of): &(Address, [Moved; 2])| o != who && of.iter().any(|side| side.gave > 0);
            (!owners.iter().any(paid)).then(|| read(of, one))?
        }
        (Some(_), Some(_)) => None,
        // Delivered to another wallet than the one that paid.
        (None, _) => match owners.as_slice() {
            [a, b] => read(&a.1, b).xor(read(&b.1, a)),
            _ => None,
        },
    }
}

/// What one owner's accounts gave and got of one mint under a call, and in
/// how many moves each.
#[derive(Debug, Clone, Copy, Default)]
struct Moved {
    gave: u128,
    got: u128,
    gives: usize,
    gets: usize,
}

/// **Whether a call beside the swap names a token account of the pool**:
/// one the pool's address owns, or a vault, by the balances. The swap is
/// the call of `program` naming `pool`; the calls it ran under (a route
/// above it, the top-level instruction) and those it made (its own
/// transfers, deeper and after it in its instruction) are its own. Any
/// other call naming such an account may have moved it. Where the feed
/// gives no depths in the swap's instruction, that instruction is left
/// whole, and only the other top-level instructions are looked at.
fn beside_the_swap(tx: &TxSeen, pool: &Address, program: &Address, vaults: &[Address]) -> bool {
    let named: Vec<usize> = tx
        .balances
        .iter()
        .filter(|b| b.wallet == *pool || vaults.contains(&b.account))
        .filter_map(|b| tx.keys.iter().position(|k| *k == b.account))
        .collect();
    if named.is_empty() {
        return false;
    }
    let on = |ix: &dad_source::IxSeen, key: &Address| {
        ix.accounts
            .iter()
            .any(|a| tx.keys.get(usize::from(*a)) == Some(key))
    };
    let Some(at) = tx
        .instructions
        .iter()
        .position(|ix| tx.keys.get(usize::from(ix.program)) == Some(program) && on(ix, pool))
    else {
        return false;
    };
    let outer = tx.instructions[at].outer;
    let depth = |ix: &dad_source::IxSeen| match ix.inner {
        None => Some(1),
        Some(_) => ix.stack_height,
    };
    let same: Vec<usize> = (0..tx.instructions.len())
        .filter(|&i| tx.instructions[i].outer == outer)
        .collect();
    let mut own = vec![false; tx.instructions.len()];
    let depths: Option<Vec<u32>> = same.iter().map(|&i| depth(&tx.instructions[i])).collect();
    match (depth(&tx.instructions[at]), depths) {
        (Some(h), Some(_)) => {
            own[at] = true;
            // Made by it: after it, deeper, until a call as shallow.
            for &i in same.iter().filter(|&&i| i > at) {
                if depth(&tx.instructions[i]).is_none_or(|d| d <= h) {
                    break;
                }
                own[i] = true;
            }
            // Ran under: before it, each shallower than the last.
            let mut below = h;
            for &i in same.iter().rev().filter(|&&i| i < at) {
                if let Some(d) = depth(&tx.instructions[i]).filter(|d| *d < below) {
                    own[i] = true;
                    below = d;
                }
            }
        }
        _ => same.iter().for_each(|&i| own[i] = true),
    }
    tx.instructions
        .iter()
        .zip(own)
        .any(|(ix, own)| !own && ix.accounts.iter().any(|a| named.contains(&usize::from(*a))))
}

/// [`from_balances`]' fill, read from the net the balances say.
fn from_net(tx: &TxSeen, pool: &Address, pair: [Address; 2], vaults: &[Address]) -> Option<Fill> {
    let payer = tx.keys.first()?;
    let (mut trader, mut pooled) = ([0i128; 2], [0i128; 2]);
    for b in &tx.balances {
        let Some(at) = pair.iter().position(|m| *m == b.mint) else {
            continue;
        };
        let moved = i128::from(b.amount) - i128::from(b.before.unwrap_or(0));
        if b.wallet == *payer {
            trader[at] += moved;
        } else if b.wallet == *pool || vaults.contains(&b.account) {
            pooled[at] += moved;
        } else if moved != 0 {
            return None;
        }
    }
    if trader[0] != -pooled[0] || trader[1] != -pooled[1] {
        return None;
    }
    let (input, output) = match (trader[0].signum(), trader[1].signum()) {
        (-1, 1) => (0, 1),
        (1, -1) => (1, 0),
        _ => return None,
    };
    Some(Fill {
        source: Source::Balances,
        pool: *pool,
        input: pair[input],
        amount_in: u64::try_from(-trader[input]).ok()?,
        output: pair[output],
        amount_out: u64::try_from(trader[output]).ok()?,
        side: None,
        unquoted: None,
        may_stop: false,
    })
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::sync::Arc;

    use dad_source::{BalanceWrite, IxSeen};
    use dad_testkit::accounts::{address, Chain};
    use dad_testkit::vaults::VaultsSpec;
    use dad_testkit::{CLOCK, KIT_VAULTS};
    use dad_venue::{Account, Venue};

    use super::*;

    const BASE: Address = Address::new_from_array([0xB1; 32]);
    const QUOTE: Address = Address::new_from_array([0xB2; 32]);

    /// A pool of the kit's vaults at `fee_bps`, opened, and its chain.
    fn pool(fee_bps: u16) -> (Arc<dyn Pool>, Chain) {
        let spec = VaultsSpec::new(address("pool"), BASE, QUOTE, [1 << 40, 1 << 41]).fee(fee_bps);
        let mut chain = Chain::new();
        spec.put(&mut chain);
        let pool = KIT_VAULTS.open(&spec.candidate(), &chain).expect("opens");
        (pool, chain)
    }

    fn pays(pool: &dyn Pool, chain: &Chain, input: Address, amount: u64, mode: Mode) -> u64 {
        pool.quote(&Query {
            accounts: chain,
            clock: &CLOCK,
            input,
            amount,
            mode,
            walk: Walk::WIDEST,
        })
        .unwrap()
        .amount
    }

    fn fill(input: Address, amount_in: u64, output: Address, amount_out: u64) -> Fill {
        Fill {
            source: Source::Decoder,
            pool: address("pool"),
            input,
            amount_in,
            output,
            amount_out,
            side: None,
            unquoted: None,
            may_stop: false,
        }
    }

    /// **A transaction's instructions sysvar is the runtime's**: each
    /// top-level instruction in order, the inner ones left out, its
    /// accounts flagged signer (bit 0, the first `signers` keys) and
    /// writable (bit 1), its program and data, then the place of the one
    /// running. Unknown signers, or a place past the top level, say none.
    #[test]
    fn a_transactions_instructions_sysvar_is_the_runtimes() {
        let keys: Vec<Address> = (1..=5u8)
            .map(|n| Address::new_from_array([n; 32]))
            .collect();
        let ix = |program: u8, accounts: Vec<u8>, data: Vec<u8>, outer: u16, inner: Option<u16>| {
            IxSeen {
                program,
                accounts,
                data,
                outer,
                inner,
                stack_height: None,
            }
        };
        let tx = TxSeen {
            signature: [1; 64],
            slot: 9,
            index: 0,
            ok: true,
            keys: keys.clone(),
            writable: vec![true, true, false, false, false],
            signers: Some(1),
            instructions: vec![
                ix(3, vec![0, 1], vec![7, 8], 0, None),
                ix(4, vec![1, 2], vec![9], 0, Some(0)),
                ix(4, vec![2], vec![], 1, None),
            ],
            balances: Vec::new(),
        };
        let mut want: Vec<u8> = vec![2, 0, 0, 0, 0, 0];
        let first = want.len() as u16;
        want.extend_from_slice(&2u16.to_le_bytes());
        want.push(0b11);
        want.extend_from_slice(keys[0].as_ref());
        want.push(0b10);
        want.extend_from_slice(keys[1].as_ref());
        want.extend_from_slice(keys[3].as_ref());
        want.extend_from_slice(&2u16.to_le_bytes());
        want.extend_from_slice(&[7, 8]);
        let second = want.len() as u16;
        want.extend_from_slice(&1u16.to_le_bytes());
        want.push(0);
        want.extend_from_slice(keys[2].as_ref());
        want.extend_from_slice(keys[4].as_ref());
        want.extend_from_slice(&0u16.to_le_bytes());
        want[2..4].copy_from_slice(&first.to_le_bytes());
        want[4..6].copy_from_slice(&second.to_le_bytes());
        let running = |n: u16| [want.clone(), n.to_le_bytes().to_vec()].concat();
        assert_eq!(instructions_sysvar(&tx, 0), Some(running(0)));
        assert_eq!(instructions_sysvar(&tx, 1), Some(running(1)));
        assert_eq!(instructions_sysvar(&tx, 2), None, "past the top level");
        let unsigned = TxSeen {
            signers: None,
            ..tx
        };
        assert_eq!(instructions_sysvar(&unsigned, 0), None, "signers not said");
    }

    /// **A swap's call is read as its program saw it**: under a proxy that
    /// calls a route that calls the venue, the venue's call ran at height 3,
    /// called by the route, with its own data and its accounts flagged by
    /// the transaction's signers, on the sysvar of the top-level
    /// instruction it ran under; at the top level it ran at height 1,
    /// called by none. Heights the source did not say leave both unsaid;
    /// two calls on the pool, or none, give no call.
    ///
    /// Red where the caller is the proxy (the top level) or the call the
    /// route made after, or the height is not the call's own.
    #[test]
    fn a_swaps_call_is_read_as_its_program_saw_it() {
        let keys: Vec<Address> = (1..=6u8)
            .map(|n| Address::new_from_array([n; 32]))
            .collect();
        let (payer, pool, _, route, venue, token) =
            (keys[0], keys[1], keys[2], keys[3], keys[4], keys[5]);
        let ix = |program: u8, accounts: Vec<u8>, inner: Option<u16>, height: Option<u32>| IxSeen {
            program,
            accounts,
            data: vec![program, 9],
            outer: 1,
            inner,
            stack_height: height,
        };
        let tx = TxSeen {
            signature: [2; 64],
            slot: 9,
            index: 0,
            ok: true,
            keys,
            writable: vec![true, true, false, false, false, false],
            signers: Some(1),
            instructions: vec![
                IxSeen {
                    outer: 0,
                    ..ix(5, vec![], None, None)
                },
                ix(2, vec![0, 3, 1, 4], None, Some(1)),
                ix(3, vec![0, 1, 4], Some(0), Some(2)),
                ix(4, vec![1, 0], Some(1), Some(3)),
                ix(5, vec![1], Some(2), Some(4)),
                ix(3, vec![], Some(3), Some(3)),
            ],
            balances: Vec::new(),
        };
        let call = call_seen(&tx, &venue, &pool).expect("a call");
        assert_eq!(
            call,
            CallSeen {
                instructions: instructions_sysvar(&tx, 1).unwrap(),
                data: vec![4, 9],
                accounts: vec![(pool, false), (payer, true)],
                height: Some(3),
                caller: Some(route),
            }
        );
        assert_eq!(call.called().caller, Some(route));
        let top = TxSeen {
            instructions: vec![IxSeen {
                outer: 0,
                ..ix(4, vec![1, 0], None, None)
            }],
            ..tx.clone()
        };
        let at_top = call_seen(&top, &venue, &pool).expect("a call");
        assert_eq!((at_top.height, at_top.caller), (Some(1), None));
        let unsaid = TxSeen {
            instructions: tx
                .instructions
                .iter()
                .map(|i| IxSeen {
                    stack_height: None,
                    ..i.clone()
                })
                .collect(),
            ..tx.clone()
        };
        let unsaid = call_seen(&unsaid, &venue, &pool).expect("a call");
        assert_eq!((unsaid.height, unsaid.caller), (None, None));
        let twice = TxSeen {
            instructions: [
                tx.instructions.clone(),
                vec![ix(4, vec![1], Some(4), Some(3))],
            ]
            .concat(),
            ..tx.clone()
        };
        assert_eq!(call_seen(&twice, &venue, &pool), None);
        assert_eq!(call_seen(&tx, &token, &payer), None, "no call names it");
    }

    /// A pool of the kit's vaults whose program charges 20 bps more of
    /// what it pays a transaction of more than one top-level instruction.
    struct Priced(Arc<dyn Pool>);

    impl Priced {
        fn surcharged(quoted: dad_venue::Quoted, instructions: &[u8]) -> dad_venue::Quoted {
            let count = u16::from_le_bytes([instructions[0], instructions[1]]);
            let amount = if count > 1 {
                quoted.amount - quoted.amount * 20 / 10_000
            } else {
                quoted.amount
            };
            dad_venue::Quoted { amount, ..quoted }
        }
    }

    impl Pool for Priced {
        fn info(&self) -> &'static dad_venue::Info {
            self.0.info()
        }
        fn key(&self) -> Address {
            self.0.key()
        }
        fn pair(&self) -> dad_venue::Pair {
            self.0.pair()
        }
        fn reads(&self, input: &Address, walk: Walk, accounts: &dyn Accounts) -> Vec<Address> {
            self.0.reads(input, walk, accounts)
        }
        fn quote(&self, q: &Query<'_>) -> Result<dad_venue::Quoted, Refusal> {
            self.0.quote(q)
        }
        fn prices_caller(&self) -> bool {
            true
        }
        fn quote_called(
            &self,
            q: &Query<'_>,
            called: &Called<'_>,
        ) -> Result<dad_venue::Quoted, Refusal> {
            Ok(Self::surcharged(self.0.quote(q)?, called.instructions))
        }
        fn at_spot(&self, q: &Query<'_>) -> Result<u64, Refusal> {
            self.0.at_spot(q)
        }
        fn leg(
            &self,
            req: &dad_venue::LegReq,
            accounts: &dyn Accounts,
            clock: &Clock,
        ) -> Result<dad_venue::Leg, dad_venue::Decline> {
            self.0.leg(req, accounts, clock)
        }
    }

    /// **A fill shows a price where what a basis point is of it passes the
    /// rounding**: not a small one, nor one of many times what the pool has;
    /// nor, judged on what went in, one of few atoms in, whatever it pays
    /// (red: what it pays looked at alone).
    #[test]
    fn a_fill_shows_a_price_where_a_basis_point_of_it_does() {
        let (pool, chain) = pool(25);
        let shows = |amount, side| {
            let mut f = fill(BASE, amount, QUOTE, 1);
            f.side = side;
            shows_price(&*pool, &chain, &CLOCK, &f, None)
        };
        let exact_in = Some(Mode::ExactIn);
        assert!(shows(1_000_000, exact_in));
        assert!(!shows(9_999, exact_in));
        for side in [Some(Mode::ExactOut), None] {
            assert!(shows(1_000_000, side) && !shows(49_999, side));
        }
        // A pool of a million atoms: a trade of it shows, one of a million
        // times it does not.
        let spec = VaultsSpec::new(address("small"), BASE, QUOTE, [1 << 20, 1 << 21]).fee(25);
        let mut chain = Chain::new();
        spec.put(&mut chain);
        let small = KIT_VAULTS.open(&spec.candidate(), &chain).expect("opens");
        let shows = |amount| {
            let f = fill(BASE, amount, QUOTE, 1);
            shows_price(&*small, &chain, &CLOCK, &f, None)
        };
        assert!(shows(1 << 20) && !shows(1 << 40));
    }

    /// **A pool whose program prices its caller is judged as the fill's
    /// transaction calls it**: the fill a two-instruction transaction paid,
    /// 20 bps short of the pool's own quote, is exact on that
    /// transaction's sysvar, past the bar on a one-instruction one, and not
    /// judged without one (`caller`). A pool that prices no caller is
    /// judged on its quote whatever the sysvar says.
    ///
    /// Red where the sysvar is not handed to the pool: the fill reads 20
    /// bps under the quote.
    #[test]
    fn a_pool_that_prices_its_caller_is_judged_as_the_fills_transaction() {
        let (inner, chain) = pool(25);
        let priced = Priced(inner.clone());
        let full = pays(&*inner, &chain, BASE, 1_000_000, Mode::ExactIn);
        let paid = full - full * 20 / 10_000;
        let mut f = fill(BASE, 1_000_000, QUOTE, paid);
        f.side = Some(Mode::ExactIn);
        let sysvar = |count: u16| {
            let mut s = count.to_le_bytes().to_vec();
            s.extend_from_slice(&[0, 0]);
            s
        };
        let (two_ix, one_ix) = (sysvar(2), sysvar(1));
        let call = |instructions| Called {
            instructions,
            data: &[],
            accounts: &[],
            height: Some(2),
            caller: None,
        };
        assert_eq!(judge(&priced, &chain, &CLOCK, &f), Err(Abstain::Caller));
        assert_eq!(
            judge_called(&priced, &chain, &CLOCK, &f, None),
            Err(Abstain::Caller)
        );
        let two = judge_called(&priced, &chain, &CLOCK, &f, Some(&call(&two_ix))).unwrap();
        assert!(two.exact(), "{two:?}");
        let one = judge_called(&priced, &chain, &CLOCK, &f, Some(&call(&one_ix))).unwrap();
        assert_eq!((one.module, one.program), (full, paid));
        let plain = judge_called(&*inner, &chain, &CLOCK, &f, Some(&call(&two_ix))).unwrap();
        assert_eq!((plain.module, plain.program), (full, paid));
    }

    /// A fill the module quotes to the atom is exact, either side.
    #[test]
    fn a_fill_quoted_to_the_atom_is_exact_on_either_side() {
        let (pool, chain) = pool(25);
        let out = pays(&*pool, &chain, BASE, 1_000_000, Mode::ExactIn);
        let j = judge(&*pool, &chain, &CLOCK, &fill(BASE, 1_000_000, QUOTE, out)).unwrap();
        assert!(j.exact());
        assert_eq!(j.mode, Mode::ExactIn);
        // The output asked for, the input it cost.
        let cost = pays(&*pool, &chain, BASE, 777_777, Mode::ExactOut);
        let j = judge(&*pool, &chain, &CLOCK, &fill(BASE, cost, QUOTE, 777_777)).unwrap();
        assert!(j.exact(), "{j:?}");
    }

    /// **A correct high fee is no fault.** A pool that charges
    /// 9 % and fills what its module quotes is exact.
    #[test]
    fn a_nine_percent_fee_that_fills_as_quoted_is_exact() {
        let (pool, chain) = pool(900);
        let amount = 50_000_000;
        let out = pays(&*pool, &chain, QUOTE, amount, Mode::ExactIn);
        let at_none = {
            let (free, chain) = self::pool(0);
            pays(&*free, &chain, QUOTE, amount, Mode::ExactIn)
        };
        assert!(
            out * 100 < at_none * 92,
            "the fee is 9 %: {out} of {at_none}"
        );
        let j = judge(&*pool, &chain, &CLOCK, &fill(QUOTE, amount, BASE, out)).unwrap();
        assert!(j.exact());
        assert_eq!(j.bps(), Some(0));
    }

    /// A program that pays less than the module quotes reads over, by how
    /// much; one that pays more reads under.
    #[test]
    fn a_fill_short_of_the_quote_reads_over_and_one_past_it_under() {
        let (pool, chain) = pool(25);
        let out = pays(&*pool, &chain, BASE, 1_000_000_000, Mode::ExactIn);
        let short = judge(
            &*pool,
            &chain,
            &CLOCK,
            &fill(BASE, 1_000_000_000, QUOTE, out - out / 100),
        )
        .unwrap();
        assert!(!short.exact());
        assert_eq!(short.bps(), Some(101), "{short:?}");
        let past = judge(
            &*pool,
            &chain,
            &CLOCK,
            &fill(BASE, 1_000_000_000, QUOTE, out + out / 100),
        )
        .unwrap();
        assert!(past.bps().unwrap() < 0, "{past:?}");
    }

    #[test]
    fn mints_of_another_pool_and_a_state_that_refuses_are_not_judged() {
        let (pool, chain) = pool(25);
        let other = Address::new_from_array([9; 32]);
        assert_eq!(
            judge(&*pool, &chain, &CLOCK, &fill(BASE, 10, other, 10)),
            Err(Abstain::NotThePool)
        );
        let empty: HashMap<Address, Account> = HashMap::new();
        assert_eq!(
            judge(&*pool, &empty, &CLOCK, &fill(BASE, 10, QUOTE, 10)).map_err(|a| a.label()),
            Err("refused:not_held")
        );
    }

    fn tx(balances: Vec<BalanceWrite>) -> TxSeen {
        let payer = address("payer");
        TxSeen {
            signature: [1; 64],
            slot: 10,
            index: 0,
            ok: true,
            keys: vec![payer, KIT_VAULTS.info().program],
            writable: vec![true, false],
            signers: None,
            instructions: vec![IxSeen {
                program: 1,
                accounts: vec![],
                data: vec![0],
                outer: 0,
                inner: None,
                stack_height: Some(1),
            }],
            balances,
        }
    }

    fn balance(wallet: &str, mint: Address, before: Option<u64>, after: u64) -> BalanceWrite {
        BalanceWrite {
            account: address(&format!("{wallet} {mint}")),
            mint,
            wallet: address(wallet),
            token_program: Address::default(),
            amount: after,
            before,
            slot: 10,
            tx_index: 0,
        }
    }

    /// The payer's two balances of the pool's mints say the fill, where
    /// the pool's accounts (its own, or its vaults) moved exactly the
    /// other way; a third wallet that moved one of the two mints (a fee an
    /// aggregator took from the payer, a second swap no list names) says it
    /// is not the swap's, and so does a pool that did not get what the
    /// payer gave.
    #[test]
    fn a_one_instruction_swap_between_two_tokens_is_read_from_the_payers_balances() {
        let pool = address("pool");
        let vault = address("vault of the quote");
        let swap = vec![
            balance("payer", BASE, Some(5_000), 4_000),
            balance("payer", QUOTE, None, 1_990),
            balance("pool", BASE, Some(100_000), 101_000),
            BalanceWrite {
                account: vault,
                ..balance("authority", QUOTE, Some(200_000), 198_010)
            },
            balance("someone", address("other mint"), Some(0), 7),
        ];
        let read = |b: Vec<BalanceWrite>, vaults: &[Address], swaps| {
            from_balances(
                &tx(b),
                &pool,
                &KIT_VAULTS.info().program,
                [BASE, QUOTE],
                vaults,
                swaps,
            )
        };
        let f = read(swap.clone(), &[vault], 1).unwrap();
        assert_eq!(
            (f.input, f.amount_in, f.output, f.amount_out, f.source),
            (BASE, 1_000, QUOTE, 1_990, Source::Balances)
        );
        assert_eq!(
            read(swap.clone(), &[vault], 2),
            Err(Abstain::NoFill),
            "two swaps"
        );
        assert_eq!(
            read(swap.clone(), &[], 1),
            Err(Abstain::NoFill),
            "a vault not named"
        );
        // A tenth of the payer's input to a fee wallet.
        let mut fee = swap.clone();
        fee[0] = balance("payer", BASE, Some(5_000), 3_900);
        fee.push(balance("platform", BASE, Some(0), 100));
        assert_eq!(read(fee, &[vault], 1), Err(Abstain::NoFill), "a fee taken");
        // The pool got less than the payer gave: withheld on the way.
        let mut short = swap.clone();
        short[2] = balance("pool", BASE, Some(100_000), 100_999);
        assert_eq!(
            read(short, &[vault], 1),
            Err(Abstain::NoFill),
            "not what the payer gave"
        );
        // Two other wallets moved the pool's coin between them (an
        // aggregator's account on the way): the transaction did more than
        // the one swap, though payer and pool agree.
        let mut more = swap;
        more.push(balance("router account", BASE, Some(50), 43));
        more.push(balance("fee account", BASE, Some(0), 7));
        assert_eq!(
            read(more, &[vault], 1),
            Err(Abstain::NoFill),
            "others moved the coin"
        );
        let native = vec![balance("payer", BASE, Some(5_000), 4_000)];
        assert_eq!(read(native, &[vault], 1), Err(Abstain::NoFill));
    }

    /// **A swap whose pool its program was also called on is not judged
    /// on the net** (`other_call`). The payer swaps 1 000 of the base for
    /// 1 990 of the quote and, in the same transaction, adds 300 of each
    /// to the pool: payer and pool agree on 1 300 in for 1 690 out, which
    /// the program did not pay for 1 300; the same when the deposit is
    /// made from inside another program. A second call of the program on
    /// another pool, or a route's call above the swap naming the pool, is
    /// not one: the swap is read.
    #[test]
    fn a_swap_beside_another_call_of_its_program_on_the_pool_is_not_judged() {
        let (payer, program, route) = (
            address("payer"),
            KIT_VAULTS.info().program,
            address("route"),
        );
        let (pool, other) = (address("pool"), address("other pool"));
        let call = |program: u8, accounts: Vec<u8>, data: u8, outer: u16| IxSeen {
            program,
            accounts,
            data: vec![data],
            outer,
            inner: None,
            stack_height: Some(1),
        };
        let shape = |second: IxSeen, balances: Vec<BalanceWrite>| TxSeen {
            keys: vec![payer, program, pool, other, route],
            writable: vec![true; 5],
            instructions: vec![call(1, vec![0, 2], 0, 0), second],
            ..tx(balances)
        };
        let net = |base_in: u64, quote_out: u64| {
            vec![
                balance("payer", BASE, Some(5_000), 5_000 - base_in),
                balance("payer", QUOTE, Some(0), quote_out),
                balance("pool", BASE, Some(100_000), 100_000 + base_in),
                balance("pool", QUOTE, Some(200_000), 200_000 - quote_out),
            ]
        };
        let read = |tx: &TxSeen| from_balances(tx, &pool, &program, [BASE, QUOTE], &[], 1);
        // The deposit beside the swap: the net is not the swap's.
        let deposit = shape(call(1, vec![0, 2], 9, 1), net(1_300, 1_690));
        assert_eq!(read(&deposit), Err(Abstain::OtherCall));
        // The deposit made from inside another program (a vault's call
        // into the pool's program) is a call on the pool too.
        let mut inside = shape(call(4, vec![0, 2], 1, 1), net(1_300, 1_690));
        let mut cpi = call(1, vec![0, 2], 9, 1);
        cpi.inner = Some(0);
        cpi.stack_height = Some(2);
        inside.instructions.push(cpi);
        assert_eq!(read(&inside), Err(Abstain::OtherCall), "a deposit inside");
        // The same call on another pool is that pool's.
        let elsewhere = shape(call(1, vec![0, 3], 9, 1), net(1_000, 1_990));
        let f = read(&elsewhere).unwrap();
        assert_eq!((f.amount_in, f.amount_out), (1_000, 1_990));
        // A route above the swap names the pool and is another program.
        let mut routed = shape(call(4, vec![0, 2], 1, 0), net(1_000, 1_990));
        routed.instructions[0].inner = Some(0);
        routed.instructions[0].stack_height = Some(2);
        routed.instructions.swap(0, 1);
        let f = read(&routed).unwrap();
        assert_eq!((f.amount_in, f.amount_out), (1_000, 1_990));
    }

    /// **A swap beside a transfer straight into a vault is not judged on
    /// the net** (`other_call`). The payer swaps 1 000 of the base for
    /// 1 990 of the quote, the program's own two transfers under the swap,
    /// and in the same transaction sends 300 more of the base into the
    /// pool's vault: payer and pool agree on 1 300 in for 1 990 out, which
    /// the program did not pay. The same where the transfer is made from
    /// inside another program, or by a route above the swap after it. The
    /// swap's own transfers, and a route above it naming the vaults, are
    /// the swap's: it is read. Without depths in the swap's instruction,
    /// that instruction is left whole.
    #[test]
    fn a_swap_beside_a_transfer_into_its_vault_is_not_judged() {
        let (payer, program, pool, token, route) = (
            address("payer"),
            KIT_VAULTS.info().program,
            address("pool"),
            address("token program"),
            address("route"),
        );
        let (vault_base, vault_quote, payer_base) = (
            address(&format!("pool {BASE}")),
            address(&format!("pool {QUOTE}")),
            address(&format!("payer {BASE}")),
        );
        let ix = |program: u8, accounts: Vec<u8>, outer: u16, inner: Option<u16>, h: u32| IxSeen {
            program,
            accounts,
            data: vec![0],
            outer,
            inner,
            stack_height: Some(h),
        };
        let net = |base_in: u64, quote_out: u64| {
            vec![
                balance("payer", BASE, Some(5_000), 5_000 - base_in),
                balance("payer", QUOTE, Some(0), quote_out),
                balance("pool", BASE, Some(100_000), 100_000 + base_in),
                balance("pool", QUOTE, Some(200_000), 200_000 - quote_out),
            ]
        };
        // keys: payer 0, program 1, pool 2, token 3, vaults 4 and 5, the
        // payer's base 6, a route 7.
        let shape = |instructions: Vec<IxSeen>, balances: Vec<BalanceWrite>| TxSeen {
            keys: vec![
                payer,
                program,
                pool,
                token,
                vault_base,
                vault_quote,
                payer_base,
                route,
            ],
            writable: vec![true; 8],
            instructions,
            ..tx(balances)
        };
        let swap = || {
            vec![
                ix(1, vec![0, 2, 4, 5, 6], 0, None, 1),
                ix(3, vec![6, 4, 0], 0, Some(0), 2),
                ix(3, vec![5, 6, 2], 0, Some(1), 2),
            ]
        };
        let read = |tx: &TxSeen| from_balances(tx, &pool, &program, [BASE, QUOTE], &[], 1);
        let f = read(&shape(swap(), net(1_000, 1_990))).unwrap();
        assert_eq!(
            (f.amount_in, f.amount_out),
            (1_000, 1_990),
            "the swap alone"
        );
        // The transfer into the vault beside the swap.
        let mut beside = swap();
        beside.push(ix(3, vec![6, 4, 0], 1, None, 1));
        assert_eq!(
            read(&shape(beside, net(1_300, 1_990))),
            Err(Abstain::OtherCall)
        );
        // Made from inside another program.
        let mut inside = swap();
        inside.push(ix(7, vec![0], 1, None, 1));
        inside.push(ix(3, vec![6, 4, 0], 1, Some(0), 2));
        assert_eq!(
            read(&shape(inside, net(1_300, 1_990))),
            Err(Abstain::OtherCall),
            "a transfer inside"
        );
        // A route above the swap, naming the vaults, is the swap's; a
        // transfer of the route's into a vault after the swap is not.
        let routed = || {
            vec![
                ix(7, vec![0, 2, 4, 5, 6], 0, None, 1),
                ix(1, vec![0, 2, 4, 5, 6], 0, Some(0), 2),
                ix(3, vec![6, 4, 0], 0, Some(1), 3),
                ix(3, vec![5, 6, 2], 0, Some(2), 3),
            ]
        };
        let f = read(&shape(routed(), net(1_000, 1_990))).unwrap();
        assert_eq!((f.amount_in, f.amount_out), (1_000, 1_990), "routed");
        let mut after = routed();
        after.push(ix(3, vec![6, 4, 0], 0, Some(3), 2));
        assert_eq!(
            read(&shape(after.clone(), net(1_300, 1_990))),
            Err(Abstain::OtherCall),
            "the route's transfer after the swap"
        );
        // No depths: the swap's instruction is left whole.
        for i in after.iter_mut().filter(|i| i.inner.is_some()) {
            i.stack_height = None;
        }
        assert!(read(&shape(after, net(1_300, 1_990))).is_ok(), "no depths");
    }

    /// **A pool of the kit's vaults whose module is bent**: its exact-in
    /// quotes `in_bps` over the kit's, its exact-out ones ask `out_bps`
    /// under, and it prices an output pinned only where it `inverts`.
    struct Bent {
        inner: Arc<dyn Pool>,
        in_bps: u64,
        out_bps: u64,
        inverts: bool,
    }

    impl Pool for Bent {
        fn info(&self) -> &'static dad_venue::Info {
            self.inner.info()
        }

        fn key(&self) -> Address {
            self.inner.key()
        }

        fn pair(&self) -> dad_venue::Pair {
            self.inner.pair()
        }

        fn quotes_exact_out(&self, input: &Address) -> bool {
            self.inverts && self.inner.quotes_exact_out(input)
        }

        fn reads(&self, input: &Address, walk: Walk, accounts: &dyn Accounts) -> Vec<Address> {
            self.inner.reads(input, walk, accounts)
        }

        fn quote(&self, q: &Query<'_>) -> Result<dad_venue::Quoted, Refusal> {
            if q.mode == Mode::ExactOut && !self.inverts {
                return Err(Refusal::Unsupported("bent"));
            }
            let mut quoted = self.inner.quote(q)?;
            quoted.amount = match q.mode {
                Mode::ExactIn => quoted.amount + quoted.amount * self.in_bps / 10_000,
                Mode::ExactOut => quoted.amount - quoted.amount * self.out_bps / 10_000,
            };
            Ok(quoted)
        }

        fn at_spot(&self, q: &Query<'_>) -> Result<u64, Refusal> {
            self.inner.at_spot(q)
        }

        fn leg(
            &self,
            req: &dad_venue::LegReq,
            accounts: &dyn Accounts,
            clock: &Clock,
        ) -> Result<dad_venue::Leg, dad_venue::Decline> {
            self.inner.leg(req, accounts, clock)
        }
    }

    fn bent(in_bps: u64, out_bps: u64, inverts: bool) -> (Bent, Chain) {
        let (inner, chain) = pool(25);
        let bent = Bent {
            inner,
            in_bps,
            out_bps,
            inverts,
        };
        (bent, chain)
    }

    /// Whether `j` passes the bars of the kit's vaults' kind.
    fn breaches(pool: &dyn Pool, j: &Judged) -> bool {
        let (quoted, truth) = j.compared();
        crate::bars::model_breach(&crate::bars::Bars::of(pool.info().kind), quoted, truth).is_some()
    }

    /// **The side the instruction pinned is the side judged**: a module
    /// whose exact-in quotes 10 bps over what the program pays, on fills
    /// whose input was pinned, breaches on every one, though the output
    /// side it prices to the atom would have matched each. Where the side
    /// is not known, a module bent on both sides breaches still; one bent
    /// on the exact-in side alone matches on the other, which a fill of an
    /// unknown side may have been.
    ///
    /// Red where the known side is not the one judged: every fill exact.
    #[test]
    fn the_side_the_instruction_pinned_is_the_side_judged() {
        let (pool, chain) = bent(10, 0, true);
        let mut red = 0;
        for n in 1..=200u64 {
            let amount = n * 7_919_003;
            let out = pays(&*pool.inner, &chain, BASE, amount, Mode::ExactIn);
            let f = Fill {
                side: Some(Mode::ExactIn),
                ..fill(BASE, amount, QUOTE, out)
            };
            let j = judge(&pool, &chain, &CLOCK, &f).unwrap();
            assert_eq!(j.mode, Mode::ExactIn);
            red += usize::from(breaches(&pool, &j));
        }
        assert_eq!(red, 200, "breaches of 200");
        let amount = 1_000_000_000;
        let out = pays(&*pool.inner, &chain, BASE, amount, Mode::ExactIn);
        let unknown = judge(&pool, &chain, &CLOCK, &fill(BASE, amount, QUOTE, out)).unwrap();
        assert!(!breaches(&pool, &unknown), "{unknown:?}");
        let (both, chain) = bent(10, 10, true);
        let out = pays(&*both.inner, &chain, BASE, amount, Mode::ExactIn);
        let j = judge(&both, &chain, &CLOCK, &fill(BASE, amount, QUOTE, out)).unwrap();
        assert!(breaches(&both, &j), "{j:?}");
        // The output pinned: the exact-out side alone, bent or not.
        let (pool, chain) = bent(0, 10, true);
        let cost = pays(&*pool.inner, &chain, BASE, 777_777_777, Mode::ExactOut);
        let f = Fill {
            side: Some(Mode::ExactOut),
            ..fill(BASE, cost, QUOTE, 777_777_777)
        };
        let j = judge(&pool, &chain, &CLOCK, &f).unwrap();
        assert_eq!(j.mode, Mode::ExactOut);
        assert!(breaches(&pool, &j), "{j:?}");
    }

    /// **An output pinned that the module does not invert is not judged**
    /// (`mode`): the module's exact-in quote over what the program paid
    /// says nothing of an instruction that pinned the output, the side
    /// stated or not; a quote under it is judged where the side is not
    /// stated, as a breach of the module's would be on either side, and
    /// not where the output is stated pinned.
    ///
    /// Red where the abstention is lost: an over-quote judged.
    #[test]
    fn an_output_pinned_that_the_module_does_not_invert_is_not_judged() {
        let (pool, chain) = bent(0, 0, false);
        assert!(pool.info().pins(&pool.pair(), &BASE));
        let amount = 1_000_000_000;
        let out = pays(&*pool.inner, &chain, BASE, amount, Mode::ExactIn);
        // Paid 1 % less than the module quotes: what an output pinned
        // under the quote gives.
        let short = fill(BASE, amount, QUOTE, out - out / 100);
        assert_eq!(judge(&pool, &chain, &CLOCK, &short), Err(Abstain::Mode));
        let stated = Fill {
            side: Some(Mode::ExactOut),
            ..short
        };
        assert_eq!(judge(&pool, &chain, &CLOCK, &stated), Err(Abstain::Mode));
        let past = fill(BASE, amount, QUOTE, out + out / 100);
        assert!(judge(&pool, &chain, &CLOCK, &past).is_ok_and(|j| j.bps().unwrap() < 0));
        // Stated pinned, not even an under-quote is the module's to judge.
        let stated = Fill {
            side: Some(Mode::ExactOut),
            ..past
        };
        assert_eq!(judge(&pool, &chain, &CLOCK, &stated), Err(Abstain::Mode));
    }

    /// **A call that names a cut of its own on top of the venue's fees**
    /// is not the module's to quote where the cut is more than nothing:
    /// a rate of zero, data too short to hold it, or another call, say
    /// nothing; the call's side is still its own.
    #[test]
    fn a_call_that_names_a_cut_of_its_own_is_quoted_only_at_zero() {
        let calls = SwapCalls {
            exact_in: &[&[1, 1]],
            surcharged: &[Named {
                call: &[1, 1],
                at: 4,
            }],
            ..SwapCalls::default()
        };
        let data = |rate: u64| {
            let mut d = vec![1, 1, 0, 0];
            d.extend_from_slice(&rate.to_le_bytes());
            d
        };
        assert_eq!(calls.unquoted(&data(0), None), None);
        assert_eq!(
            calls.unquoted(&data(5_000), None),
            Some(Abstain::UnquotedCall)
        );
        assert_eq!(
            calls.unquoted(&data(1 << 56), None),
            Some(Abstain::UnquotedCall)
        );
        assert_eq!(calls.unquoted(&data(5_000)[..11], None), None, "cut short");
        assert_eq!(
            calls.unquoted(&[2, 1, 0, 0, 9, 9, 9, 9, 9, 9, 9, 9], None),
            None
        );
        assert_eq!(calls.side(&data(5_000)), Some(Mode::ExactIn));
        assert!(calls.names(&data(5_000)));
    }

    /// **A call that names a partner** is not the module's to quote, for it
    /// is charged at the partner's rates: one that names none is, and one
    /// too short to say, or of none of the lists, says nothing.
    #[test]
    fn a_call_that_names_a_partner_is_not_quoted() {
        let none = Address::default();
        let calls = SwapCalls {
            exact_in: &[&[1, 1]],
            partner: Some(Partner { at: 2, none }),
            ..SwapCalls::default()
        };
        let venue = IDENTITY.programs[0];
        let tx = |data: Vec<u8>, accounts: Vec<u8>| TxSeen {
            signature: [3; 64],
            slot: 10,
            index: 0,
            ok: true,
            keys: vec![address("payer"), address("partner"), none, venue],
            writable: vec![true, false, false, false],
            signers: None,
            instructions: vec![IxSeen {
                program: 3,
                accounts,
                data,
                outer: 0,
                inner: None,
                stack_height: Some(1),
            }],
            balances: vec![],
        };
        let said = |data, accounts| stated(&tx(data, accounts), 0, None, &venue, &calls);
        let pinned = Some(Mode::ExactIn);
        assert_eq!(said(vec![1, 1], vec![0, 0, 2]), (pinned, None));
        assert_eq!(
            said(vec![1, 1], vec![0, 0, 1]),
            (pinned, Some(Abstain::UnquotedCall))
        );
        assert_eq!(said(vec![1, 1], vec![1, 1]), (pinned, None), "cut short");
        assert_eq!(said(vec![2, 1], vec![0, 0, 1]), (None, None));
    }

    /// **An account the pool reads that the transaction moved before its
    /// swap** makes the fill no measure of the state before: a price its
    /// trader posted. One its owner was not handed, or not writable, or
    /// after the swap, is as the state before says.
    #[test]
    fn a_price_posted_before_the_swap_is_told() {
        let (venue, oracle) = (address("venue"), address("oracle program"));
        let call = |program: u8, accounts: Vec<u8>, outer: u16, inner: Option<u16>| IxSeen {
            program,
            accounts,
            data: vec![1],
            outer,
            inner,
            stack_height: Some(1 + u32::from(inner.is_some())),
        };
        let said = |writable: bool, instructions: Vec<IxSeen>| {
            let tx = TxSeen {
                signature: [3; 64],
                slot: 10,
                index: 0,
                ok: true,
                keys: vec![
                    address("pool"),
                    address("price"),
                    venue,
                    oracle,
                    address("route"),
                ],
                writable: vec![true, writable, false, false, false],
                signers: None,
                instructions,
                balances: vec![],
            };
            moved_before(&tx, &venue, &address("pool"), &|key| {
                (*key == address("price")).then_some(oracle)
            })
        };
        let swap = || call(2, vec![0, 1], 1, None);
        assert!(said(true, vec![call(3, vec![1], 0, None), swap()]));
        assert!(
            !said(false, vec![call(3, vec![1], 0, None), swap()]),
            "read"
        );
        assert!(
            !said(true, vec![call(4, vec![1], 0, None), swap()]),
            "not its owner"
        );
        assert!(
            !said(true, vec![swap(), call(3, vec![1], 2, None)]),
            "after"
        );
        let routed = vec![
            call(4, vec![0, 1], 0, None),
            call(3, vec![1], 0, Some(0)),
            call(2, vec![0, 1], 0, Some(1)),
        ];
        assert!(said(true, routed), "by the route it ran under");
    }

    /// **A call paid out of the account its fee goes to** is charged none
    /// by the program, and is not the module's to quote.
    #[test]
    fn a_call_paid_from_the_account_of_the_fees_is_not_quoted() {
        let calls = SwapCalls {
            exact_in: &[&[1, 1]],
            waived: &[Waived {
                call: &[1, 1],
                from: 0,
                fee: 1,
            }],
            ..SwapCalls::default()
        };
        let venue = IDENTITY.programs[0];
        let said = |accounts: Vec<u8>| {
            let tx = TxSeen {
                signature: [3; 64],
                slot: 10,
                index: 0,
                ok: true,
                keys: vec![address("tokens"), address("fees"), venue],
                writable: vec![true, true, false],
                signers: None,
                instructions: vec![IxSeen {
                    program: 2,
                    accounts,
                    data: vec![1, 1],
                    outer: 0,
                    inner: None,
                    stack_height: Some(1),
                }],
                balances: vec![],
            };
            stated(&tx, 0, None, &venue, &calls).1
        };
        assert_eq!(said(vec![1, 1]), Some(Abstain::UnquotedCall));
        assert_eq!(said(vec![0, 1]), None);
    }

    /// **A call that sends a share of its fee to another account** than the
    /// one it pays is not the module's to quote: the trader got less than
    /// the module says of a trade that names its own. One whose other
    /// account the transaction left as it was is.
    #[test]
    fn a_call_that_shares_its_fee_away_is_not_quoted() {
        let calls = SwapCalls {
            exact_in: &[&[1, 1]],
            shared: &[Shared {
                call: &[1, 1],
                to: 1,
                paid: 0,
            }],
            ..SwapCalls::default()
        };
        let venue = IDENTITY.programs[0];
        let said = |accounts: Vec<u8>, before: Option<u64>| {
            let tx = TxSeen {
                signature: [3; 64],
                slot: 10,
                index: 0,
                ok: true,
                keys: vec![address("paid"), address("referrer"), venue],
                writable: vec![true, true, false],
                signers: None,
                instructions: vec![IxSeen {
                    program: 2,
                    accounts,
                    data: vec![1, 1],
                    outer: 0,
                    inner: None,
                    stack_height: Some(1),
                }],
                balances: vec![BalanceWrite {
                    account: address("referrer"),
                    mint: address("mint"),
                    wallet: address("wallet"),
                    token_program: address("token"),
                    amount: 7,
                    before,
                    slot: 10,
                    tx_index: 0,
                }],
            };
            stated(&tx, 0, None, &venue, &calls).1
        };
        let away = Some(Abstain::UnquotedCall);
        assert_eq!(said(vec![0, 1], Some(5)), away);
        assert_eq!(said(vec![0, 1], None), away, "not said");
        assert_eq!(said(vec![0, 1], Some(7)), None, "nothing shared");
        assert_eq!(said(vec![0, 0], Some(5)), None, "the trader's own");
    }

    /// **What a module says of its swaps**: the side each pins, and the
    /// calls and routes its quote does not price; the route is the
    /// top-level instruction's program where it is not the swap's own,
    /// and the swap the call or the nearest it ran under that is named.
    #[test]
    fn a_swap_call_says_its_side_and_whether_it_is_quoted() {
        const ROUTE: Address = Address::new_from_array([0x7B; 32]);
        let router = Address::new_from_array([0x7A; 32]);
        let calls = SwapCalls {
            exact_in: &[&[1, 1]],
            exact_out: &[&[2]],
            by_byte: &[],
            named: &[],
            stops: &[],
            unquoted: &[&[3]],
            surcharged: &[],
            unquoted_routes: &[ROUTE],
            partner: None,
            shared: &[],
            waived: &[],
        };
        let ix = |program: u8, data: Vec<u8>, inner: Option<u16>| IxSeen {
            program,
            accounts: vec![],
            data,
            outer: 0,
            inner,
            stack_height: Some(1 + u32::from(inner.is_some())),
        };
        let tx = |top: Address, data: Vec<u8>| TxSeen {
            signature: [3; 64],
            slot: 10,
            index: 0,
            ok: true,
            keys: vec![address("payer"), top, IDENTITY.programs[0]],
            writable: vec![true, false, false],
            signers: None,
            instructions: vec![ix(1, vec![0xFF], None), ix(2, data, Some(0))],
            balances: vec![],
        };
        let venue = IDENTITY.programs[0];
        let direct = TxSeen {
            instructions: vec![ix(2, vec![1, 1, 9], None)],
            ..tx(router, vec![])
        };
        assert_eq!(
            stated(&direct, 0, None, &venue, &calls),
            (Some(Mode::ExactIn), None)
        );
        assert_eq!(
            stated(&tx(router, vec![2, 7]), 0, Some(0), &venue, &calls),
            (Some(Mode::ExactOut), None)
        );
        assert_eq!(
            stated(&tx(router, vec![1, 2]), 0, Some(0), &venue, &calls),
            (None, None)
        );
        assert_eq!(
            stated(&tx(router, vec![3]), 0, Some(0), &venue, &calls),
            (None, Some(Abstain::UnquotedCall))
        );
        let routed = tx(ROUTE, vec![1, 1]);
        assert_eq!(
            stated(&routed, 0, Some(0), &venue, &calls),
            (Some(Mode::ExactIn), Some(Abstain::UnquotedRoute))
        );
        // The venue's own instruction is no route.
        assert_eq!(calls.unquoted(&[1, 1], Some(&venue)), None);
        assert_eq!(
            stated(&routed, 0, Some(5), &venue, &calls),
            (None, None),
            "no such call"
        );
        // A leg read at the event its swap logged: the swap's word. A
        // call beside the swap, not under it, says nothing of it.
        let event = |data: Vec<u8>, height: u32| IxSeen {
            stack_height: Some(height),
            ..ix(2, data, Some(1))
        };
        let logged = TxSeen {
            instructions: vec![
                ix(1, vec![0xFF], None),
                ix(2, vec![2, 7], Some(0)),
                event(vec![0xE4], 3),
            ],
            ..tx(router, vec![])
        };
        assert_eq!(
            stated(&logged, 0, Some(1), &venue, &calls),
            (Some(Mode::ExactOut), None)
        );
        let beside = TxSeen {
            instructions: vec![
                ix(1, vec![0xFF], None),
                ix(2, vec![2, 7], Some(0)),
                event(vec![0xE4], 2),
            ],
            ..tx(router, vec![])
        };
        assert_eq!(stated(&beside, 0, Some(1), &venue, &calls), (None, None));
        // A call of another program of a listed name is not the venue's
        // swap: the walk passes it by.
        let other = TxSeen {
            instructions: vec![ix(1, vec![2, 7], None), ix(2, vec![0xE4], Some(0))],
            ..tx(router, vec![])
        };
        assert_eq!(stated(&other, 0, Some(0), &venue, &calls), (None, None));
    }

    /// **A swap that says its side in a byte past its first ones is
    /// judged on that byte**: the value of each side pins it, any other
    /// value, or data that stops short of the byte, pins none; the byte's
    /// own call is named, so a leg read at the event it logged takes its
    /// side; the lists by first bytes come first.
    #[test]
    fn a_swap_call_says_its_side_in_a_byte_past_its_first_ones() {
        let calls = SwapCalls {
            exact_out: &[&[4, 4]],
            by_byte: &[SideByte {
                call: &[4],
                at: 2,
                exact_in: 1,
                exact_out: 0,
                partial: None,
            }],
            ..SwapCalls::default()
        };
        assert_eq!(calls.side(&[4, 9, 1, 0]), Some(Mode::ExactIn));
        assert_eq!(calls.side(&[4, 9, 0, 1]), Some(Mode::ExactOut));
        assert_eq!(calls.side(&[4, 9, 2]), None, "a mode of neither side");
        assert_eq!(calls.side(&[4, 9]), None, "short of the byte");
        assert_eq!(calls.side(&[5, 9, 1]), None, "another call");
        assert_eq!(calls.side(&[4, 4, 1]), Some(Mode::ExactOut));
        let fills = SwapCalls {
            by_byte: &[SideByte {
                call: &[4],
                at: 2,
                exact_in: 1,
                exact_out: 0,
                partial: Some(2),
            }],
            ..SwapCalls::default()
        };
        assert_eq!(fills.side(&[4, 9, 2]), Some(Mode::ExactIn));
        assert_eq!(fills.side(&[4, 9, 3]), None);
        assert!(calls.names(&[4, 9]));
        let ix = |data: Vec<u8>, inner: Option<u16>, height: u32| IxSeen {
            program: 1,
            accounts: vec![],
            data,
            outer: 0,
            inner,
            stack_height: Some(height),
        };
        let venue = IDENTITY.programs[0];
        let logged = |mode: u8| TxSeen {
            signature: [3; 64],
            slot: 10,
            index: 0,
            ok: true,
            keys: vec![address("payer"), venue],
            writable: vec![true, false],
            signers: None,
            instructions: vec![ix(vec![4, 9, mode], None, 1), ix(vec![0xE4], Some(0), 2)],
            balances: vec![],
        };
        for (mode, side) in [
            (1, Some(Mode::ExactIn)),
            (0, Some(Mode::ExactOut)),
            (2, None),
        ] {
            assert_eq!(
                stated(&logged(mode), 0, Some(0), &venue, &calls),
                (side, None),
                "mode {mode}"
            );
        }
    }

    /// **A fill that moved less than its swap named on the side the swap
    /// pins is short**: a swap stopped at its price limit, or one that
    /// paid part of its input back to the trader. The amount whole, a side
    /// not pinned, or a call that names no amount, is not.
    #[test]
    fn a_fill_short_of_the_amount_its_swap_named_is_short() {
        let calls = SwapCalls {
            by_byte: &[SideByte {
                call: &[4],
                at: 9,
                exact_in: 1,
                exact_out: 0,
                partial: None,
            }],
            named: &[Named { call: &[4], at: 1 }],
            ..SwapCalls::default()
        };
        let data = |amount: u64, side: u8| {
            let mut data = vec![4];
            data.extend_from_slice(&amount.to_le_bytes());
            data.push(side);
            data
        };
        assert_eq!(calls.named_amount(&data(1_000, 1)), Some(1_000));
        assert_eq!(calls.named_amount(&[4, 1, 2]), None, "short of the amount");
        assert_eq!(calls.named_amount(&[5; 10]), None, "another call");
        let venue = IDENTITY.programs[0];
        let tx = |data: Vec<u8>| TxSeen {
            signature: [3; 64],
            slot: 10,
            index: 0,
            ok: true,
            keys: vec![address("payer"), venue],
            writable: vec![true, false],
            signers: None,
            instructions: vec![IxSeen {
                program: 1,
                accounts: vec![],
                data,
                outer: 0,
                inner: None,
                stack_height: Some(1),
            }],
            balances: vec![],
        };
        let fill = |amount_in, amount_out| Fill {
            source: Source::Balances,
            pool: address("pool"),
            input: address("in"),
            amount_in,
            output: address("out"),
            amount_out,
            side: None,
            unquoted: None,
            may_stop: false,
        };
        let short_of = |calls: &SwapCalls, data, fill: Fill| {
            let tx = tx(data);
            let (side, _) = stated(&tx, 0, None, &venue, calls);
            short(&tx, 0, None, &venue, calls, &Fill { side, ..fill })
        };
        assert!(short_of(&calls, data(1_000, 1), fill(999, 5)), "input");
        assert!(!short_of(&calls, data(1_000, 1), fill(1_000, 5)), "whole");
        assert!(short_of(&calls, data(1_000, 0), fill(7, 999)), "output");
        assert!(!short_of(&calls, data(1_000, 0), fill(7, 1_000)));
        assert!(!short_of(&calls, data(1_000, 2), fill(1, 1)), "no side");
        let unnamed = SwapCalls {
            named: &[],
            ..calls
        };
        assert!(
            !short_of(&unnamed, data(1_000, 1), fill(1, 1)),
            "none named"
        );
    }

    /// **A swap that may have ended before the amount it names is judged but
    /// where it is off by no more than its input's last atom buys**: its
    /// input rounded up, the quote of that input is not the measure of it.
    /// Off by more, or of a swap that names no way to end early, it is.
    ///
    /// Red without the rule: a breach, of a venue that priced it right.
    #[test]
    fn a_swap_that_may_have_ended_early_is_not_judged_within_an_atom_of_its_input() {
        // An atom of the input buys about a million of the output.
        let spec = VaultsSpec::new(address("pool"), BASE, QUOTE, [1 << 30, 1 << 50]).fee(30);
        let mut chain = Chain::new();
        spec.put(&mut chain);
        let pool = KIT_VAULTS.open(&spec.candidate(), &chain).expect("opens");
        let of = |amount| pays(&*pool, &chain, BASE, amount, Mode::ExactIn);
        let (whole, less) = (of(956), of(955));
        assert!(whole - less > 500_000, "{whole} {less}");
        let said = |paid, may_stop| {
            let f = Fill {
                side: Some(Mode::ExactIn),
                may_stop,
                ..fill(BASE, 956, QUOTE, paid)
            };
            judge(&*pool, &chain, &CLOCK, &f)
        };
        for paid in [less, whole - 5, whole + 5, whole + (whole - less)] {
            assert_eq!(said(paid, true), Err(Abstain::Short), "{paid}");
            assert!(said(paid, false).is_ok(), "{paid}");
        }
        for paid in [less - 1, whole, whole + (whole - less) + 1] {
            assert_eq!(said(paid, true).map(|j| j.program), Ok(paid));
        }
    }

    /// **What says a swap may end early is in its data**: more named than it
    /// took, or a price to stop at.
    #[test]
    fn a_swap_that_took_less_than_it_named_or_names_a_limit_may_end_early() {
        let calls = SwapCalls {
            stops: &[
                Stop {
                    call: &[1],
                    amount: 1,
                    limit: None,
                },
                Stop {
                    call: &[2],
                    amount: 1,
                    limit: Some(9),
                },
            ],
            ..SwapCalls::default()
        };
        let data = |call: u8, limit: u128| {
            let mut data = vec![call];
            data.extend(1_000u64.to_le_bytes());
            data.extend(limit.to_le_bytes());
            data
        };
        assert!(calls.may_stop(&data(1, 0), 999));
        assert!(!calls.may_stop(&data(1, 7), 1_000), "no limit of this call");
        assert!(calls.may_stop(&data(2, 0), 999));
        assert!(calls.may_stop(&data(2, 7), 1_000));
        assert!(!calls.may_stop(&data(2, 0), 1_000));
        assert!(!calls.may_stop(&data(3, 7), 1), "not in the list");
        assert!(!calls.may_stop(&[2, 1], 0), "cut");
    }

    /// A made-up decoder: one leg a call, its pool the call's first
    /// account, the amounts its data says.
    struct Legs;

    static IDENTITY: dad_decode::Identity = dad_decode::Identity {
        name: "Legs",
        label: "Legs",
        aliases: &[],
        programs: &[Address::new_from_array([0x4C; 32])],
        kind: dad_decode::Kind::Venue,
        never_traders: &[],
    };

    impl dad_decode::Decode for Legs {
        fn identity(&self) -> &'static dad_decode::Identity {
            &IDENTITY
        }

        fn needs(&self) -> Needs {
            Needs::TOKENS
        }

        fn decode(
            &self,
            call: CallAt,
            cx: &dad_decode::Cx<'_>,
            out: &mut dad_decode::Records,
        ) -> Result<(), dad_decode::Undecoded> {
            let data = cx.data(call).ok_or(dad_decode::Undecoded::Layout)?;
            // A call of fewer bytes is no swap: liquidity, say.
            if data.len() < 16 {
                return Ok(());
            }
            let amount = |at: usize| {
                data.get(at..at + 8)
                    .and_then(|b| b.try_into().ok())
                    .map(u64::from_le_bytes)
                    .ok_or(dad_decode::Undecoded::Layout)
            };
            let side = |mint, atoms| dad_decode::Side {
                mint,
                atoms,
                decimals: None,
                account: None,
            };
            out.leg(dad_decode::Leg {
                at: call,
                program: IDENTITY.programs[0],
                pool: cx.account(call, 0).copied(),
                base: None,
                trader: Address::default(),
                input: side(BASE, amount(0)?),
                output: side(QUOTE, amount(8)?),
                fees: dad_decode::FeeList::new(),
                reserves_after: None,
            });
            Ok(())
        }
    }

    static LEGS: Legs = Legs;

    #[test]
    fn a_decoder_gives_the_legs_on_the_pool_and_none_of_another() {
        let decoders = Decoders::new([&LEGS as &'static dyn dad_decode::Decode]).unwrap();
        let (pool, other) = (address("pool"), address("other"));
        let mut data = 1_000u64.to_le_bytes().to_vec();
        data.extend(1_990u64.to_le_bytes());
        let ix = |n: u16, at: u8| IxSeen {
            program: 1,
            accounts: vec![at],
            data: data.clone(),
            outer: n,
            inner: None,
            stack_height: Some(1),
        };
        let t = TxSeen {
            signature: [2; 64],
            slot: 10,
            index: 0,
            ok: true,
            keys: vec![address("payer"), IDENTITY.programs[0], pool, other],
            writable: vec![true, false, true, true],
            signers: None,
            instructions: vec![ix(0, 2), ix(1, 3), ix(2, 2)],
            balances: vec![],
        };
        let mut scratch = Scratch::default();
        let fills = decoded(
            &decoders,
            &mut scratch,
            &t,
            &pool,
            &[],
            &SwapCalls::default(),
        );
        assert_eq!(fills.len(), 2, "traded twice");
        assert_eq!((fills[0].amount_in, fills[0].amount_out), (1_000, 1_990));
        assert_eq!(
            decoded(
                &decoders,
                &mut scratch,
                &t,
                &other,
                &[],
                &SwapCalls::default()
            )
            .len(),
            1
        );
        let failed = TxSeen { ok: false, ..t };
        assert!(decoded(
            &decoders,
            &mut scratch,
            &failed,
            &pool,
            &[],
            &SwapCalls::default()
        )
        .is_empty());
    }

    /// **A swap that paid a Token-2022 account the transaction closed is
    /// not judged where the account was there before**: what it held then
    /// is nowhere in the feed, and would read as paid (red: atoms held
    /// before made a fill quoted to the atom a breach). One the transaction
    /// opened held nothing, and one it left names its balance.
    #[test]
    fn a_swap_paid_into_an_account_closed_after_it_is_not_judged() {
        let decoders = Decoders::new([&LEGS as &'static dyn dad_decode::Decode]).unwrap();
        let (pool, wallet) = (address("pool"), address("wallet"));
        let mut swap = 1_000u64.to_le_bytes().to_vec();
        swap.extend(1_990u64.to_le_bytes());
        let ix = |program: u8, accounts: Vec<u8>, data: Vec<u8>, outer, inner: Option<u16>| {
            let stack_height = Some(1 + u32::from(inner.is_some()));
            IxSeen {
                program,
                accounts,
                data,
                outer,
                inner,
                stack_height,
            }
        };
        let mut sent = vec![12];
        sent.extend(2_010u64.to_le_bytes());
        sent.push(6);
        // The swap, its vault's transfer to the trader, the account closed.
        let paid = |n| {
            vec![
                ix(1, vec![2], swap.clone(), n, None),
                ix(3, vec![4, 5, 6, 2], sent.clone(), n, Some(0)),
                ix(3, vec![6, 0, 0], vec![9], n + 1, None),
            ]
        };
        let tx = |instructions, balances| TxSeen {
            signature: [2; 64],
            slot: 10,
            index: 0,
            ok: true,
            keys: vec![
                wallet,
                IDENTITY.programs[0],
                pool,
                TOKEN_2022_PROGRAM,
                address("vault"),
                QUOTE,
                address("account"),
            ],
            writable: vec![true, false, true, false, true, false, true],
            signers: None,
            instructions,
            balances,
        };
        let vault = BalanceWrite {
            account: address("vault"),
            ..balance("pool", QUOTE, Some(9_000), 6_990)
        };
        let why = |t: &TxSeen| {
            let fills = decoded(
                &decoders,
                &mut Scratch::default(),
                t,
                &pool,
                &[],
                &SwapCalls::default(),
            );
            assert_eq!(fills.len(), 1);
            fills[0].unquoted
        };
        assert_eq!(why(&tx(paid(0), vec![vault])), Some(Abstain::Unsaid));
        let mut opened = vec![ix(3, vec![6, 5], vec![18; 33], 0, None)];
        opened.extend(paid(1));
        assert_eq!(why(&tx(opened, vec![vault])), None, "opened by it");
        // All that came in sent on: it held nothing, and nothing is withheld.
        let mut through = paid(0);
        through.insert(2, ix(3, vec![6, 5, 4, 0], sent.clone(), 1, None));
        through[3].outer = 2;
        assert_eq!(why(&tx(through, vec![vault])), None, "passed through");
        let left = BalanceWrite {
            account: address("account"),
            ..balance("wallet", QUOTE, Some(75), 2_065)
        };
        assert_eq!(why(&tx(paid(0), vec![vault, left])), None, "it says");
    }

    /// **A swap that liquidity was taken from before, in its own
    /// transaction, is not judged**: the transaction's state before is not
    /// the one the swap found. The same of coins given to a vault of it, by
    /// any program (red: the program's own calls alone looked at). A call
    /// on the pool after the swap, or on another pool before it, changes
    /// nothing it found.
    #[test]
    fn a_swap_after_a_call_on_its_pool_is_not_judged() {
        let decoders = Decoders::new([&LEGS as &'static dyn dad_decode::Decode]).unwrap();
        let (pool, other) = (address("pool"), address("other"));
        let (vault, token) = (address("vault"), address("token"));
        let mut swap = 1_000u64.to_le_bytes().to_vec();
        swap.extend(1_990u64.to_le_bytes());
        let ix = |n: u16, at: u8, data: &[u8]| IxSeen {
            program: 1,
            accounts: vec![at],
            data: data.to_vec(),
            outer: n,
            inner: None,
            stack_height: Some(1),
        };
        let t = |instructions| TxSeen {
            signature: [2; 64],
            slot: 10,
            index: 0,
            ok: true,
            keys: vec![
                address("payer"),
                IDENTITY.programs[0],
                pool,
                other,
                vault,
                token,
            ],
            writable: vec![true, false, true, true, true, false],
            signers: None,
            instructions,
            balances: vec![],
        };
        let mut scratch = Scratch::default();
        let mut fills = |tx: &TxSeen| {
            decoded(
                &decoders,
                &mut scratch,
                tx,
                &pool,
                &[vault],
                &SwapCalls::default(),
            )
            .iter()
            .map(|f| f.unquoted)
            .collect::<Vec<_>>()
        };
        let removed = t(vec![ix(0, 2, &[7]), ix(1, 2, &swap)]);
        assert_eq!(fills(&removed), [Some(Abstain::OtherCall)]);
        let gift = |n| IxSeen {
            program: 5,
            ..ix(n, 4, &[3])
        };
        let given = t(vec![gift(0), ix(1, 2, &swap)]);
        assert_eq!(fills(&given), [Some(Abstain::OtherCall)]);
        assert_eq!(fills(&t(vec![ix(0, 2, &swap), gift(1)])), [None]);
        let after = t(vec![ix(0, 2, &swap), ix(1, 2, &[7])]);
        assert_eq!(fills(&after), [None]);
        let elsewhere = t(vec![ix(0, 3, &[7]), ix(1, 2, &swap)]);
        assert_eq!(fills(&elsewhere), [None]);
        // A leg read at the event its swap logged: the swap, which the
        // event ran under, is not before it.
        let logged = t(vec![
            ix(0, 2, &[5]),
            IxSeen {
                inner: Some(0),
                stack_height: Some(2),
                ..ix(0, 2, &swap)
            },
        ]);
        assert_eq!(fills(&logged), [None]);
    }
}
