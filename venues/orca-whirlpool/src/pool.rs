//! **A pool, opened**: what its account said when it was written, ready to
//! be quoted and built on.

use std::sync::Arc;

use dad_num::laid::{Asked, Builder, Next, Prices, Resumed};
use dad_token::address::{SYSTEM_PROGRAM, TOKEN_PROGRAM};
use dad_token::fee::TransferFeeConfig;
use dad_token::mint::MintOf;
use dad_token::{mint as token_mint, pda, TransferFee};
use dad_venue::{
    Account, Accounts, Address, Clock, Decline, Held, Info, JitCl, JitRead, JitReads, Leg, LegReq,
    Mode, Pair, Pool, Query, Quoted, Reading, Refusal, Side, TokenAccount, Walk, Worked,
};

use crate::accounts::{self, AdaptiveFee, Oracle, PoolState, TickArray};
use crate::compute::{self, AdaptiveAt, ArrayAt, Burn, MintAt, Turns};
use crate::kept::Kept;
use crate::laid::{self, Ways};
use crate::prepared::{Arrays, Holds, Prepared};
use crate::price::{self, Moves, Regime, Start, Swap, Walked, REGIMES};
use crate::program::{self, PROGRAM};
use crate::tick::{self, MAX_TICK, MIN_TICK, TICKS_PER_ARRAY};
use crate::trade::{self, Amounts, Form};
use crate::worked::{Found, Read, Way};
use crate::INFO;

/// The most tick arrays a swap walks: the three its instruction names.
pub const ARRAYS_MOST: usize = 3;

/// A pool, opened.
#[derive(Debug, Clone)]
pub struct Whirlpool {
    key: Address,
    state: PoolState,
    token_a: Side,
    token_b: Side,
    /// The pool's oracle: an address, whether an account is there or not,
    /// and its bump.
    oracle: (Address, u8),
    /// The addresses of the tick arrays around the price, as walks come
    /// to them. Shared by every state of the pool that is opened from the
    /// one before ([`Pool::reopen`]).
    kept: Arc<Kept>,
    /// The tick arrays its walks come to, worked out from the accounts it
    /// was opened on ([`crate::prepared`]).
    prepared: Arrays,
    /// What its quotes read, where the caller's accounts stand.
    worked: Worked<Read>,
}

/// A tick array of a swap: where it is, its index and its first tick,
/// the bump of its address, and what the caller holds of it.
#[derive(Debug, Clone)]
pub(crate) struct ArrayOf {
    key: Address,
    index: i32,
    start_tick: i32,
    bump: u8,
    held: Held,
}

/// How the arrays of a swap ended ([`Whirlpool::each_array`]).
enum Ends {
    /// Where the caller of the walk said to stop.
    Stopped,
    /// With the last array the program asks for: three, or fewer where
    /// the pool has no more that way.
    Whole,
    /// Before the array of this index, which the program asks for: the
    /// caller does not hold it (its address), or the request lets a leg
    /// name no more.
    Short {
        index: i32,
        not_held: Option<Address>,
    },
}

/// What the caller holds at the address of a tick array or of an oracle,
/// as the program would take it.
enum Slot<'a> {
    /// An account of the program's.
    Ours(&'a Account),
    /// No account, or one nobody made: an address somebody sent lamports
    /// to is the System program's and has no data.
    Empty,
}

/// The account at an address the program derives, as the program takes
/// it. `None` for an account that is neither the program's nor empty: the
/// program refuses a swap that names it.
fn slot(held: &Held) -> Option<Slot<'_>> {
    match held {
        Held::Present(account) if account.owner == PROGRAM => Some(Slot::Ours(account)),
        Held::Present(account) if account.owner == SYSTEM_PROGRAM && account.data.is_empty() => {
            Some(Slot::Empty)
        }
        Held::Absent => Some(Slot::Empty),
        Held::Present(_) | Held::NotHeld => None,
    }
}

const NOT_AN_ARRAY: Refusal = Refusal::Degenerate("not the pool's tick array");
const NOT_AN_ORACLE: Refusal = Refusal::Degenerate("not the pool's oracle");
const NO_ADDRESS: Refusal = Refusal::Degenerate("a tick array of the pool has no address");

impl Whirlpool {
    /// **The pool at `key`, from what `accounts` hold of it.** `derived`
    /// is what was derived for this pool when it was opened before, where
    /// the caller has it (the oracle's address, and the window of its
    /// arrays'): it is kept, and nothing is derived now. With it come the
    /// arrays worked out then: each one whose account `accounts` still
    /// hold is kept, and the others its walks come to are worked out now
    /// ([`Whirlpool::prepare`]).
    pub(crate) fn open(
        key: Address,
        accounts: &dyn Accounts,
        derived: Option<((Address, u8), &Arc<Kept>, &Arrays)>,
    ) -> Result<Whirlpool, Refusal> {
        let account = accounts.owned(&key, &PROGRAM)?;
        let state = PoolState::decode(&account.data)
            .ok_or(Refusal::Degenerate("the account is not a pool"))?;
        let token_program_a = token_mint::token_program_of(accounts, &state.token_mint_a)?;
        let token_program_b = token_mint::token_program_of(accounts, &state.token_mint_b)?;
        let oracle = match derived {
            Some((oracle, ..)) => oracle,
            None => program::oracle(&key)
                .ok_or(Refusal::Degenerate("the pool's oracle has no address"))?,
        };
        // The array the price is in: the window of kept addresses is laid
        // around it. A pool without a tick spacing has no arrays.
        let span = tick::array_span(state.tick_spacing);
        let centre = tick::array_index(state.tick_current, state.tick_spacing).unwrap_or(0);
        let kept = match derived {
            Some((_, kept, _)) => kept.at(centre, span),
            None => Arc::new(Kept::around(centre, span)),
        };
        let side = |mint: Address, token_program: Address| Side {
            mint,
            token_program,
            // Both sides are token accounts: SOL is traded wrapped.
            native: false,
        };
        let mut pool = Whirlpool {
            key,
            token_a: side(state.token_mint_a, token_program_a),
            token_b: side(state.token_mint_b, token_program_b),
            state,
            oracle,
            kept,
            prepared: Arrays::default(),
            worked: Worked::NONE,
        };
        pool.prepared = pool.prepare(accounts, derived.map(|(.., before)| before));
        Ok(pool)
    }

