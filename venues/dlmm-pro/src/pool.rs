//! **A pool, opened**: what its account said when it was written, ready to
//! be quoted and built on.

use std::sync::{Arc, Mutex, OnceLock};

use dad_token::account::requires_memo;
use dad_token::address::{TOKEN_2022_PROGRAM, TOKEN_PROGRAM};
use dad_token::fee::TransferFeeConfig;
use dad_token::mint::MintOf;
use dad_token::{mint as token_mint, pda, TransferFee};
use dad_venue::{
    Accounts, Address, Clock, Decline, Held, Info, Leg, LegReq, Mode, Pair, Pool, Query, Quoted,
    Refusal, Side, TokenAccount, Walk, Worked,
};

use crate::accounts::{Extension, Opens, PoolState, Tick, TickArray};
use crate::bitmap::{self, Far, Next};
use crate::compute::{self, Burn, MintAt};
use crate::price::{self, Start, Swap};
use crate::program::{self, PROGRAM};
use crate::trade;
use crate::INFO;

/// The most tick arrays walked from the pool's price. A leg with room names
/// one more, on the other side of that price.
pub const ARRAYS_MOST: usize = 8;

/// The addresses of arrays a pool keeps: both walks' and the ones behind.
const ARRAYS_KEPT: usize = 2 * (ARRAYS_MOST + 1);

const NOT_AN_ARRAY: Refusal = Refusal::Degenerate("not the pool's tick array");
const NOT_AN_EXTENSION: Refusal = Refusal::Degenerate("not the pool's bitmap extension");
const NO_ADDRESS: Refusal = Refusal::Degenerate("an account of the pool has no address");

/// A pool, opened.
#[derive(Debug, Clone)]
pub struct DlmmPro {
    key: Address,
    state: PoolState,
    x: Side,
    y: Side,
    /// The pool's bitmap extension, where it has one.
    extension: Option<Address>,
    /// The pool's oracle, which only a leg names: derived by the first, and
    /// shared as the arrays' addresses are.
    oracle: Arc<OnceLock<Address>>,
    /// The addresses of the arrays its swaps came to, by their index: each
    /// derived the first time a walk comes to it, and shared by every state
    /// of the pool opened from the one before ([`Pool::reopen`]).
    arrays: Arc<Mutex<Vec<(i32, Address)>>>,
    /// What its quotes read, where the caller's accounts stand.
    worked: Worked<Read>,
}

/// What a pool's quotes read, worked out once.
#[derive(Debug, Clone)]
struct Read {
    /// Whether the program's circuit breaker lets swaps run.
    breaker: Result<(), Refusal>,
    /// What the mint of X and the mint of Y withhold.
    fees: [Result<Option<TransferFeeConfig>, Refusal>; 2],
    /// The walk of a swap that gives X, and of one that gives Y.
    paths: [Path; 2],
}

/// A walk, with the ticks of its arrays that hold something.
#[derive(Debug, Clone)]
struct Path {
    ticks: Vec<Tick>,
    /// For each array, where its ticks end.
    arrays: Vec<usize>,
    /// Why the walk ends after them, where it is not the pool's end.
    missing: Option<Refusal>,
}

/// One step of a walk.
enum Step<'a> {
    Array(Address),
    Tick(&'a Tick),
}

impl DlmmPro {
    /// **The pool at `key`, from what `accounts` hold of it**: what
    /// [`dad_venue::Venue::open`] opens, as its own type.
    pub fn at(key: Address, accounts: &dyn Accounts) -> Result<DlmmPro, Refusal> {
        DlmmPro::open(key, accounts, None)
    }

    /// The same, keeping what was derived for the state `before` it.
    pub(crate) fn open(
        key: Address,
        accounts: &dyn Accounts,
        before: Option<&DlmmPro>,
    ) -> Result<DlmmPro, Refusal> {
        let account = accounts.owned(&key, &PROGRAM)?;
        let state = PoolState::decode(&account.data)
            .ok_or(Refusal::Degenerate("the account is not a pool"))?;
        if state.mint_x == state.mint_y {
            return Err(Refusal::Degenerate("the pool's two mints are one"));
        }
        let extension = match before.and_then(|before| before.extension) {
            Some(kept) => Some(kept),
            None if state.has_extension => Some(program::bitmap_extension(&key).ok_or(NO_ADDRESS)?),
            None => None,
        };
        let side = |mint: Address, under_2022: bool| Side {
            mint,
            token_program: if under_2022 {
                TOKEN_2022_PROGRAM
            } else {
                TOKEN_PROGRAM
            },
            // Both sides are token accounts: SOL is traded wrapped.
            native: false,
        };
        Ok(DlmmPro {
            key,
            x: side(state.mint_x, state.x_2022),
            y: side(state.mint_y, state.y_2022),
            state,
            extension,
            oracle: before.map_or_else(Arc::default, |before| Arc::clone(&before.oracle)),
            arrays: match before {
                Some(before) => Arc::clone(&before.arrays),
                None => Arc::new(Mutex::new(Vec::with_capacity(ARRAYS_KEPT))),
            },
            worked: Worked::NONE,
        })
    }

