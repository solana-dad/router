//! **A pair, opened**: what its account said when it was written, ready to
//! be quoted and built on.

use std::sync::Arc;

use dad_token::address::{SYSTEM_PROGRAM, TOKEN_2022_PROGRAM, TOKEN_PROGRAM};
use dad_token::fee::TransferFeeConfig;
use dad_token::mint::MintOf;
use dad_token::{mint as token_mint, pda, TransferFee};
use dad_venue::{
    Account, Accounts, Address, Clock, Decline, Held, Info, JitBins, JitRead, JitReads, Leg,
    LegReq, Mode, Pair, Pool, Query, Quoted, Reading, Refusal, Side, TokenAccount, Walk, Worked,
};

use crate::accounts::{self, array_of, ActivationType, Bin, BinArray, Extension, LbPair};
use crate::bitmap::{self, Next};
use crate::compute::{self, Burn, MintAt};
use crate::kept::Kept;
use crate::laid::{Asked, Builder, Ways};
use crate::price::{self, Fees, Layers, Start, Swap, REGIMES};
use crate::program::{self, PROGRAM};
use crate::trade::{self, Amounts, Form};
use crate::worked::{Arrays, Ended, Found, Read};
use crate::INFO;

/// The most bin arrays walked from the quoted price. A leg with room can
/// also name one array on the other side of that price.
pub const ARRAYS_MOST: usize = 8;
/// The bin arrays a kernel 4 candidate names, at most.
const JIT_BIN_ARRAYS: usize = 3;
/// The most bins kernel 4 walks a quote across.
const JIT_MOST_BINS: u8 = 8;

/// A pair, opened.
#[derive(Debug, Clone)]
pub struct Dlmm {
    key: Address,
    state: LbPair,
    token_x: Side,
    token_y: Side,
    /// The pair's bitmap extension: an address, whether an account is
    /// there or not.
    extension: Address,
    /// The addresses of the bin arrays its swaps came to. Shared by every
    /// state of the pair that is opened from the one before
    /// ([`Pool::reopen`]).
    kept: Arc<Kept>,
    /// What its quotes read, where the caller's accounts stand.
    worked: Worked<Read>,
    /// The arrays the state before worked out, until this one works its
    /// own.
    before: Arrays,
}

/// What the caller holds at an address the program derives, as the
/// program would take it.
enum Slot<'a> {
    /// An account of the program's.
    Ours(&'a Account),
    /// No account, or one nobody made: an address somebody sent lamports
    /// to is the System program's and has no data.
    Empty,
}

/// The account at an address the program derives, as the program takes
/// it. `None` for one the caller does not hold, and for one that is
/// neither the program's nor empty, which the program refuses.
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

const NOT_AN_ARRAY: Refusal = Refusal::Degenerate("not the pair's bin array");
const NOT_AN_EXTENSION: Refusal = Refusal::Degenerate("not the pair's bitmap extension");
const NO_ADDRESS: Refusal = Refusal::Degenerate("a bin array of the pair has no address");

/// One step of a walk ([`Dlmm::walk`]).
enum Step<'a> {
    /// The program goes to the array at this address, of index `index`,
    /// found by a search of the bitmap from array `from`.
    Array { key: Address, from: i32, index: i32 },
    /// A bin of the array it is in, with its id.
    Bin { id: i32, bin: &'a Bin },
}

/// What a walk's caller answers at a step ([`Dlmm::walk`]).
#[derive(Clone, Copy, PartialEq, Eq)]
enum Go {
    /// Go on.
    On,
    /// Stop here.
    Stop,
    /// Go on, array by array: the bins from here on are not wanted. The
    /// walk comes to the same arrays and ends the same way, and reads no
    /// more bins on the way ([`price::leave`]).
    Arrays,
}

/// How a walk ended.
enum Ends {
    /// Where its caller said to stop.
    Stopped,
    /// With the last array the program goes to: no array with liquidity is
    /// left that way, or the scale ends.
    Whole,
    /// Before an array the program goes to: the caller does not hold it,
    /// or the chain has no account there (the answer), or the request lets
    /// a leg name no more (none).
    Short(Option<Refusal>),
}