    /// **The arrays the walks of either way come to, worked out**
    /// ([`Prepared`]): from the first of each way, as many as a swap names
    /// ([`ARRAYS_MOST`]), while the address of each is kept and `accounts`
    /// hold it as the program's; an address with no account is passed, as
    /// a walk passes it. One `before` worked out of the same account is
    /// kept as it is.
    ///
    /// Nothing is derived and nothing is refused here: where a walk would
    /// stop or be refused, nothing further is worked out, and a quote
    /// reads what it reads without.
    fn prepare(&self, accounts: &dyn Accounts, before: Option<&Arrays>) -> Arrays {
        let spacing = self.state.tick_spacing;
        if spacing == 0
            || !(price::LOWEST_TICK..=MAX_TICK).contains(&self.state.tick_current)
            || !self.kept.holds_any()
        {
            return Arrays::default();
        }
        let most = 2 * ARRAYS_MOST;
        let mut prepared = Arrays::default();
        for a_to_b in [true, false] {
            let Some((mut index, step)) = self.first_array(a_to_b) else {
                continue;
            };
            for _ in 0..ARRAYS_MOST {
                if !tick::has_array(index, spacing) {
                    break;
                }
                if !prepared.has(index) {
                    let Some((key, _)) = self.kept.array(index) else {
                        break;
                    };
                    let held = accounts.get(&key);
                    match slot(&held) {
                        Some(Slot::Ours(account)) => {
                            let found = before
                                .and_then(|before| before.kept(index, spacing, account))
                                .or_else(|| {
                                    Prepared::of(&self.key, index, spacing, &account.data)
                                        .map(Arc::new)
                                });
                            match found {
                                Some(array) => prepared.push(array, most),
                                None => break,
                            }
                        }
                        Some(Slot::Empty) => {}
                        None => break,
                    }
                }
                index = match index.checked_add(step) {
                    Some(index) => index,
                    None => break,
                };
            }
        }
        prepared
    }

    /// **The pool at `key`, from what `accounts` hold of it**: what
    /// [`dad_venue::Venue::open`] opens, as its own type, for a caller
    /// that asks it what the contract does not.
    pub fn at(key: Address, accounts: &dyn Accounts) -> Result<Whirlpool, Refusal> {
        Whirlpool::open(key, accounts, None)
    }

    /// The pool opened again on `accounts`, as [`Pool::reopen`] opens
    /// it: for a test that reads what it worked out.
    #[cfg(test)]
    pub(crate) fn again(&self, accounts: &dyn Accounts) -> Result<Whirlpool, Refusal> {
        Whirlpool::open(
            self.key,
            accounts,
            Some((self.oracle, &self.kept, &self.prepared)),
        )
    }

    /// The walks it laid, for a test to read: it was worked out.
    #[cfg(test)]
    pub(crate) fn laid_out(&self) -> &Ways {
        &self.worked.value().unwrap().laid
    }

    /// What the pool worked out, for a test to read.
    #[cfg(test)]
    pub(crate) fn prepared(&self) -> &Arrays {
        &self.prepared
    }

    /// What the pool worked out, for a test to spoil.
    #[cfg(test)]
    pub(crate) fn prepared_mut(&mut self) -> &mut Arrays {
        &mut self.prepared
    }

    /// The pool as its account had it.
    pub fn state(&self) -> &PoolState {
        &self.state
    }

    /// The address of the pool's oracle: an account there is a pool with
    /// an adaptive fee.
    pub fn oracle(&self) -> Address {
        self.oracle.0
    }

    /// `true` when `input` is token A: the price and the tick fall.
    fn a_to_b(&self, input: &Address) -> Result<bool, Refusal> {
        if *input == self.token_a.mint {
            Ok(true)
        } else if *input == self.token_b.mint {
            Ok(false)
        } else {
            Err(Refusal::NotThePool)
        }
    }

    /// Which of the program's two instructions the pool trades by: `swap`
    /// where both mints are the token program's, `swap_v2` elsewhere.
    fn form(&self) -> Form {
        if self.token_a.token_program == TOKEN_PROGRAM
            && self.token_b.token_program == TOKEN_PROGRAM
        {
            Form::Swap
        } else {
            Form::SwapV2
        }
    }

    /// **The index of the first array of a swap, and the step to the
    /// next**: the array the price is in, or, upward from the last tick
    /// of an array, the one after it, which is where the next tick is.
    /// `None` on a pool without a tick spacing.
    fn first_array(&self, a_to_b: bool) -> Option<(i32, i32)> {
        let spacing = i32::from(self.state.tick_spacing);
        let span = tick::array_span(self.state.tick_spacing);
        let current = tick::array_index(self.state.tick_current, self.state.tick_spacing)?;
        if a_to_b {
            return Some((current, -1));
        }
        // Past the scale's ticks the sums below stay far inside an i32:
        // a tick the pool has is within a few hundred thousand of zero,
        // and one it has not is refused before any array is read.
        let next_start = i64::from(current)
            .checked_add(1)?
            .checked_mul(i64::from(span))?;
        let shifted = i64::from(self.state.tick_current) + i64::from(spacing) >= next_start;
        Some((current.checked_add(i32::from(shifted))?, 1))
    }

    /// The array of index `index`: its first tick, and its address with
    /// its bump, the one kept or derived now and kept for the next walk
    /// that comes to it.
    fn array_at(&self, index: i32) -> Result<(i32, Address, u8), Refusal> {
        let start_tick = index
            .checked_mul(tick::array_span(self.state.tick_spacing))
            .ok_or(NO_ADDRESS)?;
        if let Some((key, bump)) = self.kept.array(index) {
            return Ok((start_tick, key, bump));
        }
        let (key, bump) = program::tick_array(&self.key, start_tick).ok_or(NO_ADDRESS)?;
        self.kept.keep(index, &key, bump);
        Ok((start_tick, key, bump))
    }

    /// **The tick arrays of a swap that gives token A or token B**, in
    /// its order and one at a time: the arrays the program walks from the
    /// pool's tick, as many as `walk` allows and an instruction names,
    /// each with what the caller holds of it. `each` answers whether to go
    /// on. An array the caller does not hold ends them: a leg names the
    /// ones before it. The result is how they ended.
    ///
    /// An array's address is derived the first time a walk comes to it,
    /// and kept where the window of kept addresses reaches it: a quote
    /// that ends in its first array derives one address once, and the
    /// quotes after it none.
    fn each_array(
        &self,
        a_to_b: bool,
        walk: Walk,
        accounts: &dyn Accounts,
        mut each: impl FnMut(ArrayOf) -> Result<bool, Refusal>,
    ) -> Result<Ends, Refusal> {
        // No account of the program has its tick outside the scale, but
        // for the one tick under it a walk to its low end leaves, and no
        // array is the one of such a tick.
        if !(price::LOWEST_TICK..=MAX_TICK).contains(&self.state.tick_current) {
            return Err(Refusal::Degenerate("the pool's tick is outside the scale"));
        }
        let (first, step) = self
            .first_array(a_to_b)
            .ok_or(Refusal::Degenerate("the pool has no tick spacing"))?;
        let most = usize::from(walk.0).min(ARRAYS_MOST);
        let mut index = first;
        for come_to in 0..ARRAYS_MOST {
            // Past the lowest array and past the highest the pool has
            // none: the swap's arrays end.
            if !tick::has_array(index, self.state.tick_spacing) {
                break;
            }
            if come_to == most {
                return Ok(Ends::Short {
                    index,
                    not_held: None,
                });
            }
            let (start_tick, key, bump) = self.array_at(index)?;
            let held = accounts.get(&key);
            if matches!(held, Held::NotHeld) {
                return Ok(Ends::Short {
                    index,
                    not_held: Some(key),
                });
            }
            let array = ArrayOf {
                key,
                index,
                start_tick,
                bump,
                held,
            };
            if !each(array)? {
                return Ok(Ends::Stopped);
            }
            index = match index.checked_add(step) {
                Some(index) => index,
                None => break,
            };
        }
        Ok(Ends::Whole)
    }