    /// The address of the array of index `index`: the one kept, or derived
    /// now and kept for the walks after this one.
    fn array_key(&self, index: i32) -> Result<Address, Refusal> {
        let Ok(mut kept) = self.arrays.lock() else {
            return program::tick_array(&self.key, index).ok_or(NO_ADDRESS);
        };
        if let Some((_, key)) = kept.iter().find(|(of, _)| *of == index) {
            return Ok(*key);
        }
        let key = program::tick_array(&self.key, index).ok_or(NO_ADDRESS)?;
        if kept.len() == ARRAYS_KEPT {
            kept.clear();
        }
        kept.push((index, key));
        Ok(key)
    }

    /// The address of the pool's oracle.
    fn oracle(&self) -> Option<Address> {
        if let Some(kept) = self.oracle.get() {
            return Some(*kept);
        }
        let derived = program::oracle(&self.key)?;
        Some(*self.oracle.get_or_init(|| derived))
    }

    /// The pool as its account had it.
    pub fn state(&self) -> &PoolState {
        &self.state
    }

    /// `true` where `input` is token X: the price falls.
    fn swap_for_y(&self, input: &Address) -> Result<bool, Refusal> {
        if *input == self.x.mint {
            Ok(true)
        } else if *input == self.y.mint {
            Ok(false)
        } else {
            Err(Refusal::NotThePool)
        }
    }

    /// The side a swap gives, and the one it receives.
    fn sides(&self, swap_for_y: bool) -> (&Side, &Side) {
        if swap_for_y {
            (&self.x, &self.y)
        } else {
            (&self.y, &self.x)
        }
    }

    /// **The first array that holds something from `from` on**, the way a
    /// swap goes. The extension is read where the search comes to it.
    fn next_array(
        &self,
        from: i32,
        swap_for_y: bool,
        accounts: &dyn Accounts,
    ) -> Result<Option<i32>, Refusal> {
        let far = match self.extension {
            Some(_) => Far::Unread,
            None => Far::Nothing,
        };
        let found = match bitmap::next(&self.state.bitmap, far, from, swap_for_y) {
            Next::NeedsExtension => {
                let key = self.extension.ok_or(NOT_AN_EXTENSION)?;
                let account = accounts.owned(&key, &PROGRAM)?;
                let extension = Extension::decode(&account.data)
                    .filter(|extension| extension.pool == self.key)
                    .ok_or(NOT_AN_EXTENSION)?;
                bitmap::next(&self.state.bitmap, Far::Read(&extension), from, swap_for_y)
            }
            found => found,
        };
        Ok(match found {
            Next::Array(index) => Some(index),
            Next::None | Next::NeedsExtension => None,
        })
    }

    /// The nearest array that holds something on the other side of the
    /// pool's price, where the request has room for it: a trade that lands
    /// first and moves the price the trader's way can start the swap there.
    fn behind(&self, walk: Walk, swap_for_y: bool, accounts: &dyn Accounts) -> Option<Address> {
        if usize::from(walk.0) <= ARRAYS_MOST {
            return None;
        }
        let from = after(self.state.array(), !swap_for_y);
        let index = self.next_array(from, !swap_for_y, accounts).ok()??;
        self.array_key(index).ok()
    }

    /// The addresses of the arrays a swap comes to, in its order, as many
    /// as `walk` allows.
    fn array_keys(
        &self,
        swap_for_y: bool,
        walk: Walk,
        accounts: &dyn Accounts,
        mut each: impl FnMut(Address),
    ) -> Result<(), Refusal> {
        let mut from = self.state.array();
        for _ in 0..usize::from(walk.0).min(ARRAYS_MOST) {
            let Some(index) = self.next_array(from, swap_for_y, accounts)? else {
                break;
            };
            each(self.array_key(index)?);
            from = after(index, swap_for_y);
        }
        Ok(())
    }

