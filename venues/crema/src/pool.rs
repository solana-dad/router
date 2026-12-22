//! **A pool, opened**: what its account said when it was written, ready to
//! be quoted and built on.

use std::ops::ControlFlow;
use std::sync::{Arc, Mutex};

use dad_token::address::TOKEN_PROGRAM;
use dad_token::pda;
use dad_venue::{
    Accounts, Address, Clock, Decline, Held, Info, Leg, LegReq, Mode, Pair, Pool, Query, Quoted,
    Refusal, Side, TokenAccount, Walk, Worked,
};

use crate::accounts::{array_of, is_map, next_array, PoolState, Tick, TICKS_PER_ARRAY};
use crate::price::{self, Done, Swap};
use crate::program::{self, PROGRAM};
use crate::trade;
use crate::INFO;

/// The most tick arrays a leg names, and so the most a quote walks.
pub const ARRAYS_MOST: usize = 6;

/// The addresses of arrays a pool keeps: those of a walk each way.
const ARRAYS_KEPT: usize = 2 * ARRAYS_MOST;

const NOT_AN_ARRAY: Refusal = Refusal::Degenerate("not the pool's tick array");
const NOT_A_MAP: Refusal = Refusal::Degenerate("not the pool's map of tick arrays");
const NO_ADDRESS: Refusal = Refusal::Degenerate("an account of the pool has no address");
const PAUSED: Refusal = Refusal::Inactive("the pool is paused");
const OVERFLOW: Refusal = Refusal::NoDepth;

/// A pool, opened.
#[derive(Debug, Clone)]
pub struct Crema {
    key: Address,
    state: PoolState,
    /// The pool's map of the arrays that hold a tick.
    map: Address,
    /// The addresses of the arrays its walks came to, by their index: each
    /// derived the first time, and shared by every state of the pool opened
    /// from the one before ([`Pool::reopen`]).
    arrays: Arc<Mutex<Vec<(u16, Address)>>>,
    /// The ticks its walks come to, downward and upward, where the
    /// caller's accounts stand.
    worked: Worked<[Way; 2]>,
}

/// **The ticks of the walks one way**, in their order.
#[derive(Debug, Clone, Default)]
struct Way {
    /// Each with how many arrays a walk has come to at it.
    ticks: Vec<(u8, Tick)>,
    /// What stops a walk past them, and the arrays it has come to there.
    end: Option<(u8, Refusal)>,
}

impl Crema {
    /// **The pool at `key`, from what `accounts` hold of it**: its own
    /// account. What [`dad_venue::Venue::open`] opens, as its own type.
    pub fn at(key: Address, accounts: &dyn Accounts) -> Result<Crema, Refusal> {
        Crema::open(key, accounts, None)
    }

    /// The same, keeping what was derived for the state `before`.
    pub(crate) fn open(
        key: Address,
        accounts: &dyn Accounts,
        before: Option<&Crema>,
    ) -> Result<Crema, Refusal> {
        let account = accounts.owned(&key, &PROGRAM)?;
        let state = PoolState::decode(&account.data)
            .ok_or(Refusal::Degenerate("the account is not a pool"))?;
        if state.mint_a == state.mint_b {
            return Err(Refusal::Degenerate("the pool's two mints are one"));
        }
        let (map, arrays) = match before {
            Some(before) => (before.map, Arc::clone(&before.arrays)),
            None => (
                program::tick_array_map(&key).ok_or(NO_ADDRESS)?,
                Arc::new(Mutex::new(Vec::with_capacity(ARRAYS_KEPT))),
            ),
        };
        Ok(Crema {
            key,
            state,
            map,
            arrays,
            worked: Worked::NONE,
        })
    }

    /// The pool as its account had it.
    pub fn state(&self) -> &PoolState {
        &self.state
    }

    /// The address of the array of index `index`: the one kept, or derived
    /// now and kept.
    fn array_key(&self, index: u16) -> Result<Address, Refusal> {
        let Ok(mut kept) = self.arrays.lock() else {
            return program::tick_array(&self.key, index).ok_or(NO_ADDRESS);
        };
        if let Some((_, key)) = kept.iter().find(|(i, _)| *i == index) {
            return Ok(*key);
        }
        let key = program::tick_array(&self.key, index).ok_or(NO_ADDRESS)?;
        if kept.len() == ARRAYS_KEPT {
            kept.clear();
        }
        kept.push((index, key));
        Ok(key)
    }