    /// **The arrays of a walk one way, worked out**: those
    /// [`Whirlpool::each_array`] hands a walk with nothing to swap.
    fn way_out(&self, a_to_b: bool, accounts: &dyn Accounts) -> Way {
        // A walk of no array is refused for what any walk is.
        let refused = self.each_array(a_to_b, Walk(0), accounts, |_| Ok(true));
        let refused = refused.err();
        let mut arrays = Vec::with_capacity(ARRAYS_MOST);
        let ends = match refused {
            Some(_) => Ok(Ends::Whole),
            None => self.each_array(a_to_b, Walk::WIDEST, accounts, |array| {
                let found = match slot(&array.held) {
                    Some(Slot::Empty) => Found::Empty,
                    Some(Slot::Ours(account)) => {
                        let spacing = self.state.tick_spacing;
                        match self.prepared.kept(array.index, spacing, account) {
                            Some(prepared) => Found::Prepared(prepared),
                            None => Found::Held(Box::new(array.clone())),
                        }
                    }
                    None => Found::Held(Box::new(array.clone())),
                };
                arrays.push((array.start_tick, found));
                Ok(true)
            }),
        };
        Way {
            refused,
            arrays: arrays.into(),
            end: ends.map(|ends| match ends {
                Ends::Short { not_held, .. } => not_held,
                Ends::Stopped | Ends::Whole => None,
            }),
        }
    }

    /// **The next `n` initialized ticks a swap meets**, `a_to_b` or not,
    /// in the arrays it walks: each its tick, its array's address, where its
    /// net liquidity is in the array, and that net now. Fewer where the
    /// arrays end or one is not held.
    fn next_ticks(
        &self,
        a_to_b: bool,
        accounts: &dyn Accounts,
        n: usize,
    ) -> Vec<(i32, Address, usize, i128)> {
        let mut out = Vec::new();
        let spacing = i32::from(self.state.tick_spacing);
        let mut first = true;
        let _ = self.each_array(a_to_b, Walk::WIDEST, accounts, |array| {
            let is_first = first;
            first = false;
            let account = match slot(&array.held) {
                Some(Slot::Ours(account)) => account,
                Some(Slot::Empty) => return Ok(true),
                None => return Ok(false),
            };
            let Some(ticks) = TickArray::decode(&account.data)
                .filter(|t| t.whirlpool == self.key && t.start_tick == array.start_tick)
            else {
                return Ok(false);
            };
            // A dynamic array moves its ticks when one before them is
            // initialized or closed: where a net is read at the landing may
            // not be where it was at the quote. The walk stops before one.
            if ticks.is_dynamic() {
                return Ok(false);
            }
            for place in places(
                array.start_tick,
                spacing,
                self.state.tick_current,
                a_to_b,
                is_first,
            ) {
                if let (Some(Some(net)), Some(off)) = (ticks.tick(place), ticks.net_at(place)) {
                    out.push((
                        array.start_tick + place as i32 * spacing,
                        array.key,
                        off,
                        net,
                    ));
                    if out.len() == n {
                        return Ok(false);
                    }
                }
            }
            Ok(true)
        });
        out
    }

    /// **Walks `swap` across one array it came to**, the `first` of its
    /// walk or not: whether the walk goes on.
    fn array_walked(
        &self,
        swap: &mut Swap,
        a_to_b: bool,
        first: bool,
        array: &ArrayOf,
    ) -> Result<bool, Refusal> {
        let state = &self.state;
        let spacing = i32::from(state.tick_spacing);
        let account = match slot(&array.held) {
            Some(Slot::Ours(account)) => account,
            // No account at the address: an array with no tick
            // initialized, as the program walks it.
            Some(Slot::Empty) => return Ok(true),
            None => return Err(NOT_AN_ARRAY),
        };
        // Worked out where the account is the one it was worked out
        // from ([`crate::prepared`]): the same places, the same turns.
        if let Some(prepared) = self.prepared.of(array.index, state.tick_spacing, account) {
            let start_tick = array.start_tick;
            return self.prepared_walked(swap, a_to_b, first, start_tick, prepared, &mut 0);
        }
        let ticks = TickArray::decode(&account.data)
            .filter(|ticks| ticks.whirlpool == self.key && ticks.start_tick == array.start_tick)
            .ok_or(NOT_AN_ARRAY)?;
        for place in places(array.start_tick, spacing, state.tick_current, a_to_b, first) {
            if swap.done() {
                break;
            }
            #[cfg(any(test, feature = "count"))]
            crate::count::one();
            let Some(net) = ticks.tick(place).ok_or(NOT_AN_ARRAY)? else {
                continue;
            };
            // A place is under 88 and a spacing a u16: inside an i32.
            swap.cross(array.start_tick + place as i32 * spacing, Some(net))?;
        }
        Ok(!swap.done())
    }

    /// The same, on an array worked out.
    fn prepared_walked(
        &self,
        swap: &mut Swap,
        a_to_b: bool,
        first: bool,
        start_tick: i32,
        prepared: &Prepared,
        skip: &mut u16,
    ) -> Result<bool, Refusal> {
        let places = self.places_of(start_tick, a_to_b, first);
        prepared.walk(swap, a_to_b, places, skip)?;
        Ok(!swap.done())
    }

    /// The places of the array at `start_tick` a walk comes to.
    fn places_of(&self, start_tick: i32, a_to_b: bool, first: bool) -> (usize, usize) {
        let spacing = i32::from(self.state.tick_spacing);
        places_of(start_tick, spacing, self.state.tick_current, a_to_b, first)
    }