    /// The tick array at `key` as the caller holds it.
    fn array_data(&self, key: &Address, accounts: &dyn Accounts) -> Result<Arc<[u8]>, Refusal> {
        let account = accounts.account(key)?;
        if account.owner != PROGRAM {
            return Err(NOT_AN_ARRAY);
        }
        Ok(account.data)
    }

    /// **A swap's walk over the caller's accounts**: the arrays it comes
    /// to, as many as `walk` allows, and the ticks of each that hold
    /// something, until `each` answers `false`. What ends it before the
    /// pool does is the answer.
    fn walk(
        &self,
        swap_for_y: bool,
        walk: Walk,
        accounts: &dyn Accounts,
        mut each: impl FnMut(Step<'_>) -> Result<bool, Refusal>,
    ) -> Result<Option<Refusal>, Refusal> {
        let mut from = self.state.array();
        for _ in 0..usize::from(walk.0).min(ARRAYS_MOST) {
            let index = match self.next_array(from, swap_for_y, accounts) {
                Ok(Some(index)) => index,
                Ok(None) => return Ok(None),
                Err(missing) => return Ok(Some(missing)),
            };
            let key = self.array_key(index)?;
            let data = match self.array_data(&key, accounts) {
                Ok(data) => data,
                Err(missing) => return Ok(Some(missing)),
            };
            let Some(array) = TickArray::decode(&data, self.state.rewarded)
                .filter(|array| array.pool == self.key && array.index == index)
            else {
                return Ok(Some(NOT_AN_ARRAY));
            };
            if !each(Step::Array(key))? {
                return Ok(None);
            }
            let held = array.len();
            for place in 0..held {
                let place = if swap_for_y { held - 1 - place } else { place };
                let Some(tick) = array.tick(place) else {
                    continue;
                };
                // The program goes to the ticks at the pool's and under, or
                // to those over it.
                if (tick.id <= self.state.tick) != swap_for_y {
                    continue;
                }
                if !each(Step::Tick(&tick))? {
                    return Ok(None);
                }
            }
            from = after(index, swap_for_y);
        }
        Ok(None)
    }

    /// The walk of a swap, worked out.
    fn path(&self, swap_for_y: bool, accounts: &dyn Accounts) -> Path {
        let (mut ticks, mut arrays) = (Vec::new(), Vec::new());
        let ended = self.walk(swap_for_y, Walk::WIDEST, accounts, |step| {
            match step {
                Step::Array(_) => arrays.push(ticks.len()),
                Step::Tick(tick) => {
                    ticks.push(*tick);
                    if let Some(end) = arrays.last_mut() {
                        *end = ticks.len();
                    }
                }
            }
            Ok(true)
        });
        Path {
            ticks,
            arrays,
            missing: ended.unwrap_or_else(Some),
        }
    }

    /// **Each tick a swap comes to**, worked out or read, until `each`
    /// answers `false`: whether it did, or why the walk ended first.
    fn ticks(
        &self,
        read: Option<&Read>,
        swap_for_y: bool,
        q: &Query<'_>,
        mut each: impl FnMut(&Tick) -> Result<bool, Refusal>,
    ) -> Result<(), Refusal> {
        let mut stopped = false;
        let missing = match read {
            Some(read) => {
                let [down, up] = &read.paths;
                let path = if swap_for_y { down } else { up };
                let walked = usize::from(q.walk.0).min(path.arrays.len());
                let end = match walked.checked_sub(1) {
                    Some(last) => path.arrays.get(last).copied().unwrap_or(0),
                    None => 0,
                };
                for tick in path.ticks.iter().take(end) {
                    if !each(tick)? {
                        stopped = true;
                        break;
                    }
                }
                // A walk shorter than what was worked out ends at its own
                // last array.
                path.missing
                    .as_ref()
                    .filter(|_| usize::from(q.walk.0).min(ARRAYS_MOST) > path.arrays.len())
                    .cloned()
            }
            None => self.walk(swap_for_y, q.walk, q.accounts, |step| {
                if let Step::Tick(tick) = step {
                    stopped = !each(tick)?;
                }
                Ok(!stopped)
            })?,
        };
        if stopped {
            Ok(())
        } else {
            Err(missing.unwrap_or(Refusal::NoDepth))
        }
    }

    /// What the mint of `side` withholds on a transfer. A mint that calls a
    /// program on transfer, or does not transfer, is not priced.
    fn withheld(
        side: &Side,
        accounts: &dyn Accounts,
    ) -> Result<Option<TransferFeeConfig>, Refusal> {
        if side.token_program == TOKEN_PROGRAM {
            return Ok(None);
        }
        let mint = accounts.owned(&side.mint, &side.token_program)?;
        token_mint::movable_fee(&mint.data, MintOf::Pair)
    }

    /// The fee of the mint of X (`x`) or of Y at `epoch`, worked out or
    /// read.
    fn fee_of(
        &self,
        read: Option<&Read>,
        x: bool,
        q: &Query<'_>,
    ) -> Result<Option<TransferFee>, Refusal> {
        let config = match read {
            Some(read) => {
                let [of_x, of_y] = &read.fees;
                if x { of_x } else { of_y }.clone()?
            }
            None => Self::withheld(if x { &self.x } else { &self.y }, q.accounts)?,
        };
        Ok(config.map(|config| *config.active(q.clock.epoch)))
    }

    /// **Whether the program's circuit breaker lets swaps run**: the pool
    /// authority holds none until an operator makes one, and lamports sent
    /// there make no breaker either. Its swap bit turns off every pool's
    /// swaps, the partial fill's too.
    fn breaker(accounts: &dyn Accounts) -> Result<(), Refusal> {
        match accounts.get(&program::POOL_AUTHORITY) {
            Held::Absent => Ok(()),
            Held::NotHeld => Err(Refusal::NotHeld(program::POOL_AUTHORITY)),
            Held::Present(account) if account.owner != PROGRAM => Ok(()),
            Held::Present(account) => match crate::accounts::swaps_off(&account.data) {
                Some(false) => Ok(()),
                Some(true) => Err(Refusal::Inactive(
                    "the program's circuit breaker turned swaps off",
                )),
                None => Err(Refusal::Degenerate(
                    "the pool authority holds no circuit breaker",
                )),
            },
        }
    }

    /// **The rate a swap at `clock` is charged**, where the pool trades
    /// then.
    fn trading(&self, clock: &Clock) -> Result<u64, Refusal> {
        if !self.state.enabled {
            return Err(Refusal::Inactive("the pool has its swaps turned off"));
        }
        let point = if self.state.in_seconds {
            u64::try_from(clock.unix_timestamp).unwrap_or(0)
        } else {
            clock.slot
        };
        match self.state.opens {
            Opens::Always => {}
            Opens::At(opens) if point >= opens => {}
            Opens::At(_) => return Err(Refusal::Inactive("the pool is not open yet")),
            Opens::Unknown => {
                return Err(Refusal::Inactive(
                    "the pool opens by a rule the program does not know",
                ))
            }
        }
        price::rate(&self.state, clock).ok_or(Refusal::Degenerate("the pool's fee overflows"))
    }

    /// What a quote and a spot answer read first: the direction, the rate,
    /// and what each mint withholds.
    fn start<'a>(&'a self, q: &'a Query<'_>) -> Result<Asked<'a>, Refusal> {
        if q.amount == 0 {
            return Err(Refusal::Degenerate("zero amount"));
        }
        let swap_for_y = self.swap_for_y(&q.input)?;
        let rate = self.trading(q.clock)?;
        let read = self.worked.at(q.accounts);
        match read {
            Some(read) => read.breaker.clone()?,
            None => Self::breaker(q.accounts)?,
        }
        Ok(Asked {
            swap_for_y,
            rate,
            fee_in: self.fee_of(read, swap_for_y, q)?,
            fee_out: self.fee_of(read, !swap_for_y, q)?,
            read,
        })
    }
}