impl Dlmm {
    /// **The pair at `key`, from what `accounts` hold of it.** `derived`
    /// is what was derived for this pair when it was opened before, where
    /// the caller has it (the address of its bitmap extension, and the
    /// table of its arrays'): it is kept, and nothing is derived now.
    pub(crate) fn open(
        key: Address,
        accounts: &dyn Accounts,
        derived: Option<(Address, &Arc<Kept>)>,
    ) -> Result<Dlmm, Refusal> {
        let account = accounts.owned(&key, &PROGRAM)?;
        let state = LbPair::decode(&account.data)
            .ok_or(Refusal::Degenerate("the account is not a pair"))?;
        let extension = match derived {
            Some((extension, _)) => extension,
            None => {
                program::bitmap_extension(&key)
                    .ok_or(Refusal::Degenerate(
                        "the pair's bitmap extension has no address",
                    ))?
                    .0
            }
        };
        let kept = match derived {
            Some((_, kept)) => kept.at(array_of(state.active_id)),
            None => Arc::new(Kept::empty()),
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
        Ok(Dlmm {
            key,
            token_x: side(state.token_x_mint, state.token_x_2022),
            token_y: side(state.token_y_mint, state.token_y_2022),
            state,
            extension,
            kept,
            worked: Worked::NONE,
            before: Arrays::default(),
        })
    }

    /// **The pair at `key`, from what `accounts` hold of it**: what
    /// [`dad_venue::Venue::open`] opens, as its own type, for a caller
    /// that asks it what the contract does not.
    pub fn at(key: Address, accounts: &dyn Accounts) -> Result<Dlmm, Refusal> {
        Dlmm::open(key, accounts, None)
    }

    /// The pair as its account had it.
    pub fn state(&self) -> &LbPair {
        &self.state
    }

    /// The address of the pair's bitmap extension.
    pub fn bitmap_extension(&self) -> Address {
        self.extension
    }

    /// `true` when `input` is token X: the swap sells X for Y and the walk
    /// goes down the bins.
    fn swap_for_y(&self, input: &Address) -> Result<bool, Refusal> {
        if *input == self.token_x.mint {
            Ok(true)
        } else if *input == self.token_y.mint {
            Ok(false)
        } else {
            Err(Refusal::NotThePool)
        }
    }

    /// Which of the program's two forms the pair trades by: the first
    /// where both mints are the token program's, the second elsewhere.
    fn form(&self) -> Form {
        if self.token_x.token_program == TOKEN_PROGRAM
            && self.token_y.token_program == TOKEN_PROGRAM
        {
            Form::One
        } else {
            Form::Two
        }
    }

    /// The address of the array of index `index` and its bump, the one
    /// kept or derived now and kept for the next walk that comes to it.
    fn array_at(&self, index: i32) -> Result<(Address, u8), Refusal> {
        if let Some(kept) = self.kept.array(index) {
            return Ok(kept);
        }
        let derived = program::bin_array(&self.key, i64::from(index)).ok_or(NO_ADDRESS)?;
        self.kept.keep(index, &derived.0, derived.1);
        Ok(derived)
    }

    /// The extension as the caller holds it: `Ok(Some)` where it is the
    /// pair's, `Ok(None)` where the chain has none, the address where the
    /// caller does not hold it.
    fn extension_held<'a>(&self, held: &'a Held) -> Result<Option<Extension<'a>>, Refusal> {
        match slot(held) {
            Some(Slot::Ours(account)) => Extension::decode(&account.data)
                .filter(|extension| extension.pair == self.key)
                .map(Some)
                .ok_or(NOT_AN_EXTENSION),
            Some(Slot::Empty) => Ok(None),
            None if matches!(held, Held::NotHeld) => Err(Refusal::NotHeld(self.extension)),
            None => Err(NOT_AN_EXTENSION),
        }
    }

    /// **The next array with liquidity from `from`**, the way a swap goes,
    /// as the program finds it: the extension is read only where the
    /// search comes to it, once a walk. `Ok(None)` where no array is left,
    /// and where the search needs an extension the chain does not have,
    /// which the program refuses.
    fn next_array(
        &self,
        from: i32,
        swap_for_y: bool,
        accounts: &dyn Accounts,
        extension: &mut Option<Held>,
    ) -> Result<Option<i32>, Refusal> {
        match bitmap::next(&self.state.bitmap, None, from, swap_for_y) {
            Next::Array(index) => return Ok(Some(index)),
            Next::None => return Ok(None),
            Next::NeedsExtension => {}
        }
        let held = extension.get_or_insert_with(|| accounts.get(&self.extension));
        match self.extension_held(held)? {
            Some(view) => Ok(
                match bitmap::next(&self.state.bitmap, Some(&view), from, swap_for_y) {
                    Next::Array(index) => Some(index),
                    Next::None | Next::NeedsExtension => None,
                },
            ),
            None => Ok(None),
        }
    }

    /// The nearest array with liquidity strictly before the active array
    /// in the swap's order. A move in the trader's favour can start the
    /// swap there. Look back through the same bitmap the program uses, not
    /// one PDA back: the price can jump over arrays without liquidity.
    fn before_active(
        &self,
        walk: Walk,
        swap_for_y: bool,
        accounts: &dyn Accounts,
        extension: &mut Option<Held>,
    ) -> Option<(Address, i32)> {
        if usize::from(walk.0) <= ARRAYS_MOST {
            return None;
        }
        let from = array_of(self.state.active_id) + if swap_for_y { 1 } else { -1 };
        let index = self
            .next_array(from, !swap_for_y, accounts, extension)
            .ok()??;
        let (key, _) = self.array_at(index).ok()?;
        Some((key, index))
    }

    /// **A swap's walk, in the program's order**: the arrays with
    /// liquidity it goes to from the active bin, as many as `walk` allows
    /// and a leg names, and, where `bins`, the bins of each from the one
    /// the swap is in. `each` answers whether to go on, and whether it
    /// still wants the bins ([`Go`]). An array the caller does not hold,
    /// or the chain does not have, ends the walk before it: a leg names
    /// the ones before it.
    ///
    /// An array's address is derived the first time a walk comes to it,
    /// and kept: the walks after it derive none.
    fn walk(
        &self,
        swap_for_y: bool,
        walk: Walk,
        accounts: &dyn Accounts,
        bins: bool,
        mut each: impl FnMut(Step<'_>) -> Result<Go, Refusal>,
    ) -> Result<Ends, Refusal> {
        let most = usize::from(walk.0).min(ARRAYS_MOST);
        let mut extension = None;
        let mut id = self.state.active_id;
        let mut from = array_of(id);
        let mut bins_wanted = true;
        for named in 0..=most {
            let Some(index) = self.next_array(from, swap_for_y, accounts, &mut extension)? else {
                return Ok(Ends::Whole);
            };
            if named == most {
                return Ok(Ends::Short(None));
            }
            let (key, _) = self.array_at(index)?;
            if !bins {
                if each(Step::Array { key, from, index })? == Go::Stop {
                    return Ok(Ends::Stopped);
                }
                from = if swap_for_y { index - 1 } else { index + 1 };
                continue;
            }
            let held = accounts.get(&key);
            let account = match slot(&held) {
                Some(Slot::Ours(account)) => account,
                // A bit set for an array the chain does not have: the
                // program cannot go there.
                Some(Slot::Empty) => return Ok(Ends::Short(Some(Refusal::Absent(key)))),
                None if matches!(held, Held::NotHeld) => {
                    return Ok(Ends::Short(Some(Refusal::NotHeld(key))))
                }
                None => return Err(NOT_AN_ARRAY),
            };
            let array = BinArray::decode(&account.data)
                .filter(|array| array.pair == self.key && array.index == i64::from(index))
                .ok_or(NOT_AN_ARRAY)?;
            match each(Step::Array { key, from, index })? {
                Go::Stop => return Ok(Ends::Stopped),
                Go::Arrays => bins_wanted = false,
                Go::On => {}
            }
            id = price::enter(id, index, swap_for_y).ok_or(NOT_AN_ARRAY)?;
            // The program moves the swap no further than the pair's own
            // last bin, each way (`PairInsufficientLiquidity`); a jump to
            // an array past it is the bitmap's.
            let (low, high) = (self.state.min_bin_id, self.state.max_bin_id);
            while bins_wanted {
                let Some(bin) = array.bin(id) else { break };
                match each(Step::Bin { id, bin: &bin })? {
                    Go::Stop => return Ok(Ends::Stopped),
                    Go::Arrays => bins_wanted = false,
                    Go::On => {}
                }
                match price::advance(id, swap_for_y).filter(|next| (low..=high).contains(next)) {
                    Some(next) => id = next,
                    None => return Ok(Ends::Whole),
                }
            }
            // The rest of the array's bins, not read: where the same
            // advance leaves it, or the end it comes to first.
            if !bins_wanted && array.bin(id).is_some() {
                match price::leave(id, index, swap_for_y, low, high) {
                    Some(next) => id = next,
                    None => return Ok(Ends::Whole),
                }
            }
            from = array_of(id);
        }
        Ok(Ends::Short(None))
    }

    /// **The walks of a swap worked out** ([`Dlmm::walk`] with no swap):
    /// what each search finds from the active bin, as far as a leg names
    /// arrays, and the bins of each array the swap would cross.
    fn walk_out(
        &self,
        swap_for_y: bool,
        accounts: &dyn Accounts,
        arrays: &mut Arrays,
    ) -> Box<[Found]> {
        let mut extension = None;
        let mut id = self.state.active_id;
        let mut walk = Vec::with_capacity(ARRAYS_MOST + 1);
        for named in 0..=ARRAYS_MOST {
            let found = match self.next_array(array_of(id), swap_for_y, accounts, &mut extension) {
                Err(refusal) => Found::Unsearched(refusal),
                Ok(None) => Found::Whole,
                Ok(Some(_)) if named == ARRAYS_MOST => Found::Past,
                Ok(Some(index)) => {
                    let (found, next) = self.array_out(id, index, swap_for_y, accounts, arrays);
                    id = next;
                    found
                }
            };
            let last = found.last();
            walk.push(found);
            if last {
                break;
            }
        }
        walk.into()
    }

    /// The array of index `index` that a walk enters from bin `id`, as
    /// [`Dlmm::walk`] reads it, and the bin the walk leaves it for.
    fn array_out(
        &self,
        id: i32,
        index: i32,
        swap_for_y: bool,
        accounts: &dyn Accounts,
        arrays: &mut Arrays,
    ) -> (Found, i32) {
        let refused = |refusal| (Found::Refused(refusal), id);
        let key = match self.array_at(index) {
            Ok((key, _)) => key,
            Err(refusal) => return refused(refusal),
        };
        let held = accounts.get(&key);
        let account = match slot(&held) {
            Some(Slot::Ours(account)) => account,
            Some(Slot::Empty) => return (Found::Missing(Refusal::Absent(key)), id),
            None if matches!(held, Held::NotHeld) => {
                return (Found::Missing(Refusal::NotHeld(key)), id)
            }
            None => return refused(NOT_AN_ARRAY),
        };
        let Some(array) = BinArray::decode(&account.data)
            .filter(|array| array.pair == self.key && array.index == i64::from(index))
        else {
            return refused(NOT_AN_ARRAY);
        };
        let Some(first) = price::enter(id, index, swap_for_y) else {
            return refused(NOT_AN_ARRAY);
        };
        let bins = arrays.bins(&self.before, &account.data, &array);
        let range = self.state.min_bin_id..=self.state.max_bin_id;
        let mut last = first;
        loop {
            match price::advance(last, swap_for_y).filter(|next| range.contains(next)) {
                None => return (Found::array(bins, first, last, true), last),
                Some(next) if array_of(next) != index => {
                    return (Found::array(bins, first, last, false), next)
                }
                Some(next) => last = next,
            }
        }
    }

    /// **The walks of a swap either way, laid** ([`crate::laid`]), over
    /// what was worked out: where its fee is on the input.
    fn laid(&self, read: &Read) -> Ways {
        let state = &self.state;
        let fees =
            REGIMES.map(|regime| Fees::within(&state.fee, state.bin_step, state.active_id, regime));
        let [Some(held), Some(reduced), Some(reset)] = fees else {
            return Ways::none();
        };
        let moves = state.fee.variable_fee_control > 0;
        let mut builder = Builder::new();
        for swap_for_y in [true, false] {
            if !state.fee_on_input(swap_for_y) {
                continue;
            }
            let fees = [held, reduced, reset];
            builder.lay(swap_for_y, state.fills_orders(), &fees, moves, |layer| {
                let mut all = true;
                let ended = read.walk(swap_for_y, Walk::WIDEST, 0, |id, bin| {
                    all = layer.bin(id, bin);
                    Ok(all)
                });
                all && matches!(ended, Ok(Ended::Here))
            });
        }
        builder.done()
    }

    /// What the mint of token X (`x`) or of token Y withholds on a transfer
    /// at `epoch`, as it was worked out or as it reads
    /// ([`Dlmm::transfer_fee`]).
    fn fee_of(
        &self,
        read: Reading<'_, Read>,
        x: bool,
        epoch: u64,
    ) -> Result<Option<TransferFee>, Refusal> {
        let config = match read.worked {
            Some(worked) => worked.fees[usize::from(!x)].clone()?,
            None => {
                let side = if x { &self.token_x } else { &self.token_y };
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
            token_mint::movable_fee(&mint.data, MintOf::Pair)?,
            Some(mint),
        ))
    }

    /// **The fee a swap at `clock` starts from**, where the pair trades
    /// then: it trades by its bytes (enabled, and of a kind of opening
    /// point the program knows, on any kind of pair), and it is open where
    /// its kind opens at a point.
    fn trading(&self, clock: &Clock) -> Result<Fees, Refusal> {
        let state = &self.state;
        if !state.enabled {
            return Err(Refusal::Inactive("the pair is disabled"));
        }
        let now = match ActivationType::of(state.activation_type) {
            Some(ActivationType::Slot) => clock.slot,
            Some(ActivationType::Timestamp) => u64::try_from(clock.unix_timestamp).unwrap_or(0),
            None => {
                return Err(Refusal::Inactive(
                    "the pair opens at a point of a kind the program does not know",
                ))
            }
        };
        let opens_at = state.opens_at_a_point().then_some(now);
        if state.bin_step == 0 {
            return Err(Refusal::Degenerate("the pair has no bin step"));
        }
        if let Some(now) = opens_at {
            if now < state.activation_point {
                return Err(Refusal::Inactive("the pair is not open yet"));
            }
        }
        Fees::at(
            &state.fee,
            state.bin_step,
            state.active_id,
            clock.unix_timestamp,
        )
        .ok_or(Refusal::Degenerate("the pair's fee overflows"))
    }

    /// The swap a query or a leg asks of the pair, before any account of
    /// its walk is read.
    fn start(&self, fees: Fees, swap_for_y: bool, exact_in: bool, amount: u64) -> Start {
        Start {
            fees,
            swap_for_y,
            fee_on_input: self.state.fee_on_input(swap_for_y),
            orders: self.state.fills_orders(),
            exact_in,
            amount,
        }
    }

    /// **Walks `swap` over the pair's bins until it is done.** An error
    /// where it is not: the account that ended the walk, where one did,
    /// and otherwise that the pair has no such depth. The first `skip` bins
    /// of what was worked out are passed already.
    fn walked(
        &self,
        swap: &mut Swap,
        swap_for_y: bool,
        walk: Walk,
        read: Reading<'_, Read>,
        skip: u16,
    ) -> Result<(), Refusal> {
        if let Some(worked) = read.worked {
            let ended = worked.walk(swap_for_y, walk, skip, |id, bin| {
                swap.cross(id, bin)?;
                Ok(!swap.done())
            })?;
            return match ended {
                _ if swap.done() => Ok(()),
                Ended::Missing(missing) => Err(missing),
                Ended::Here => Err(Refusal::NoDepth),
            };
        }
        let ends = self.walk(swap_for_y, walk, read.accounts, true, |step| match step {
            Step::Array { .. } => Ok(Go::On),
            Step::Bin { id, bin } => {
                swap.cross(id, bin)?;
                Ok(if swap.done() { Go::Stop } else { Go::On })
            }
        })?;
        if swap.done() {
            return Ok(());
        }
        Err(match ends {
            Ends::Short(Some(missing)) => missing,
            _ => Refusal::NoDepth,
        })
    }

    /// The sides a swap gives and receives.
    fn sides(&self, swap_for_y: bool) -> (&Side, &Side) {
        if swap_for_y {
            (&self.token_x, &self.token_y)
        } else {
            (&self.token_y, &self.token_x)
        }
    }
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

impl Pool for Dlmm {
    fn info(&self) -> &'static Info {
        &INFO
    }

    /// **Kernel 4 on the pair's bins** ([`dad_num::bins::exact_in`]): its
    /// active bin and fee block in its account (bytes 76 and 8), the first
    /// [`JIT_BIN_ARRAYS`](dad_venue::JitBins) arrays a swap comes to, its
    /// direction, where the fee is taken and whether its bins' orders sell.
    /// Only where both mints are of the token program (no transfer fee),
    /// and only where the module's own quote is the kernel's at sixteen
    /// points up to the most the kernel serves.
    fn jit(&self, input: &Address, accounts: &dyn Accounts, clock: &Clock) -> Option<JitReads> {
        let swap_for_y = self.swap_for_y(input).ok()?;
        if self.token_x.token_program != TOKEN_PROGRAM
            || self.token_y.token_program != TOKEN_PROGRAM
        {
            return None;
        }
        let s = &self.state;
        let mut arrays: Vec<(Address, i32)> = Vec::new();
        let _ = self.walk(swap_for_y, Walk::WIDEST, accounts, false, |step| {
            if let Step::Array { key, index, .. } = step {
                arrays.push((key, index));
            }
            Ok(if arrays.len() == JIT_BIN_ARRAYS {
                Go::Stop
            } else {
                Go::Arrays
            })
        });
        if arrays.is_empty() {
            return None;
        }
        let datas: Vec<Arc<[u8]>> = arrays
            .iter()
            .map(|(key, _)| match accounts.get(key) {
                Held::Present(a) => Some(a.data),
                _ => None,
            })
            .collect::<Option<_>>()?;
        let f = &s.fee;
        let fee = dad_num::bins::FeeParameters {
            base_factor: f.base_factor,
            filter_period: f.filter_period,
            decay_period: f.decay_period,
            reduction_factor: f.reduction_factor,
            variable_fee_control: f.variable_fee_control,
            max_volatility_accumulator: f.max_volatility_accumulator,
            base_fee_power_factor: f.base_fee_power_factor,
            volatility_accumulator: f.volatility_accumulator,
            volatility_reference: f.volatility_reference,
            index_reference: f.index_reference,
            last_update_timestamp: f.last_update_timestamp,
        };
        let pair = dad_num::bins::Pair {
            active_id: s.active_id,
            swap_for_y,
            fee_on_input: s.fee_on_input(swap_for_y),
            orders: s.fills_orders(),
            fees: dad_num::bins::Fees::at(&fee, s.bin_step, s.active_id, clock.unix_timestamp)?,
        };
        let kernel = |amount: u64| {
            dad_num::bins::exact_in(
                &pair,
                datas.len(),
                |k| Some(arrays.get(k)?.1),
                |k, place| dad_num::bins::Bin::read(datas.get(k)?, place),
                amount,
                u32::from(JIT_MOST_BINS),
            )
        };
        let module = |amount: u64| {
            self.quote(&Query {
                accounts,
                clock,
                input: *input,
                amount,
                mode: Mode::ExactIn,
                walk: Walk::WIDEST,
            })
            .ok()
            .map(|q| q.amount)
        };
        let (mut ok, mut over) = (1u64, 2u64);
        while kernel(ok).is_none() {
            if ok >= 1 << 50 {
                return None;
            }
            ok *= 2;
            over = ok * 2;
        }
        while kernel(over).is_some() {
            ok = over;
            over = over.checked_mul(2)?;
        }
        while over - ok > 1 {
            let mid = ok + (over - ok) / 2;
            if kernel(mid).is_some() {
                ok = mid;
            } else {
                over = mid;
            }
        }
        for amount in (1..=16u64)
            .map(|k| ok / 16 * k)
            .chain([ok])
            .filter(|&a| a > 0)
        {
            if let Some(q) = kernel(amount) {
                if module(amount)? != q {
                    return None;
                }
            }
        }
        let read = |off: u16| JitRead {
            account: self.key,
            neg: false,
            off,
            signed: false,
        };
        Some(JitReads {
            fee_in_ppm: 0,
            fee_out_ppm: 0,
            input: Vec::new(),
            output: Vec::new(),
            cl: None,
            curve: None,
            bins: Some(JitBins {
                active: read(76),
                fees: read(8),
                arrays: arrays.into_iter().map(|(key, _)| key).collect(),
                swap_for_y,
                fee_on_input: pair.fee_on_input,
                orders: pair.orders,
                most_bins: JIT_MOST_BINS,
            }),
        })
    }

    fn key(&self) -> Address {
        self.key
    }

    /// Token X is the base and token Y the quote, as the pair orders them.
    fn pair(&self) -> Pair {
        Pair {
            base: self.token_x,
            quote: self.token_y,
        }
    }

    /// The pair at the state its account has now, with the addresses that
    /// were derived for it: the bitmap extension's, and the bin arrays'
    /// its swaps came to.
    fn reopen(&self, accounts: &dyn Accounts) -> Option<Result<Arc<dyn Pool>, Refusal>> {
        Some(
            Dlmm::open(self.key, accounts, Some((self.extension, &self.kept))).map(|mut pool| {
                if let Some(worked) = self.worked.value() {
                    pool.before = worked.arrays.clone();
                }
                Arc::new(pool) as Arc<dyn Pool>
            }),
        )
    }

    /// What each mint withholds, and the two walks of a swap with the bins
    /// of their arrays that hold something.
    fn work_out(&mut self, accounts: &dyn Accounts) {
        self.worked = Worked::out(accounts, |accounts| {
            let mut arrays = Arrays::default();
            let walks =
                [true, false].map(|swap_for_y| self.walk_out(swap_for_y, accounts, &mut arrays));
            let fees = [&self.token_x, &self.token_y]
                .map(|side| Self::transfer_fee(accounts, side).map(|(fee, _)| fee));
            let mut read = Read {
                laid: Ways::none(),
                fees,
                walks,
                arrays,
            };
            read.laid = self.laid(&read);
            read
        });
        self.before = Arrays::default();
    }

    /// The walks it worked out, 56 bytes an array; of each array its bins
    /// that hold something, 40 bytes each, and their orders, 24; and the
    /// walks laid, 64 bytes a mark, with 64 for eight of its sums.
    fn prepared_bytes(&self) -> u64 {
        self.worked.value().map_or(0, |read| read.bytes() as u64)
    }

    /// The bitmap extension's address, each mint that lives under
    /// Token-2022, and the bin arrays of the swap up to what `walk`
    /// allows, held or not, including the preceding array where a leg
    /// has room for it. The bitmaps say which they are.
    fn reads(&self, input: &Address, walk: Walk, accounts: &dyn Accounts) -> Vec<Address> {
        let mut keys = Vec::with_capacity(3 + ARRAYS_MOST + 1);
        keys.push(self.extension);
        for side in [&self.token_x, &self.token_y] {
            if side.token_program != TOKEN_PROGRAM {
                keys.push(side.mint);
            }
        }
        if let Ok(swap_for_y) = self.swap_for_y(input) {
            let _ = self.walk(swap_for_y, walk, accounts, false, |step| {
                if let Step::Array { key, .. } = step {
                    keys.push(key);
                }
                Ok(Go::On)
            });
            if let Some((key, _)) = self.before_active(walk, swap_for_y, accounts, &mut None) {
                keys.push(key);
            }
        }
        keys
    }

    fn touch(&self, base_in: bool, amount: u64) -> u64 {
        let worked = self.worked.value().map_or(0, |worked| {
            u64::from(worked.fees[0].is_ok())
                ^ u64::from(worked.fees[1].is_ok())
                ^ worked.laid.touch(base_in, amount)
        });
        worked
            ^ u64::from(self.state.bin_step)
            ^ u64::from(self.token_x.mint.as_array()[0])
            ^ u64::from(self.token_x.mint.as_array()[31])
            ^ u64::from(self.token_y.mint.as_array()[0])
            ^ u64::from(self.token_y.mint.as_array()[31])
    }

    fn quote(&self, q: &Query<'_>) -> Result<Quoted, Refusal> {
        if q.amount == 0 {
            return Err(Refusal::Degenerate("zero amount"));
        }
        let swap_for_y = self.swap_for_y(&q.input)?;
        let fees = self.trading(q.clock)?;
        let (input, output) = self.sides(swap_for_y);
        let read = self.worked.read(q.accounts);
        let fee_in = self.fee_of(read, swap_for_y, q.clock.epoch)?;
        let fee_out = self.fee_of(read, !swap_for_y, q.clock.epoch)?;
        let exact_in = q.mode == Mode::ExactIn;
        // What a mint withholds is taken on the way in, where the pair
        // prices what arrives, and on the way out, where the trader
        // receives what is left.
        let amount = if exact_in {
            price::arrives(fee_in.as_ref(), q.amount)
        } else {
            price::sent_for(fee_out.as_ref(), q.amount)
        }
        .filter(|amount| *amount != 0)
        .ok_or(Refusal::NoDepth)?;
        // A walk laid is an exact input's, of as many arrays as a leg
        // names.
        let asked = match read.worked {
            Some(worked) if exact_in && usize::from(q.walk.0) >= ARRAYS_MOST => {
                worked.laid.ask(swap_for_y, &fees, amount)?
            }
            _ => Asked::On(None),
        };
        let walked = match asked {
            Asked::Ends(walked) => walked,
            Asked::On(from) => {
                let start = self.start(fees, swap_for_y, exact_in, amount);
                let mut swap = Swap::new(&start);
                let mut skip = 0;
                if let Some(from) = &from {
                    swap.resume(from)?;
                    skip = from.passed;
                }
                self.walked(&mut swap, swap_for_y, q.walk, read, skip)?;
                swap.finish()?
            }
        };
        // The program refuses a swap that pins its input and buys nothing.
        if exact_in && walked.amount == 0 {
            return Err(Refusal::NoDepth);
        }
        let amount = if exact_in {
            price::arrives(fee_out.as_ref(), walked.amount)
        } else {
            price::sent_for(fee_in.as_ref(), walked.amount)
        }
        .ok_or(Refusal::NoDepth)?;
        Ok(Quoted {
            amount,
            fee_amount: walked.fee,
            fee_mint: if self.state.fee_on_input(swap_for_y) {
                input.mint
            } else {
                output.mint
            },
            walk_steps: Some(u16::try_from(walked.turns).unwrap_or(u16::MAX)),
        })
    }

    /// **What an amount is worth at the pair's price before a swap moves
    /// it**, the venue's fee taken ([`price::at_spot`]).
    ///
    /// The price is the one of the first bin a swap that way trades in,
    /// at the rate it trades there: the active bin where it sells that
    /// way, and otherwise the next one that does, across the arrays a walk
    /// has. What a mint withholds on a transfer is taken exactly at the
    /// amount each side moves. The refusals are a quote's for what the
    /// pair is; the amount is never why there is none, but for zero. No
    /// bin with something to sell that way in the arrays a walk has is
    /// [`Refusal::NoDepth`].
    fn at_spot(&self, q: &Query<'_>) -> Result<u64, Refusal> {
        if q.amount == 0 {
            return Err(Refusal::Degenerate("zero amount"));
        }
        let swap_for_y = self.swap_for_y(&q.input)?;
        let fees = self.trading(q.clock)?;
        let read = self.worked.read(q.accounts);
        let fee_in = self.fee_of(read, swap_for_y, q.clock.epoch)?;
        let fee_out = self.fee_of(read, !swap_for_y, q.clock.epoch)?;
        // A mint that leaves nothing of the largest transfer there is
        // leaves nothing of any: nothing trades across it.
        for fee in [&fee_in, &fee_out] {
            if price::arrives(fee.as_ref(), u64::MAX) == Some(0) {
                return Err(Refusal::NoDepth);
            }
        }
        // Laid over all the arrays a leg names: a walk of fewer may not come
        // to that bin.
        let laid = match read.worked {
            Some(worked) if usize::from(q.walk.0) >= ARRAYS_MOST => worked.laid.next(swap_for_y),
            _ => None,
        };
        let laid = laid.and_then(|(price, id)| Some((price, fees.rate(id)?)));
        let (price, rate) = match laid {
            Some(next) => next,
            None => {
                let mut swap = Swap::spot(&self.start(fees, swap_for_y, true, 1));
                self.walked(&mut swap, swap_for_y, q.walk, read, 0)?;
                swap.found().ok_or(Refusal::NoDepth)?
            }
        };
        price::at_spot(
            q.amount,
            price,
            rate,
            swap_for_y,
            q.mode == Mode::ExactIn,
            fee_in.as_ref(),
            fee_out.as_ref(),
        )
        .ok_or(Refusal::NoDepth)
    }

    fn leg(&self, req: &LegReq, accounts: &dyn Accounts, clock: &Clock) -> Result<Leg, Decline> {
        let (swap_for_y, input, output) =
            if req.input == self.token_x.mint && req.output == self.token_y.mint {
                (true, &self.token_x, &self.token_y)
            } else if req.input == self.token_y.mint && req.output == self.token_x.mint {
                (false, &self.token_y, &self.token_x)
            } else {
                return Err(Decline::Layout("the mints are not the pair's"));
            };
        // The descriptor rules nothing out: the program pins the output on
        // both sides and pays any token account.

        // A swap with no quote for what the pair is has no leg.
        let fees = self.trading(clock)?;
        let (_, mint_in) = Self::transfer_fee(accounts, input)?;
        let (_, mint_out) = Self::transfer_fee(accounts, output)?;

        // The arrays the leg names: the ones the caller holds, in the
        // swap's order. On the way the bins the quote's turns crossed are
        // counted, for what the swap is declared at.
        let start = self.start(fees, swap_for_y, true, 1);
        let mut keys = [Address::default(); ARRAYS_MOST + 1];
        let mut count = 0;
        let wanted = req.walk_steps.unwrap_or(0);
        let (mut turns, mut with_orders, mut passed, mut entered) = (0u32, 0u32, 0u32, 0u32);
        let mut rewarded_entered = 0u32;
        let (mut started_far, mut searched_far, mut groups_read) = (false, 0u32, 0u32);
        let ends = self.walk(swap_for_y, req.walk, accounts, true, |step| {
            match step {
                Step::Array { key, from, index } => {
                    keys[count] = key;
                    count += 1;
                    if u32::from(wanted) > turns {
                        // The program reads the extension for an array it
                        // starts in there, and on a search that crosses it.
                        if entered == 0 && !bitmap::in_pair(index) {
                            started_far = true;
                        }
                        if entered > 0 || from != index {
                            let groups = bitmap::groups_read(from, index);
                            if groups > 0 {
                                searched_far += 1;
                                groups_read += groups;
                            }
                        }
                        entered += 1;
                        // Entered while the swap still pays rewards.
                        if entered > 1 && turns < compute::REWARD_SPLIT {
                            rewarded_entered += 1;
                        }
                    }
                }
                Step::Bin { bin, .. } => {
                    if u32::from(wanted) > turns {
                        let layers = Layers::of(bin, start.swap_for_y, start.orders);
                        if layers.most() > 0 {
                            turns += 1;
                            // The orders sell this way: the program takes
                            // them in their own layers.
                            if layers.sell[1..].iter().any(|layer| *layer > 0) {
                                with_orders += 1;
                            }
                        } else {
                            passed += 1;
                        }
                    }
                }
            }
            // Past the quote's turns the bins count for nothing: only the
            // arrays are named.
            Ok(if u32::from(wanted) > turns {
                Go::On
            } else {
                Go::Arrays
            })
        })?;
        if count == 0 {
            return Err(match ends {
                Ends::Short(Some(missing)) => Decline::from(missing),
                Ends::Short(None) => Decline::Layout("the request lets the leg name no bin array"),
                Ends::Whole | Ends::Stopped => {
                    Decline::Layout("no bin array with liquidity in the swap's direction")
                }
            });
        }
        // The extension is named where the chain has the pair's.
        let held = accounts.get(&self.extension);
        let extension = match self.extension_held(&held) {
            Ok(Some(_)) => Some(self.extension),
            _ => None,
        };
        // Prepend at most one array, without spending any of the quote's
        // forward walk. Not holding it must not prevent a swap at the
        // quoted state. It is declared at its own part, not at NAMED.
        let cover = self.before_active(req.walk, swap_for_y, accounts, &mut Some(held));
        let forward = count;
        if let Some((key, _)) = cover.filter(|(key, index)| {
            matches!(slot(&accounts.get(key)), Some(Slot::Ours(account))
                if BinArray::decode(&account.data).is_some_and(|array|
                    array.pair == self.key && array.index == i64::from(*index)))
        }) {
            keys.copy_within(0..count, 1);
            keys[0] = key;
            count += 1;
        }

        let no_address = Decline::Layout("an address of the swap cannot be derived");
        let source =
            pda::ata(&req.trader, &input.token_program, &input.mint).ok_or(no_address.clone())?;
        let destination =
            pda::ata(&req.recipient, &output.token_program, &output.mint).ok_or(no_address)?;
        // The limit is the request's in both modes.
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
        let named = trade::Accounts {
            trader: req.trader,
            pair: self.key,
            extension,
            reserve_x: self.state.reserve_x,
            reserve_y: self.state.reserve_y,
            user_in: source,
            user_out: destination,
            mint_x: self.token_x.mint,
            mint_y: self.token_y.mint,
            oracle: self.state.oracle,
            token_program_x: self.token_x.token_program,
            token_program_y: self.token_y.token_program,
            arrays: &keys[..count],
        };
        let swap = trade::swap(&named, amounts, form);
        let token_account = |address: Address, owner: Address, side: &Side| TokenAccount {
            address,
            owner,
            mint: side.mint,
            token_program: side.token_program,
        };
        let compute_units = match req.walk_steps {
            Some(_) => compute::units(&Burn {
                form,
                exact_in: req.mode == Mode::ExactIn,
                arrays: forward as u32,
                preceding: count > forward,
                extension: extension.is_some(),
                entered,
                passed,
                turns: u32::from(wanted),
                turns_with_orders: with_orders,
                mint_in: mint_at(mint_in.as_ref())?,
                mint_out: mint_at(mint_out.as_ref())?,
                memo: output.token_program != TOKEN_PROGRAM
                    && match accounts.get(&destination) {
                        Held::Present(account) => {
                            accounts::requires_memo(&account.data).unwrap_or(true)
                        }
                        Held::Absent => false,
                        Held::NotHeld => true,
                    },
                rewards: self.state.rewards_paid(),
                rewarded_entered,
                started_far,
                searched_far,
                groups_read,
            }),
            None => compute::UNITS_MOST,
        };
        Ok(Leg {
            swap,
            // A pinned output goes verbatim: its second amount is the output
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