    /// **The walks of either way, laid** ([`crate::laid`]), where a quote
    /// finds nothing to refuse before them: `fee` is its oracle's, with
    /// the time its trading starts.
    fn laid(&self, oracle: Option<&Oracle>, ways: &[Way; 2]) -> Ways {
        let fee = oracle.map(|oracle| &oracle.fee);
        let from = oracle.map_or(0, |oracle| {
            let newest = Moves::of(&oracle.fee).newest();
            newest.max(oracle.trade_enable_timestamp)
        });
        let from = from.max(self.state.reward_last_updated_timestamp);
        let mut builder = Builder::new([laid::FEE_ON; 2]);
        let regimes = match fee {
            Some(_) => &REGIMES[..],
            None => &[Regime::Held],
        };
        for a_to_b in [true, false] {
            let way = &ways[usize::from(!a_to_b)];
            if self.state.tick_spacing == 0 || way.refused.is_some() {
                continue;
            }
            // The amount and the clock are not read.
            let start = self.start(fee.copied(), a_to_b, true, u64::MAX, 0);
            // The longest first, where it is one: most of its turns are
            // the others'.
            let mut edges = Prices::new();
            for regime in regimes.iter().rev() {
                let mut swap = Swap::within(&start, *regime).ok();
                let first = swap.as_ref().map(Swap::laying);
                builder.lay(a_to_b, *regime as usize, first, |layer| {
                    let Some(swap) = &mut swap else {
                        return false;
                    };
                    let mut last = None;
                    for (start_tick, found) in &way.arrays {
                        let prepared = match found {
                            Found::Empty => None,
                            Found::Prepared(prepared) => Some(prepared),
                            Found::Held(_) => return false,
                        };
                        let first = last.is_none();
                        last = Some(*start_tick);
                        let Some(prepared) = prepared else { continue };
                        let places = self.places_of(*start_tick, a_to_b, first);
                        for placed in prepared.stops(a_to_b, places) {
                            if swap.at_limit() {
                                return true;
                            }
                            let sqrt = match placed.holds {
                                Holds::Tick => placed.sqrt,
                                Holds::OffScale | Holds::Unread => return false,
                            };
                            let tick = (placed.tick, Some(placed.net), Some(sqrt));
                            if !laid::stop(swap, layer, &mut edges, tick) {
                                return false;
                            }
                        }
                    }
                    // At the end of its arrays the walk goes to the tick
                    // they end on; where it is another array's that is not
                    // held, or that cannot be, an amount past it is
                    // refused for that.
                    let ends_there = way.arrays.len() >= ARRAYS_MOST || way.end == Ok(None);
                    let (Some(start_tick), true) = (last, ends_there) else {
                        return false;
                    };
                    let end = self.end_of(start_tick, a_to_b);
                    let end = (end, None, tick::sqrt_price_at_tick(end));
                    swap.at_limit() || laid::stop(swap, layer, &mut edges, end)
                });
            }
            builder.way(a_to_b);
        }
        Ways::none(from, fee).with(&builder)
    }

    /// Its price, and the liquidity in range.
    fn priced(&self) -> (u128, u128) {
        (self.state.sqrt_price, self.state.liquidity)
    }

    /// A swap of the pool as it is.
    fn start(
        &self,
        adaptive: Option<AdaptiveFee>,
        a_to_b: bool,
        exact_in: bool,
        amount: u64,
        now: u64,
    ) -> Start {
        let state = &self.state;
        Start {
            liquidity: state.liquidity,
            sqrt_price: state.sqrt_price,
            tick_current: state.tick_current,
            fee_rate: state.fee_rate,
            adaptive,
            a_to_b,
            exact_in,
            amount,
            now,
        }
    }

    /// **Walks `swap` over the arrays worked out**, as
    /// [`Whirlpool::each_array`] would: the array not held it ended at, if
    /// it did. `last_start` is the first tick of the last array it came to;
    /// the first `skip` ticks are crossed already.
    fn way_walked(
        &self,
        swap: &mut Swap,
        a_to_b: bool,
        walk: Walk,
        way: &Way,
        last_start: &mut Option<i32>,
        mut skip: u16,
    ) -> Result<Option<Address>, Refusal> {
        if let Some(refusal) = &way.refused {
            return Err(refusal.clone());
        }
        let most = usize::from(walk.0).min(ARRAYS_MOST);
        for (start_tick, found) in way.arrays.iter().take(most) {
            let first = last_start.is_none();
            *last_start = Some(*start_tick);
            let on = match found {
                Found::Empty => true,
                Found::Prepared(prepared) => {
                    self.prepared_walked(swap, a_to_b, first, *start_tick, prepared, &mut skip)?
                }
                Found::Held(array) => self.array_walked(swap, a_to_b, first, array)?,
            };
            if !on {
                return Ok(None);
            }
        }
        if way.arrays.len() >= most {
            return Ok(None);
        }
        way.end.clone()
    }

    /// **Walks `swap` over the tick arrays of its direction until it is
    /// done**: across each initialized tick in the swap's order, and, where
    /// the arrays end first, to the tick they end on and no further. An
    /// error where it is not done there: the address of the array the
    /// caller does not hold, where that is why the arrays ended, and
    /// otherwise that the pool has no such depth. The first `skip` ticks,
    /// of what was worked out, are crossed already.
    fn walked(
        &self,
        swap: &mut Swap,
        a_to_b: bool,
        walk: Walk,
        read: Reading<'_, Read>,
        skip: u16,
    ) -> Result<(), Refusal> {
        // The first tick of the array the walk is in, none before its
        // first.
        let mut last_start = None;
        let not_held = match read.worked {
            Some(worked) => {
                let way = &worked.ways[usize::from(!a_to_b)];
                self.way_walked(swap, a_to_b, walk, way, &mut last_start, skip)?
            }
            None => {
                let ends = self.each_array(a_to_b, walk, read.accounts, |array| {
                    let first = last_start.is_none();
                    last_start = Some(array.start_tick);
                    self.array_walked(swap, a_to_b, first, &array)
                })?;
                match ends {
                    Ends::Short { not_held, .. } => not_held,
                    Ends::Stopped | Ends::Whole => None,
                }
            }
        };
        // The arrays end before the amount does: the walk goes to the
        // tick they end on, and no further.
        if let (false, Some(start_tick)) = (swap.done(), last_start) {
            swap.cross(self.end_of(start_tick, a_to_b), None)?;
        }
        if swap.done() {
            return Ok(());
        }
        // The swap needs an array the caller does not hold: its name,
        // not a judgement of the pool's depth.
        Err(not_held.map_or(Refusal::NoDepth, Refusal::NotHeld))
    }

    /// The tick a walk ends on where its arrays have no initialized tick
    /// left: the end of the scale in the pool's last array that way, the
    /// far edge of `start_tick`'s array elsewhere.
    fn end_of(&self, start_tick: i32, a_to_b: bool) -> i32 {
        let span = tick::array_span(self.state.tick_spacing);
        if a_to_b {
            if start_tick <= MIN_TICK {
                MIN_TICK
            } else {
                start_tick
            }
        } else {
            match start_tick.checked_add(span) {
                Some(next) if next <= MAX_TICK => next - 1,
                _ => MAX_TICK,
            }
        }
    }

    /// **The walk of `amount` in the loop**, from its start or from where
    /// the turns laid took it.
    fn walked_on(
        &self,
        read: Reading<'_, Read>,
        q: &Query<'_>,
        (now, oracle): (u64, Option<Oracle>),
        a_to_b: bool,
        amount: u64,
        from: Option<Resumed>,
    ) -> Result<Walked, Refusal> {
        let fee = oracle.map(|oracle| oracle.fee);
        let exact_in = q.mode == Mode::ExactIn;
        let mut swap = Swap::new(&self.start(fee, a_to_b, exact_in, amount, now))?;
        let mut skip = 0;
        if let Some(from) = &from {
            swap.resume(from)?;
            skip = from.stops;
        }
        self.walked(&mut swap, a_to_b, q.walk, read, skip)?;
        swap.finish()
    }