    /// The side of `mint`: the program trades SPL Token mints alone.
    fn side(mint: Address) -> Side {
        Side {
            mint,
            token_program: TOKEN_PROGRAM,
            // Both sides are token accounts: SOL is traded wrapped.
            native: false,
        }
    }

    /// `true` where `input` is token A: the price falls.
    fn a_to_b(&self, input: &Address) -> Result<bool, Refusal> {
        if *input == self.state.mint_a {
            Ok(true)
        } else if *input == self.state.mint_b {
            Ok(false)
        } else {
            Err(Refusal::NotThePool)
        }
    }

    /// **The first place a walk looks at**: the pool's own tick downward,
    /// the one above it upward.
    fn first_place(&self, a_to_b: bool) -> Option<u32> {
        let own = self.state.place(self.state.tick)?;
        let first = if a_to_b { own } else { own.checked_add(1)? };
        (first <= price::places(self.state.tick_spacing)).then_some(first)
    }

    /// The pool's map.
    fn map(&self, accounts: &dyn Accounts) -> Result<Arc<[u8]>, Refusal> {
        let map = accounts.owned(&self.map, &PROGRAM)?;
        if !is_map(&map.data) {
            return Err(NOT_A_MAP);
        }
        Ok(map.data)
    }

    /// **The arrays of a walk one way**, by their index, as the pool's map
    /// lists them, `walk` of them at most, [`ARRAYS_MOST`] in all.
    fn indices(&self, map: &[u8], a_to_b: bool, walk: Walk) -> impl Iterator<Item = u16> + use<'_> {
        let most = usize::from(walk.0).min(ARRAYS_MOST);
        let mut found = [None; ARRAYS_MOST];
        let mut from = self
            .first_place(a_to_b)
            .and_then(|place| u16::try_from(place / TICKS_PER_ARRAY).ok());
        for slot in found.iter_mut().take(most) {
            let Some(index) = from.and_then(|from| next_array(map, from, a_to_b)) else {
                break;
            };
            *slot = Some(index);
            from = if a_to_b {
                index.checked_sub(1)
            } else {
                index.checked_add(1)
            };
        }
        found.into_iter().flatten()
    }

    /// **Each tick of a walk one way**, in its order, with how many arrays
    /// the walk has come to, until `each` breaks. What stops a walk that is
    /// not done by then: an array the caller does not hold, one that is not
    /// the pool's, or no depth.
    fn each_tick(
        &self,
        a_to_b: bool,
        walk: Walk,
        accounts: &dyn Accounts,
        mut each: impl FnMut(u8, &Tick) -> ControlFlow<()>,
    ) -> Result<ControlFlow<()>, (u8, Refusal)> {
        let map = self.map(accounts).map_err(|why| (0, why))?;
        let first = self.first_place(a_to_b).ok_or((0, Refusal::NoDepth))?;
        for (n, index) in self.indices(&map, a_to_b, walk).enumerate() {
            let come = n as u8 + 1;
            let key = self.array_key(index).map_err(|why| (come, why))?;
            let array = accounts.owned(&key, &PROGRAM).map_err(|why| (come, why))?;
            if array_of(&array.data) != Some((self.key, index, self.state.tick_spacing)) {
                return Err((come, NOT_AN_ARRAY));
            }
            // The places of the array the walk passes: all of them, or
            // from its first place on in the array it starts in.
            let start = u32::from(index) * TICKS_PER_ARRAY;
            let from = first.checked_sub(start).filter(|at| *at < TICKS_PER_ARRAY);
            for i in 0..TICKS_PER_ARRAY {
                let at = if a_to_b { TICKS_PER_ARRAY - 1 - i } else { i };
                if from.is_some_and(|from| if a_to_b { at > from } else { at < from }) {
                    continue;
                }
                if let Some(tick) = Tick::read(&array.data, at) {
                    if each(come, &tick).is_break() {
                        return Ok(ControlFlow::Break(()));
                    }
                }
            }
        }
        Ok(ControlFlow::Continue(()))
    }

    /// The ticks of the walks one way, worked out.
    fn way(&self, a_to_b: bool, accounts: &dyn Accounts) -> Way {
        let mut ticks = Vec::new();
        let end = self
            .each_tick(a_to_b, Walk::WIDEST, accounts, |come, tick| {
                ticks.push((come, *tick));
                ControlFlow::Continue(())
            })
            .err();
        Way { ticks, end }
    }

    /// **The ticks of a walk, worked out or read**: `Ok` where `each` broke,
    /// the refusal of a walk that is not done otherwise.
    fn walked(
        &self,
        q: &Query<'_>,
        a_to_b: bool,
        mut each: impl FnMut(&Tick) -> ControlFlow<()>,
    ) -> Result<(), Refusal> {
        let Some(ways) = self.worked.at(q.accounts) else {
            return match self.each_tick(a_to_b, q.walk, q.accounts, |_, tick| each(tick)) {
                Ok(ControlFlow::Break(())) => Ok(()),
                Ok(ControlFlow::Continue(())) => Err(Refusal::NoDepth),
                Err((_, why)) => Err(why),
            };
        };
        let way = &ways[usize::from(!a_to_b)];
        for (come, tick) in &way.ticks {
            if *come > q.walk.0 {
                return Err(Refusal::NoDepth);
            }
            if each(tick).is_break() {
                return Ok(());
            }
        }
        match &way.end {
            Some((come, why)) if *come <= q.walk.0 => Err(why.clone()),
            _ => Err(Refusal::NoDepth),
        }
    }

    /// What a quote and a spot answer refuse first, in the contract's
    /// order: zero, the mint, a pool that does not trade.
    fn asked(&self, q: &Query<'_>) -> Result<bool, Refusal> {
        if q.amount == 0 {
            return Err(Refusal::Degenerate("zero amount"));
        }
        let a_to_b = self.a_to_b(&q.input)?;
        if self.state.paused {
            return Err(PAUSED);
        }
        Ok(a_to_b)
    }
}