/// A query, read.
struct Asked<'a> {
    swap_for_y: bool,
    rate: u64,
    fee_in: Option<TransferFee>,
    fee_out: Option<TransferFee>,
    read: Option<&'a Read>,
}

/// The next array's index past `index`, the way a swap goes.
fn after(index: i32, swap_for_y: bool) -> i32 {
    if swap_for_y {
        index.saturating_sub(1)
    } else {
        index.saturating_add(1)
    }
}

impl Pool for DlmmPro {
    fn info(&self) -> &'static Info {
        &INFO
    }

    fn key(&self) -> Address {
        self.key
    }

    /// Token X is the base and token Y the quote, as the pool orders them.
    fn pair(&self) -> Pair {
        Pair {
            base: self.x,
            quote: self.y,
        }
    }

    /// The program's circuit breaker, the bitmap extension where the pool
    /// has one, each mint under Token-2022, the arrays of the swap, and the
    /// one behind the price where a leg has room for it.
    fn reads(&self, input: &Address, walk: Walk, accounts: &dyn Accounts) -> Vec<Address> {
        let mut keys = Vec::with_capacity(5 + ARRAYS_MOST);
        keys.push(program::POOL_AUTHORITY);
        keys.extend(self.extension);
        for side in [&self.x, &self.y] {
            if side.token_program != TOKEN_PROGRAM {
                keys.push(side.mint);
            }
        }
        if let Ok(swap_for_y) = self.swap_for_y(input) {
            // Up to an extension the caller does not hold yet, which is in
            // the list.
            let _ = self.array_keys(swap_for_y, walk, accounts, |key| keys.push(key));
            keys.extend(self.behind(walk, swap_for_y, accounts));
        }
        keys
    }

    /// The pool authority, one for every pool of the program: a quote asks
    /// only whether a circuit breaker there turns swaps off.
    fn shared(&self, key: &Address) -> bool {
        *key == program::POOL_AUTHORITY
    }

    fn quote(&self, q: &Query<'_>) -> Result<Quoted, Refusal> {
        let asked = self.start(q)?;
        if q.mode == Mode::ExactOut {
            return Err(Refusal::Unsupported("the venue pins no output"));
        }
        // What the input's mint withholds never reaches the pool.
        let amount = price::arrives(asked.fee_in.as_ref(), q.amount)
            .filter(|amount| *amount != 0)
            .ok_or(Refusal::NoDepth)?;
        let start = Start::of(&self.state, asked.rate, asked.swap_for_y, amount);
        let mut swap = Swap::new(start);
        self.ticks(asked.read, asked.swap_for_y, q, |tick| {
            swap.cross(tick)?;
            Ok(!swap.done())
        })?;
        let (sent, fee, ticks) = swap.paid();
        let amount = price::arrives(asked.fee_out.as_ref(), sent)
            .filter(|amount| *amount != 0)
            .ok_or(Refusal::NoDepth)?;
        let (input, output) = self.sides(asked.swap_for_y);
        Ok(Quoted {
            amount,
            fee_amount: fee,
            fee_mint: if start.fee_on_input {
                input.mint
            } else {
                output.mint
            },
            walk_steps: Some(ticks),
        })
    }

    /// At the price the next atom trades at: the pool's where it has
    /// liquidity in range, and otherwise the first tick's that has any on
    /// its far side or orders that sell that way.
    fn at_spot(&self, q: &Query<'_>) -> Result<u64, Refusal> {
        let asked = self.start(q)?;
        for fee in [&asked.fee_in, &asked.fee_out] {
            // A mint that leaves nothing of the largest transfer leaves
            // nothing of any.
            if price::arrives(fee.as_ref(), u64::MAX) == Some(0) {
                return Err(Refusal::NoDepth);
            }
        }
        let start = Start::of(&self.state, asked.rate, asked.swap_for_y, 1);
        let mut swap = Swap::new(start);
        let mut found = None;
        self.ticks(asked.read, asked.swap_for_y, q, |tick| {
            found = swap.next_price(tick)?;
            Ok(found.is_none())
        })?;
        price::at_spot(
            q.amount,
            found.ok_or(Refusal::NoDepth)?,
            asked.rate,
            asked.swap_for_y,
            q.mode == Mode::ExactIn,
            asked.fee_in.as_ref(),
            asked.fee_out.as_ref(),
        )
        .ok_or(Refusal::NoDepth)
    }

    fn reopen(&self, accounts: &dyn Accounts) -> Option<Result<Arc<dyn Pool>, Refusal>> {
        Some(
            DlmmPro::open(self.key, accounts, Some(self))
                .map(|pool| Arc::new(pool) as Arc<dyn Pool>),
        )
    }

    /// What each mint withholds, and the two walks.
    fn work_out(&mut self, accounts: &dyn Accounts) {
        self.worked = Worked::out(accounts, |accounts| Read {
            breaker: Self::breaker(accounts),
            fees: [&self.x, &self.y].map(|side| Self::withheld(side, accounts)),
            paths: [true, false].map(|swap_for_y| self.path(swap_for_y, accounts)),
        });
    }

    /// The ticks worked out, and the ends of their arrays.
    fn prepared_bytes(&self) -> u64 {
        self.worked.value().map_or(0, |read| {
            read.paths
                .iter()
                .map(|path| {
                    size_of_val(path.ticks.as_slice()) + size_of_val(path.arrays.as_slice())
                })
                .sum::<usize>() as u64
        })
    }

    fn leg(&self, req: &LegReq, accounts: &dyn Accounts, clock: &Clock) -> Result<Leg, Decline> {
        let swap_for_y = if req.input == self.x.mint && req.output == self.y.mint {
            true
        } else if req.input == self.y.mint && req.output == self.x.mint {
            false
        } else {
            return Err(Decline::Layout("the mints are not the pool's"));
        };
        if req.mode == Mode::ExactOut {
            return Err(Decline::ExactOutShape("the venue pins no output"));
        }
        self.trading(clock)?;
        Self::breaker(accounts)?;
        let (input, output) = self.sides(swap_for_y);
        let mints = [mint_at(input, accounts)?, mint_at(output, accounts)?];

        // The array behind the price first: the program passes over it to
        // the one it starts in.
        let mut arrays = Vec::with_capacity(ARRAYS_MOST + 1);
        if let Some(behind) = self.behind(req.walk, swap_for_y, accounts) {
            if self.array_data(&behind, accounts).is_ok() {
                arrays.push(behind);
            }
        }
        let first = arrays.len();
        // On the way, the ticks the quote came to whose orders it filled.
        let (mut ticks, mut orders) = (0, 0);
        let missing = self.walk(swap_for_y, req.walk, accounts, |step| {
            match step {
                Step::Array(key) => arrays.push(key),
                Step::Tick(tick) if ticks < req.walk_steps.unwrap_or(0) => {
                    ticks += 1;
                    orders += u32::from(tick.sells_orders(swap_for_y));
                }
                Step::Tick(_) => {}
            }
            Ok(true)
        })?;
        if arrays.len() == first {
            return Err(match missing {
                Some(missing) => Decline::from(missing),
                None => Decline::Layout("no tick array to trade on in the swap's direction"),
            });
        }
        let no_address = Decline::Layout("an address of the swap cannot be derived");
        let source =
            pda::ata(&req.trader, &input.token_program, &input.mint).ok_or(no_address.clone())?;
        let destination = pda::ata(&req.recipient, &output.token_program, &output.mint)
            .ok_or(no_address.clone())?;
        let swap = trade::swap(
            &trade::Accounts {
                trader: req.trader,
                pool: self.key,
                extension: self.extension,
                reserve_x: self.state.reserve_x,
                reserve_y: self.state.reserve_y,
                user_in: source,
                user_out: destination,
                mint_x: self.x.mint,
                mint_y: self.y.mint,
                oracle: self.oracle().ok_or(no_address)?,
                token_program_x: self.x.token_program,
                token_program_y: self.y.token_program,
                arrays: &arrays,
            },
            req.amount_in,
            req.min_out(),
        );
        let needs = |address: Address, owner: Address, side: &Side| TokenAccount {
            address,
            owner,
            mint: side.mint,
            token_program: side.token_program,
        };
        Ok(Leg {
            swap,
            amount_in_at: Some(trade::AMOUNT_IN_AT),
            amount_in_mask: None,
            source,
            destination,
            input_token_program: input.token_program,
            output_token_program: output.token_program,
            before: Vec::new(),
            token_accounts: vec![
                needs(source, req.trader, input),
                needs(destination, req.recipient, output),
            ],
            // A swap creates nothing and extends nothing.
            payer_rent: 0,
            rent_ahead: 0,
            compute_units: compute::units(&Burn {
                arrays: arrays.len() as u32,
                ticks: req.walk_steps,
                orders,
                mints,
                memo: output.token_program != TOKEN_PROGRAM
                    && match accounts.get(&destination) {
                        Held::Present(account) => requires_memo(&account.data).unwrap_or(true),
                        Held::Absent => false,
                        Held::NotHeld => true,
                    },
            }),
        })
    }
}

/// What the mint of `side` costs a transfer, where it is under Token-2022.
fn mint_at(side: &Side, accounts: &dyn Accounts) -> Result<Option<MintAt>, Refusal> {
    if side.token_program == TOKEN_PROGRAM {
        return Ok(None);
    }
    let fee = DlmmPro::withheld(side, accounts)?;
    let mint = accounts.owned(&side.mint, &side.token_program)?;
    let mut extensions = 0;
    for extension in token_mint::extensions(&mint.data)? {
        extension?;
        extensions += 1;
    }
    Ok(Some(MintAt {
        extensions,
        transfer_fee: fee.is_some(),
    }))
}