    /// What the mint of token A (`a`) or of token B withholds on a transfer
    /// at `epoch`, as it was worked out or as it reads
    /// ([`Whirlpool::transfer_fee`]).
    fn fee_of(
        &self,
        read: Reading<'_, Read>,
        a: bool,
        epoch: u64,
    ) -> Result<Option<TransferFee>, Refusal> {
        let config = match read.worked {
            Some(worked) => match &worked.fees {
                Some(fees) => fees[usize::from(!a)].clone()?,
                None => None,
            },
            None => {
                let side = if a { &self.token_a } else { &self.token_b };
                Self::transfer_fee(read.accounts, side)?.0
            }
        };
        Ok(config.map(|config| *config.active(epoch)))
    }

    /// **What the mint of `side` withholds on a transfer**, where it is
    /// one a swap reads: a mint under Token-2022. A mint its issuer has
    /// paused does not trade, and one that calls a program on transfer, or
    /// does not transfer, is not priced.
    fn transfer_fee(
        accounts: &dyn Accounts,
        side: &Side,
    ) -> Result<(Option<TransferFeeConfig>, Option<Account>), Refusal> {
        if side.token_program == TOKEN_PROGRAM {
            return Ok((None, None));
        }
        let mint = accounts.owned(&side.mint, &side.token_program)?;
        Ok((
            token_mint::movable_fee(&mint.data, MintOf::Pool)?,
            Some(mint),
        ))
    }

    /// **The pool's adaptive fee, as the program reads it**: the oracle's
    /// account where the program made one, nothing where the address is
    /// empty. An address the caller does not hold is refused with it: the
    /// fee of a pool is not known without it. A pool of a fixed fee tier
    /// has none, and its address is not read ([`Whirlpool::has_an_oracle`]).
    fn oracle_held(&self, accounts: &dyn Accounts) -> Result<Option<Oracle>, Refusal> {
        if !self.has_an_oracle() {
            return Ok(None);
        }
        let held = accounts.get(&self.oracle.0);
        match slot(&held) {
            Some(Slot::Ours(account)) => Oracle::decode(&account.data)
                .filter(|oracle| oracle.whirlpool == self.key)
                .map(Some)
                .ok_or(NOT_AN_ORACLE),
            Some(Slot::Empty) => Ok(None),
            None if matches!(held, Held::NotHeld) => Err(Refusal::NotHeld(self.oracle.0)),
            None => Err(NOT_AN_ORACLE),
        }
    }

    /// **Whether the pool can have an oracle**: a pool of an adaptive fee
    /// tier, whose fee tier index is not its tick spacing. The program
    /// makes an oracle only as it makes such a pool; on a pool of a fixed
    /// tier its address never holds one, nothing ever writes it, and it is
    /// neither read nor listed.
    fn has_an_oracle(&self) -> bool {
        self.state.fee_tier_index != self.state.tick_spacing
    }

    /// The chain's time as the program reads it for a swap on this pool:
    /// in seconds, not before 1970 and not before the pool was last
    /// written by a swap or a deposit.
    fn now(&self, clock: &Clock) -> Result<u64, Refusal> {
        const BEHIND: Refusal = Refusal::Degenerate("the clock is behind the pool's last update");
        let now = u64::try_from(clock.unix_timestamp).map_err(|_| BEHIND)?;
        if now < self.state.reward_last_updated_timestamp {
            return Err(BEHIND);
        }
        Ok(now)
    }

    /// What a quote and a leg both need of the pool before anything is
    /// walked: the time, and the oracle with trading enabled.
    fn trading(
        &self,
        read: Reading<'_, Read>,
        clock: &Clock,
    ) -> Result<(u64, Option<Oracle>), Refusal> {
        if self.state.tick_spacing == 0 {
            return Err(Refusal::Degenerate("the pool has no tick spacing"));
        }
        let now = self.now(clock)?;
        let oracle = match read.worked {
            Some(worked) => worked.oracle.clone()?.map(|oracle| *oracle),
            None => self.oracle_held(read.accounts)?,
        };
        if oracle.is_some_and(|oracle| oracle.trade_enable_timestamp > now) {
            return Err(Refusal::Inactive("trading on the pool is not enabled yet"));
        }
        Ok((now, oracle))
    }
}

/// **The walk laid a query is of**, where one is: the clock and the oracle
/// refuse nothing of it, and it goes as far as a swap names arrays.
#[inline]
fn laid_of<'a>(
    read: Reading<'a, Read>,
    q: &Query<'_>,
    a_to_b: bool,
) -> Option<dad_num::laid::Walk<'a>> {
    let worked = read.worked?;
    if usize::from(q.walk.0) < ARRAYS_MOST {
        return None;
    }
    worked.laid.at(a_to_b, q.clock.unix_timestamp)
}

/// A tick as an i32, at the ends of one where it is past them.
fn clamped(tick: i64) -> i32 {
    tick.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32
}

/// What a mint under Token-2022 costs a transfer, from its account.
fn mint_at(mint: Option<&Account>) -> Result<Option<MintAt>, Refusal> {
    let Some(mint) = mint else {
        return Ok(None);
    };
    let mut extensions = 0u16;
    for extension in token_mint::extensions(&mint.data)? {
        extension?;
        extensions = extensions.saturating_add(1);
    }
    Ok(Some(MintAt {
        extensions,
        transfer_fee: token_mint::transfer_fee_config(&mint.data)?.is_some(),
    }))
}

/// The ticks of `array` a swap that starts at `tick_current` comes to, as
/// places in the array and in the swap's order: down from the place of
/// the pool's tick, that place included; up from the place after it. In
/// an array past the first, all of them.
fn places(
    start_tick: i32,
    spacing: i32,
    tick_current: i32,
    a_to_b: bool,
    first: bool,
) -> impl Iterator<Item = usize> {
    let (from, count) = places_of(start_tick, spacing, tick_current, a_to_b, first);
    (0..count).map(move |n| if a_to_b { from - n } else { from + n })
}

/// [`places`] as the place it starts at and how many it has.
fn places_of(
    start_tick: i32,
    spacing: i32,
    tick_current: i32,
    a_to_b: bool,
    first: bool,
) -> (usize, usize) {
    let last = TICKS_PER_ARRAY as usize - 1;
    // The place of the pool's tick, counted toward −∞. In the first array
    // of a walk it is 0 to 87, or one place under the array going up.
    let place = (i64::from(tick_current) - i64::from(start_tick)).div_euclid(i64::from(spacing));
    let (from, count) = if !first {
        (if a_to_b { last } else { 0 }, last + 1)
    } else if a_to_b {
        match usize::try_from(place) {
            Ok(place) if place <= last => (place, place + 1),
            Ok(_) => (last, last + 1),
            Err(_) => (0, 0),
        }
    } else {
        match usize::try_from(place + 1) {
            Ok(from) if from <= last => (from, last + 1 - from),
            Ok(_) => (0, 0),
            Err(_) => (0, last + 1),
        }
    };
    (from, count)
}