impl Pool for Crema {
    fn info(&self) -> &'static Info {
        &INFO
    }

    fn key(&self) -> Address {
        self.key
    }

    fn pair(&self) -> Pair {
        Pair {
            base: Crema::side(self.state.mint_a),
            quote: Crema::side(self.state.mint_b),
        }
    }

    /// The map, and the arrays it lists on the way of a swap of `input`.
    fn reads(&self, input: &Address, walk: Walk, accounts: &dyn Accounts) -> Vec<Address> {
        let mut keys = Vec::with_capacity(1 + ARRAYS_MOST);
        keys.push(self.map);
        let Ok(a_to_b) = self.a_to_b(input) else {
            return keys;
        };
        if let Held::Present(map) = accounts.get(&self.map) {
            if map.owner == PROGRAM && is_map(&map.data) {
                keys.extend(
                    self.indices(&map.data, a_to_b, walk)
                        .filter_map(|index| self.array_key(index).ok()),
                );
            }
        }
        keys
    }

    fn quote(&self, q: &Query<'_>) -> Result<Quoted, Refusal> {
        let a_to_b = self.asked(q)?;
        let mut swap = Swap::new(
            self.state.sqrt_price,
            self.state.liquidity,
            self.state.fee_rate,
            a_to_b,
            q.mode == Mode::ExactIn,
            q.amount,
        );
        let mut done: Option<Result<Done, Refusal>> = None;
        self.walked(q, a_to_b, |tick| match swap.turn(tick) {
            Ok(None) => ControlFlow::Continue(()),
            Ok(Some(ended)) => {
                done = Some(Ok(ended));
                ControlFlow::Break(())
            }
            Err(_) => {
                done = Some(Err(OVERFLOW));
                ControlFlow::Break(())
            }
        })?;
        let done = done.unwrap_or(Err(Refusal::NoDepth))?;
        if done.amount == 0 {
            return Err(Refusal::NoDepth);
        }
        Ok(Quoted {
            amount: done.amount,
            fee_amount: done.fee,
            fee_mint: q.input,
            walk_steps: Some(done.turns),
        })
    }

    fn at_spot(&self, q: &Query<'_>) -> Result<u64, Refusal> {
        let a_to_b = self.asked(q)?;
        let mut swap = Swap::new(
            self.state.sqrt_price,
            self.state.liquidity,
            self.state.fee_rate,
            a_to_b,
            true,
            0,
        );
        let mut found = None;
        self.walked(q, a_to_b, |tick| match swap.trades_before(tick) {
            None => ControlFlow::Continue(()),
            Some(sqrt_price) => {
                found = Some(sqrt_price);
                ControlFlow::Break(())
            }
        })?;
        found
            .and_then(|sqrt_price| {
                price::at_spot(
                    q.amount,
                    sqrt_price,
                    self.state.fee_rate,
                    a_to_b,
                    q.mode == Mode::ExactIn,
                )
            })
            .ok_or(Refusal::NoDepth)
    }

    fn reopen(&self, accounts: &dyn Accounts) -> Option<Result<Arc<dyn Pool>, Refusal>> {
        Some(
            Crema::open(self.key, accounts, Some(self)).map(|pool| Arc::new(pool) as Arc<dyn Pool>),
        )
    }

    /// The ticks of the walks each way.
    fn work_out(&mut self, accounts: &dyn Accounts) {
        self.worked = Worked::out(accounts, |accounts| {
            [true, false].map(|a_to_b| self.way(a_to_b, accounts))
        });
    }

    /// The ticks worked out.
    fn prepared_bytes(&self) -> u64 {
        self.worked.value().map_or(0, |ways| {
            ways.iter()
                .map(|way| (way.ticks.capacity() * size_of::<(u8, Tick)>()) as u64)
                .sum()
        })
    }

    fn leg(&self, req: &LegReq, accounts: &dyn Accounts, _clock: &Clock) -> Result<Leg, Decline> {
        let a_to_b = if req.input == self.state.mint_a && req.output == self.state.mint_b {
            true
        } else if req.input == self.state.mint_b && req.output == self.state.mint_a {
            false
        } else {
            return Err(Decline::Layout("the mints are not the pool's"));
        };
        if self.state.paused {
            return Err(PAUSED.into());
        }
        if req.pays_another_wallet() {
            return Err(Decline::Recipient(
                "the program pays only the wallet that signs",
            ));
        }
        let map = self.map(accounts)?;
        let mut named = [Address::default(); ARRAYS_MOST];
        let mut count = 0;
        for index in self.indices(&map, a_to_b, req.walk) {
            let key = self.array_key(index)?;
            // A quote stops at the first array the caller does not hold:
            // so does the leg.
            if !matches!(accounts.get(&key), Held::Present(_)) {
                break;
            }
            named[count] = key;
            count += 1;
        }
        let no_address = Decline::Layout("an address of the swap cannot be derived");
        let source = pda::ata(&req.trader, &TOKEN_PROGRAM, &req.input).ok_or(no_address.clone())?;
        let destination = pda::ata(&req.trader, &TOKEN_PROGRAM, &req.output).ok_or(no_address)?;
        let (user_a, user_b) = if a_to_b {
            (source, destination)
        } else {
            (destination, source)
        };
        let (amount, limit, exact_in) = match req.mode {
            Mode::ExactIn => (req.amount_in, req.min_out(), true),
            Mode::ExactOut => (req.amount_out, req.max_in(), false),
        };
        let swap = trade::swap(
            &trade::Accounts {
                config: self.state.config,
                pool: self.key,
                mint_a: self.state.mint_a,
                mint_b: self.state.mint_b,
                user_a,
                user_b,
                vault_a: self.state.vault_a,
                vault_b: self.state.vault_b,
                map: self.map,
                trader: req.trader,
                arrays: &named[..count],
            },
            &trade::Args {
                amount,
                limit,
                sqrt_price_limit: price::limit(a_to_b),
                a_to_b,
                exact_in,
            },
        );
        let needs = |address: Address, owner: Address, mint: Address| TokenAccount {
            address,
            owner,
            mint,
            token_program: TOKEN_PROGRAM,
        };
        Ok(Leg {
            swap,
            amount_in_at: match req.mode {
                Mode::ExactIn => Some(trade::AMOUNT_AT),
                Mode::ExactOut => None,
            },
            amount_in_mask: None,
            source,
            destination,
            input_token_program: TOKEN_PROGRAM,
            output_token_program: TOKEN_PROGRAM,
            before: Vec::new(),
            token_accounts: vec![
                needs(source, req.trader, req.input),
                needs(destination, req.trader, req.output),
            ],
            // A swap creates nothing and extends nothing.
            payer_rent: 0,
            rent_ahead: 0,
            compute_units: crate::compute::units(req.walk_steps),
        })
    }
}