impl Pool for Whirlpool {
    fn info(&self) -> &'static Info {
        &INFO
    }

    /// Kernel 3: the price (offset 65) and the liquidity (49) of the pool's
    /// account, its rate on the input, and the range its quote holds a
    /// swap to: toward the price's move, as far as one turn of the walk
    /// goes; the other way, the next tick of the spacing, past which a
    /// tick with liquidity may be crossed. Not for a pool with an adaptive
    /// fee, whose rate moves with the walk, nor for mints of Token-2022.
    fn jit(&self, input: &Address, accounts: &dyn Accounts, clock: &Clock) -> Option<JitReads> {
        let a_to_b = self.a_to_b(input).ok()?;
        if self.has_an_oracle() || self.form() != Form::Swap {
            return None;
        }
        let s = &self.state;
        let spacing = i32::from(s.tick_spacing);
        if spacing == 0 {
            return None;
        }
        let floor = s.tick_current.div_euclid(spacing) * spacing;
        let opposite = tick::sqrt_price_at_tick(if a_to_b { floor + spacing } else { floor })?;
        let fee = u32::from(s.fee_rate);
        let turn = dad_num::cl::Turn {
            sqrt_price: s.sqrt_price,
            liquidity: s.liquidity,
            fee_in: fee,
            fee_out: 0,
            a_to_b,
            lower: 0,
            upper: u128::MAX,
        };
        // The walk across the next ticks where the module's own quote is
        // the walk's; else one turn.
        let ticks: Option<Vec<(u128, i128, JitRead)>> = self
            .next_ticks(a_to_b, accounts, dad_venue::JIT_WALK_TICKS + 1)
            .into_iter()
            .map(|(tick, account, off, net)| {
                Some((
                    tick::sqrt_price_at_tick(tick)?,
                    net,
                    JitRead {
                        account,
                        neg: false,
                        off: u16::try_from(off).ok()?,
                        signed: true,
                    },
                ))
            })
            .collect();
        let walked = ticks.and_then(|ticks| {
            dad_venue::cl_walk(self, input, (accounts, clock), turn, opposite, &ticks)
        });
        let (lower, upper, crossings) = match walked {
            Some(walked) => walked,
            None => {
                let (lower, upper) =
                    dad_venue::cl_range(self, input, (accounts, clock), turn, opposite)?;
                (lower, upper, Vec::new())
            }
        };
        let read = |off: u16| JitRead {
            account: self.key,
            neg: false,
            off,
            signed: false,
        };
        Some(JitReads {
            bins: None,
            fee_in_ppm: fee,
            fee_out_ppm: 0,
            input: Vec::new(),
            output: Vec::new(),
            curve: None,
            cl: Some(JitCl {
                sqrt_price: read(PoolState::SQRT_PRICE_AT),
                liquidity: read(PoolState::LIQUIDITY_AT),
                a_to_b,
                lower,
                upper,
                tracked_out: None,
                crossings,
            }),
        })
    }

    fn key(&self) -> Address {
        self.key
    }

    /// Token A is the base and token B the quote, as the pool orders
    /// them.
    fn pair(&self) -> Pair {
        Pair {
            base: self.token_a,
            quote: self.token_b,
        }
    }

    /// The pool at the state its account has now, with the addresses that
    /// were derived for it: the oracle's, and the tick arrays' around the
    /// price.
    fn reopen(&self, accounts: &dyn Accounts) -> Option<Result<Arc<dyn Pool>, Refusal>> {
        let derived = (self.oracle, &self.kept, &self.prepared);
        Some(
            Whirlpool::open(self.key, accounts, Some(derived))
                .map(|pool| Arc::new(pool) as Arc<dyn Pool>),
        )
    }

    /// Its oracle, what each mint withholds, and the arrays of a walk
    /// either way.
    fn work_out(&mut self, accounts: &dyn Accounts) {
        self.worked = Worked::out(accounts, |accounts| {
            let sides = [&self.token_a, &self.token_b];
            let extended = sides.iter().any(|side| side.token_program != TOKEN_PROGRAM);
            let oracle = self.oracle_held(accounts);
            let ways = [true, false].map(|a_to_b| self.way_out(a_to_b, accounts));
            Read {
                laid: match &oracle {
                    Ok(oracle) => self.laid(oracle.as_ref(), &ways),
                    Err(_) => Ways::none(u64::MAX, None),
                },
                oracle: oracle.map(|oracle| oracle.map(Box::new)),
                fees: extended.then(|| {
                    Box::new(
                        sides.map(|side| Self::transfer_fee(accounts, side).map(|(fee, _)| fee)),
                    )
                }),
                ways,
            }
        });
    }

    /// The arrays it worked out when it was opened: their places, 48
    /// bytes each, 56 bytes an array, and 48 for the list of them; its
    /// two walks, 24 bytes an array, its oracle and its mints' fees where
    /// it has them; and their first turns laid, 64 bytes each, with 64 for
    /// eight of their sums.
    fn prepared_bytes(&self) -> u64 {
        let read = self.worked.value().map_or(0, Read::bytes);
        (self.prepared.bytes() + read) as u64
    }

    /// The oracle's address on a pool of an adaptive fee tier, each mint
    /// that lives under Token-2022, and the tick arrays of the swap up to
    /// what `walk` allows, held or not: the pool's own account says which
    /// they are.
    fn reads(&self, input: &Address, walk: Walk, _accounts: &dyn Accounts) -> Vec<Address> {
        // The oracle, two mints and the arrays: one allocation.
        let mut keys = Vec::with_capacity(3 + ARRAYS_MOST);
        if self.has_an_oracle() {
            keys.push(self.oracle.0);
        }
        for side in [&self.token_a, &self.token_b] {
            if side.token_program != TOKEN_PROGRAM {
                keys.push(side.mint);
            }
        }
        if let Ok(a_to_b) = self.a_to_b(input) {
            // Every array is taken as held: the list is of all of them.
            let _ = self.each_array(a_to_b, walk, &Everything, |array| {
                keys.push(array.key);
                Ok(true)
            });
        }
        keys
    }

    fn touch(&self, base_in: bool, amount: u64) -> u64 {
        let worked = self.worked.value().map_or(0, |worked| {
            u64::from(worked.fees.is_some()) ^ worked.laid.touch(base_in, amount)
        });
        worked
            ^ (self.state.sqrt_price as u64)
            ^ (self.state.liquidity as u64)
            ^ u64::from(self.token_a.mint.as_array()[0])
            ^ u64::from(self.token_a.mint.as_array()[31])
            ^ u64::from(self.token_b.mint.as_array()[0])
            ^ u64::from(self.token_b.mint.as_array()[31])
    }

    fn quote(&self, q: &Query<'_>) -> Result<Quoted, Refusal> {
        if q.amount == 0 {
            return Err(Refusal::Degenerate("zero amount"));
        }
        let a_to_b = self.a_to_b(&q.input)?;
        let read = self.worked.read(q.accounts);
        let walk = laid_of(read, q, a_to_b);
        let trading = match &walk {
            Some(_) => None,
            None => Some(self.trading(read, q.clock)?),
        };
        let fee_in = self.fee_of(read, a_to_b, q.clock.epoch)?;
        let fee_out = self.fee_of(read, !a_to_b, q.clock.epoch)?;
        let exact_in = q.mode == Mode::ExactIn;
        // What a mint withholds is taken on the way in, where the pool
        // prices what arrives, and on the way out, where the trader
        // receives what is left.
        let amount = if exact_in {
            price::arrives(fee_in.as_ref(), q.amount)
        } else {
            price::sent_for(fee_out.as_ref(), q.amount)
        }
        .filter(|amount| *amount != 0)
        .ok_or(Refusal::NoDepth)?;

        let asked = match &walk {
            Some(walk) => walk.ask(self.priced(), laid::FEE_ON, exact_in, amount),
            None => Asked::On(None),
        };
        let walked = match asked {
            Asked::Ends { amount, fee, turns } => Walked { amount, fee, turns },
            Asked::NoDepth => return Err(Refusal::NoDepth),
            Asked::On(from) => {
                let trading = match trading {
                    Some(trading) => trading,
                    None => self.trading(read, q.clock)?,
                };
                self.walked_on(read, q, trading, a_to_b, amount, from)?
            }
        };
        let amount = if exact_in {
            price::arrives(fee_out.as_ref(), walked.amount)
        } else {
            price::sent_for(fee_in.as_ref(), walked.amount)
        }
        .ok_or(Refusal::NoDepth)?;
        Ok(Quoted {
            amount,
            fee_amount: walked.fee,
            fee_mint: q.input,
            walk_steps: Some(u16::try_from(walked.turns).unwrap_or(u16::MAX)),
        })
    }

    /// **What an amount is worth at the pool's price before a swap moves
    /// it**, the venue's fee taken: for [`Mode::ExactIn`] what `amount`
    /// of the input would pay if every atom were paid as the first one
    /// is, rounded up; for [`Mode::ExactOut`] what `amount` of the output
    /// would cost at that rate, rounded down. See [`price::Next`].
    ///
    /// The price is where the next atom trades that way: the pool's own,
    /// or the next range with liquidity in the arrays a walk has, at the
    /// rate of the turn that trades there. What a mint withholds on a
    /// transfer is taken exactly at the amount each side moves. The
    /// refusals are a quote's for what the pool is; the amount is never
    /// why there is none, but for zero. No range with liquidity that way
    /// in the arrays is [`Refusal::NoDepth`].
    fn at_spot(&self, q: &Query<'_>) -> Result<u64, Refusal> {
        if q.amount == 0 {
            return Err(Refusal::Degenerate("zero amount"));
        }
        let a_to_b = self.a_to_b(&q.input)?;
        let read = self.worked.read(q.accounts);
        let walk = laid_of(read, q, a_to_b);
        let trading = match &walk {
            Some(_) => None,
            None => Some(self.trading(read, q.clock)?),
        };
        let fee_in = self.fee_of(read, a_to_b, q.clock.epoch)?;
        let fee_out = self.fee_of(read, !a_to_b, q.clock.epoch)?;
        let next = match walk.map_or(Next::On, |walk| walk.next(self.state.sqrt_price)) {
            Next::At { sqrt_price, rate } => Some(price::Next { sqrt_price, rate }),
            Next::NoDepth => None,
            Next::On => {
                let (now, oracle) = match trading {
                    Some(trading) => trading,
                    None => self.trading(read, q.clock)?,
                };
                let fee = oracle.map(|oracle| oracle.fee);
                let mut swap = Swap::spot(&self.start(fee, a_to_b, true, 1, now))?;
                self.walked(&mut swap, a_to_b, q.walk, read, 0)?;
                swap.found()
            }
        };
        next.and_then(|next| {
            next.at_net(
                q.amount,
                a_to_b,
                q.mode == Mode::ExactIn,
                fee_in.as_ref(),
                fee_out.as_ref(),
            )
        })
        .ok_or(Refusal::NoDepth)
    }

    fn leg(&self, req: &LegReq, accounts: &dyn Accounts, clock: &Clock) -> Result<Leg, Decline> {
        let (a_to_b, input, output) =
            if req.input == self.token_a.mint && req.output == self.token_b.mint {
                (true, &self.token_a, &self.token_b)
            } else if req.input == self.token_b.mint && req.output == self.token_a.mint {
                (false, &self.token_b, &self.token_a)
            } else {
                return Err(Decline::Layout("the mints are not the pool's"));
            };
        // The descriptor rules nothing out: the program pins the output on
        // both sides and pays any token account.

        // A swap with no quote for what the pool is has no leg.
        let (now, oracle) = self.trading(self.worked.read(accounts), clock)?;
        let (_, mint_in) = Self::transfer_fee(accounts, input)?;
        let (_, mint_out) = Self::transfer_fee(accounts, output)?;

        // The arrays the leg names are the ones the caller holds, in the
        // swap's order: the walk a quote made stops at the first one it
        // does not. On the way the ticks the quote's turns were headed
        // for are counted, for what the swap is declared at.
        let spacing = i32::from(self.state.tick_spacing);
        let mut named: [Option<ArrayAt>; ARRAYS_MOST] = [None; ARRAYS_MOST];
        let mut keys = [Address::default(); ARRAYS_MOST];
        let mut count = 0;
        let mut turns = Turns::default();
        // The turns whose tick is still to be found, the array the walk
        // is in, the furthest tick it is headed for, and the set bits of
        // the ticks found.
        let wanted = req.walk_steps.unwrap_or(0);
        let mut left = wanted;
        let mut last_start = None;
        let mut furthest = self.state.tick_current;
        let mut bits_of_ticks = 0u32;
        // The liquidity in range along the walk, while it can be
        // followed, and whether a range of it has none.
        let mut liquidity = Some(self.state.liquidity);
        let mut dry = self.state.liquidity == 0;
        let ends = self.each_array(a_to_b, req.walk, accounts, |array| {
            let first = last_start.is_none();
            last_start = Some(array.start_tick);
            let at = match slot(&array.held) {
                Some(Slot::Ours(account)) => {
                    let ticks = TickArray::decode(&account.data)
                        .filter(|ticks| {
                            ticks.whirlpool == self.key && ticks.start_tick == array.start_tick
                        })
                        .ok_or(NOT_AN_ARRAY)?;
                    let dynamic = ticks.is_dynamic();
                    let state = &self.state;
                    for place in
                        places(array.start_tick, spacing, state.tick_current, a_to_b, first)
                    {
                        if left == 0 {
                            break;
                        }
                        if dynamic {
                            turns.places_dynamic += 1;
                        } else {
                            turns.places_fixed += 1;
                        }
                        if let Some(net) = ticks.tick(place).ok_or(NOT_AN_ARRAY)? {
                            furthest = array.start_tick + place as i32 * spacing;
                            turns.toward(furthest, dynamic);
                            turns.crossed = turns.crossed.saturating_add(1);
                            bits_of_ticks += compute::bits(furthest);
                            left -= 1;
                            // Down, the liquidity a tick adds going up
                            // leaves.
                            liquidity = liquidity.and_then(|in_range| {
                                if (net < 0) == a_to_b {
                                    in_range.checked_add(net.unsigned_abs())
                                } else {
                                    in_range.checked_sub(net.unsigned_abs())
                                }
                            });
                            dry |= liquidity.is_none_or(|in_range| in_range == 0);
                        }
                    }
                    ArrayAt::Made
                }
                Some(Slot::Empty) => ArrayAt::Empty { bump: array.bump },
                None => return Err(NOT_AN_ARRAY),
            };
            named[count] = Some(at);
            keys[count] = array.key;
            count += 1;
            Ok(true)
        })?;
        if count == 0 {
            return Err(match ends {
                Ends::Short {
                    not_held: Some(key),
                    ..
                } => Decline::NotHeld(key),
                Ends::Short { not_held: None, .. } => {
                    Decline::Layout("the request lets the leg name no tick array")
                }
                Ends::Whole | Ends::Stopped => {
                    Decline::Layout("no tick array in the swap's direction")
                }
            });
        }
        // The array the program asks for after the ones the leg names: it
        // derives that address before it finds it is not named.
        if let Ends::Short { index, .. } = ends {
            let (_, _, bump) = self.array_at(index)?;
            named[count] = Some(ArrayAt::NotNamed { bump });
        }
        // The tick the arrays end on is the last a walk is headed for.
        let mut bits_of_end = 0;
        if let (true, Some(start_tick)) = (left > 0, last_start) {
            furthest = self.end_of(start_tick, a_to_b);
            turns.toward(furthest, false);
            bits_of_end = compute::bits(furthest);
            left -= 1;
        }
        let (low, high) = if a_to_b {
            (furthest, self.state.tick_current)
        } else {
            (self.state.tick_current, furthest)
        };
        // The prices the walk computes, by the set bits of their ticks.
        // The tick the last turn lands on is priced once: any tick of
        // the walk. Each tick a turn is headed for is priced once.
        turns.bits = compute::most_bits(low, high) + bits_of_end + bits_of_ticks;
        // Under an oracle a group of ticks is a turn, and each turn also
        // prices the edge of its group, twice: different edges, one group
        // after the other from the pool's tick while every range has
        // liquidity, and anywhere in the walk where one has none and the
        // walk jumps it.
        let mut reached = (low, high);
        let adaptive = match &oracle {
            Some(oracle) => {
                let fee = &oracle.fee;
                let edges = price::adaptive_edges(fee, self.state.tick_current, now)?;
                let reach = (i64::from(wanted) + 1) * i64::from(fee.tick_group_size);
                reached = match (dry, a_to_b) {
                    (true, _) => (low, high),
                    (false, true) => (clamped(i64::from(high) - reach).max(low), high),
                    (false, false) => (low, clamped(i64::from(low) + reach).min(high)),
                };
                turns.bits +=
                    2 * compute::most_bits_of(reached.0, reached.1, fee.tick_group_size, wanted);
                Some(AdaptiveAt {
                    bits_once: edges.into_iter().flatten().map(compute::bits).sum::<u32>()
                        + u32::from(fee.major_swap_threshold_ticks).count_ones(),
                })
            }
            None => None,
        };
        // The turns past the ticks found stop between two of them: they
        // are turns under zero where any tick they can stop at is.
        for _ in 0..left {
            turns.toward(if reached.0 < 0 { reached.0 } else { reached.1 }, false);
        }
        // The instruction has three places: a swap of fewer arrays names
        // its last one again.
        for at in count..ARRAYS_MOST {
            keys[at] = keys[count - 1];
        }

        let no_address = Decline::Layout("an address of the swap cannot be derived");
        let source =
            pda::ata(&req.trader, &input.token_program, &input.mint).ok_or(no_address.clone())?;
        let destination =
            pda::ata(&req.recipient, &output.token_program, &output.mint).ok_or(no_address)?;
        let (owner_account_a, owner_account_b) = if a_to_b {
            (source, destination)
        } else {
            (destination, source)
        };
        // The limit is the request's in both modes. The program takes a
        // minimum of zero as it takes any other: it is not moved.
        let amounts = match req.mode {
            Mode::ExactIn => Amounts::ExactIn {
                amount_in: req.amount_in,
                min_out: req.min_out(),
            },
            Mode::ExactOut => Amounts::ExactOut {
                amount_out: req.amount_out,
                max_in: req.max_in(),
            },
        };
        let form = self.form();
        let named_accounts = trade::Accounts {
            trader: req.trader,
            pool: self.key,
            token_program_a: self.token_a.token_program,
            token_program_b: self.token_b.token_program,
            mint_a: self.token_a.mint,
            mint_b: self.token_b.mint,
            owner_account_a,
            vault_a: self.state.token_vault_a,
            owner_account_b,
            vault_b: self.state.token_vault_b,
            arrays: keys,
            oracle: self.oracle.0,
            oracle_written: oracle.is_some(),
        };
        let swap = match form {
            Form::Swap => trade::swap(&named_accounts, amounts, a_to_b),
            Form::SwapV2 => trade::swap_v2(&named_accounts, amounts, a_to_b),
        };
        let token_account = |address: Address, owner: Address, side: &Side| TokenAccount {
            address,
            owner,
            mint: side.mint,
            token_program: side.token_program,
        };
        let compute_units = match req.walk_steps {
            Some(_) => compute::units(&Burn {
                form,
                from_token_a: a_to_b == (req.mode == Mode::ExactIn),
                exact_in: req.mode == Mode::ExactIn,
                oracle_bump: self.oracle.1,
                adaptive,
                arrays: named,
                turns,
                mint_in: mint_at(mint_in.as_ref())?,
                mint_out: mint_at(mint_out.as_ref())?,
                // What the account paid into requires: nothing where it
                // is not made yet, and a memo where the caller does not
                // hold it, which is the most it can.
                memo: output.token_program != TOKEN_PROGRAM
                    && match accounts.get(&destination) {
                        Held::Present(account) => {
                            accounts::requires_memo(&account.data).unwrap_or(true)
                        }
                        Held::Absent => false,
                        Held::NotHeld => true,
                    },
                rewards: self.state.rewards,
            }),
            None => compute::UNITS_MOST,
        };
        Ok(Leg {
            swap,
            // A pinned output goes verbatim: its first amount is the output
            // wanted.
            amount_in_at: match req.mode {
                Mode::ExactIn => Some(trade::FIRST_AMOUNT_AT),
                Mode::ExactOut => None,
            },
            amount_in_mask: None,
            source,
            destination,
            input_token_program: input.token_program,
            output_token_program: output.token_program,
            before: Vec::new(),
            token_accounts: vec![
                token_account(source, req.trader, input),
                token_account(destination, req.recipient, output),
            ],
            // A swap creates nothing and extends nothing.
            payer_rent: 0,
            rent_ahead: 0,
            compute_units,
        })
    }
}

/// A caller that holds every account, as absent: what
/// [`Pool::reads`] lists the arrays of a swap against, since the list is
/// of all of them, held or not.
struct Everything;

impl Accounts for Everything {
    fn get(&self, _: &Address) -> Held {
        Held::Absent
    }
}
