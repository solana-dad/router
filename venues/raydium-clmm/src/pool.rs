//! **A pool, opened**: what its account said when it was written, ready to
//! be quoted and built on.

use std::sync::Arc;

use dad_num::cl::{MAX_TICK, MIN_TICK};
use dad_num::laid::{Asked, Prices, Resumed};
use dad_token::address::{is_token_program, TOKEN_PROGRAM};
use dad_token::fee::{TransferFee, TransferFeeConfig};
use dad_token::{compute, mint as token_mint, pda};
use dad_venue::{
    Account, Accounts, Address, Clock, Decline, Held, Info, JitCl, JitRead, JitReads, Leg, LegReq,
    Mode, Pair, Pool, Query, Quoted, Reading, Refusal, Side, TokenAccount, Walk, Worked,
};

use crate::accounts::{
    AmmConfig, ArrayScan, BitmapExtension, Extension, PoolState, Reward, Scanned, Tick, TickArray,
    TICKS_PER_ARRAY,
};
use crate::kept::Kept;
use crate::laid::{self, Ways};
use crate::prepared::{Arrays, Prepared, ORDERS_PAST_A_U64};
use crate::price::{sqrt_of, Regime, Start, Swap, Walked as Traded, REGIMES};
use crate::program;
use crate::trade::{self, Amounts};
use crate::worked::{Found, Read, Way};
use crate::{Concentrated, DynamicArrays, MoreUnits};

mod spot;

/// The most tick arrays a leg names, and so the most a quote walks.
pub const ARRAYS_MOST: usize = 20;

/// What each of a pool's mints withholds on a transfer, token 0's then
/// token 1's: `None` for a mint that withholds nothing.
pub(crate) type Fees = [Option<TransferFeeConfig>; 2];

/// **What arrives of `amount` sent**: what the mint's fee leaves of it,
/// rounded as the token program rounds. `None` where the program has no
/// answer.
pub(crate) fn arrives(fee: Option<&TransferFee>, amount: u64) -> Option<u64> {
    match fee {
        Some(fee) => amount.checked_sub(fee.fee(amount)?),
        None => Some(amount),
    }
}

/// **What the program sends for `amount` to arrive**: `amount` and the fee
/// the token program would withhold of the least amount that leaves it,
/// which at a fee of the whole is the fee's maximum (the program's
/// `get_transfer_inverse_fee`). `None` where the program refuses: a sum
/// past a u64, or an amount whose own fee is not that fee.
pub(crate) fn sent_for(fee: Option<&TransferFee>, amount: u64) -> Option<u64> {
    let Some(fee) = fee else {
        return Some(amount);
    };
    if amount == 0 {
        return Some(0);
    }
    let withheld = if fee.transfer_fee_basis_points == 10_000 {
        fee.maximum_fee
    } else {
        fee.fee(fee.pre_fee_amount(amount)?)?
    };
    let sent = amount.checked_add(withheld)?;
    (fee.fee(sent)? == withheld).then_some(sent)
}

/// The most arrays a walk laid comes to: those a leg names that has others
/// beside it.
const ARRAYS_LAID: usize = 12;

/// **What a swap is declared at besides its transfers and the program's
/// looks through its mints**: a fixed part; so much a turn of its loop,
/// more on a pool with a dynamic fee; so much for each array its walk
/// comes to past the price's, and for what finding it reads of the
/// bitmaps ([`STEP_COMPUTE_UNITS`]); so much for each tick of limit
/// orders it fills ([`ORDERS_COMPUTE_UNITS`]); the pool's rewards
/// ([`REWARD_COMPUTE_UNITS`]); and the wallets' two token accounts at
/// the costliest state their owner can leave them in ([`WALLETS_READ`]).
///
/// What a turn burns moves with what it meets. On the dense pool's walks
/// of 22 to 138 turns some 9,100 units a turn, and more on the first
/// turns of a walk: 10,600 a turn. A pool with a dynamic fee computes
/// its fee again as the walk crosses its ticks: a walk of eleven turns
/// burnt up to 12,227 units a turn more than one of a turn, on the
/// recorded pool, in the program's own answers (`tests/recorded.rs`):
/// 12,300 a turn on such a pool.
///
/// The fixed part was set by a search at the numbers a pool can hold.
/// Each recorded pool, its liquidity as it is and raised by 2^56 to
/// 2^127 (the ticks' own moves as they are), a ladder of inputs up to
/// 2^62 each way; and written over each recorded pool, its price and its
/// arrays moved along the scale of ticks: walks of three arrays one
/// after the other (a tick ahead of the price; then a tick of orders, a
/// tick on which a position of half the pool's liquidity ends, or two
/// ticks of a unit; then a tick) at some 130 places of the scale; walks
/// across one to eight arrays, a tick each (of orders, of a sixteenth of
/// the liquidity ending, or both) at some 35; and walks across the bitmap
/// extension both ways; at liquidities from 10^9 to 2^127; at the largest
/// input each takes and parts of it, with the input pinned and with the
/// output pinned. The fixed part is the most a swap of the search burnt
/// besides all else its leg declares, past its turns, and a hundred
/// units: 47,084, a swap of one turn within the price's array on the
/// dense pool, its liquidity raised by 2^120 (44,580 at the pool's own).
/// A swap whose last turn ends short of its tick computes the price it
/// ends at, which at the ends of the scale and at large liquidities
/// burns some thousands of units more than a turn that reaches its tick:
/// the fixed part pays it. It is the highest measured, not the highest
/// there is.
///
/// A walk of many turns is declared at what the line makes of them, also
/// past what a transaction has. A leg whose request does not say how
/// many turns its quote walked is declared at the most a transaction
/// has.
///
/// What a leg declares for its mints and for the pool's rewards is read
/// when the pool is opened, and they can change after: a mint's issuer
/// can make its fee name a rate (the module quotes it while what it
/// takes is nothing), a mint's metadata can grow, and a reward can be
/// set up. Until the pool is opened again a leg is then under by what
/// the change adds: 1,088 units a mint whose fee comes to name a rate
/// (386 for its transfer, 702 for the program's look), 54 more for each
/// other entry the mint obliges its accounts to carry, and 702 more for
/// the output of a swap that pins it, which the program looks through
/// twice; a unit for every 250 bytes a mint grows. A reward is set up in
/// the pool's own account, which a caller follows. [`Pool::reads`] names
/// both mints, so that a caller that opens the pool again when an account
/// of the list is written keeps the leg to its mints; between the write
/// and that, the margin `dad-tx` adds to a transaction pays it, as it
/// pays for a copy of the chain that is behind.
const COMPUTE_UNITS_FIXED: u32 = 47_184;
const COMPUTE_UNITS_A_TURN: u32 = 10_600;
const COMPUTE_UNITS_A_TURN_DYNAMIC_FEE: u32 = 12_300;
const COMPUTE_UNITS_MOST: u32 = 1_400_000;

/// **What a swap burns for the pool's rewards.** At every swap the program
/// brings each of the pool's three rewards up to the clock: for one that
/// is initialized and not brought up to its end yet it computes what the
/// reward emitted since its last update over the pool's liquidity, a
/// division of 256 bits, and adds it up ([`Reward::may_be_brought_up`]).
/// Measured with one and three such rewards written on the dense pool and
/// on the pool under Token-2022, each way: emitting 2^64 to 2^127 over
/// 2^64 a second (one bit, and all ones), brought up from a second to
/// 2^31 seconds, what it emits counting in 64 bits, at liquidities of
/// 2^30 to 2^128 − 1 (one bit and a few, and all ones), and at drawn
/// ones: up to 3,316 units a reward besides its turns, at a liquidity of
/// 2^64 + 12,345, 2^103 − 1 a second over a year. Where the liquidity
/// takes more than 64 bits the division is by two words, and costs the
/// most; under 2^64 a reward burnt up to 2,756. One that emits nothing
/// burns 843, one not open yet or ended next to none. Declared at the
/// most and a hundred units: 3,416 for each such reward. And the program
/// carries the growth of each initialized reward over every tick a swap
/// crosses: 3 units a turn for each, ended or not, measured on the dense
/// pool's walks of 1 to 48 turns, to the unit.
const REWARD_COMPUTE_UNITS: u32 = 3_416;
const REWARD_A_TURN_COMPUTE_UNITS: u32 = 3;

/// **What a walk burns to come to another array.** A turn that leaves
/// its array searches the bitmaps for the next initialized one and loads
/// it, and burns more than a turn within an array. The number is the
/// least that holds every walk of the search that set the fixed part
/// across arrays, past its turns, the fixed part and its reads: 2,312 an
/// array, set by a walk across eight arrays on whose ticks a sixteenth of
/// the liquidity ends, downward from array 511 on the dense pool at a
/// liquidity of 2^65 + 12,345, which comes 104 units under its number.
///
/// **What finding it reads of the bitmaps.** Past the pool's own bitmap
/// (arrays −512 to 511) the program looks for the next initialized array
/// in the extension's, a word of 512 arrays at a time, from the array a
/// step leaves: on the side it starts on toward the pool's own bitmap,
/// then through that bitmap, then outward on the other side as far as
/// the next array. Each bitmap a step reads past its first burns more: a
/// word read toward the middle, or the pool's own bitmap read after such
/// words, up to 1,610 units (the most a walk of three turns burnt over
/// the same walk from one array nearer, on both pools of a spacing of
/// one, both ways, at liquidities of 10^9, 2^64 and 2^66); a word read
/// outward up to 940, the most the last words, and the arrays it passes
/// up to 0.82 units each, measured at the edge of the dense pool's bitmap
/// and of the pool under Token-2022, both ways, the next array at the
/// first and the last of each of the fourteen words. Within the pool's
/// own bitmap a step burns the same however far. A leg declares 1,610 a
/// bitmap read toward the middle past the step's first, 940 a word read
/// outward past it (every one where the step first read the pool's own
/// bitmap or the other side's words), and a unit for each array of the
/// extension it passes outward.
const STEP_COMPUTE_UNITS: u32 = 2_312;
const SCAN_WORD_COMPUTE_UNITS: u32 = 940;
const SCAN_INWARD_COMPUTE_UNITS: u32 = 1_610;
const SCAN_ARRAY_COMPUTE_UNITS: u32 = 1;

/// The arrays of the extension's bitmap that one word of it holds.
const ARRAYS_A_WORD: i32 = 512;
/// The first array past the pool's own bitmap, each way.
const FIRST_UP: i32 = 512;
const FIRST_DOWN: i32 = -513;

/// **What one step of a walk reads past the first bitmap it reads**
/// ([`scan_of`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
struct Step {
    /// The words read toward the pool's own bitmap, and that bitmap where
    /// the step reaches it from the extension.
    inward: u32,
    /// The words read outward.
    outward: u32,
    /// The arrays of the extension passed outward.
    passed: u32,
}

/// **What a step of a walk from array `from` to array `to` reads**, past
/// the first bitmap every step reads ([`SCAN_WORD_COMPUTE_UNITS`]).
fn scan_of(from: i32, to: i32) -> Step {
    // A step down is the step up between the arrays mirrored about the
    // middle of the pool's own bitmap: −513 and below are read as 512 and
    // above, word for word.
    let (from, to) = if to > from {
        (from, to)
    } else {
        (-from - 1, -to - 1)
    };
    // The word of an array of the extension, counted from the pool's own
    // bitmap outward, each way.
    let word_up = |index: i32| (index - FIRST_UP) / ARRAYS_A_WORD;
    let word_down = |index: i32| (FIRST_DOWN - index) / ARRAYS_A_WORD;
    // The first array the step's search looks at.
    let next = from + 1;
    // On the side it starts on, toward the pool's own bitmap: the words,
    // up to the next array or to that bitmap.
    let inward = if next <= FIRST_DOWN {
        word_down(next) - word_down(to.min(FIRST_DOWN)) + 1
    } else {
        0
    };
    // The pool's own bitmap.
    let own = i32::from(next < FIRST_UP && to > FIRST_DOWN);
    // On the far side, outward: the words, and the arrays.
    let (outward, passed) = if to >= FIRST_UP {
        let first = next.max(FIRST_UP);
        (word_up(to) - word_up(first) + 1, to - first)
    } else {
        (0, 0)
    };
    // The first bitmap the step reads is every step's.
    let (inward, outward) = if inward > 0 {
        (inward - 1 + own, outward)
    } else if own > 0 {
        (0, outward)
    } else {
        (0, outward - 1)
    };
    Step {
        inward: inward as u32,
        outward: outward as u32,
        passed: passed as u32,
    }
}

/// **What the program's own look through a mint under Token-2022
/// burns**: it looks for a transfer fee among the extensions of each
/// mint of the pool under that program, once for the input and for the
/// output of a swap that pins its input, and twice for the output of one
/// that pins its output, whose fee it computes both ways. A look burns
/// 267 units at the most for a mint with no extension, and for one with
/// bytes for extensions 444, and 54 for each extension it goes past
/// ([`dad_token::compute::fee_look`]); where bytes follow the last it
/// stops on them, 37 units at the most (25 where they are fewer than
/// four). Where the mint carries a fee the program computes it: one
/// neither schedule of which takes anything 197 units, and 233 the other
/// way; one that names a rate 423 and 935. Each look is declared at the
/// most of these, and the second look of an output at the first: it
/// burns some 80 to 180 units less. The module quotes no mint whose fee
/// takes anything. Under SPL Token the program reads no mint.
const MINT_2022_LOOK_COMPUTE_UNITS: u32 = 267;
const EXTENDED_LOOK_COMPUTE_UNITS: u32 = 444;
const LOOK_COMPUTE_UNITS: u32 = 54;
const LOOK_PAST_THE_LAST_COMPUTE_UNITS: u32 = 37;
const FEE_COMPUTE_UNITS: u32 = 233;
const FEE_RATE_COMPUTE_UNITS: u32 = 935;

/// **What a swap declares for a token**: a swap makes two transfers, the
/// input from the trader's account to the pool's vault and the output
/// from the other vault to the recipient's, one of each mint. Each is
/// declared at what its token program burns for the mint
/// ([`dad_token::compute::transfer_units`]) and what the runtime charges
/// the program for handing it the mint
/// ([`dad_token::compute::handed_units`]): under SPL Token 105 units, 112
/// for wrapped SOL; under Token-2022 2,031 for a mint with no extension,
/// and more by the extensions it carries. The pool's vaults are the
/// program's own: under Token-2022 a transfer burns 108 units under its
/// token program's number on the recorded mint, and 120 on a mint of no
/// extension.
fn transfer_of(side: &Side, mint: &Account) -> Result<u32, Refusal> {
    Ok(
        compute::transfer_units(&side.mint, &mint.data, &side.token_program)?
            .saturating_add(compute::handed_units(mint.data.len())),
    )
}

/// What one look of the program through the mint of `side` is declared
/// at ([`MINT_2022_LOOK_COMPUTE_UNITS`]).
fn look_through(side: &Side, mint: &Account) -> Result<u32, Refusal> {
    let look = compute::fee_look(&mint.data, &side.token_program)?;
    if side.token_program == TOKEN_PROGRAM {
        return Ok(0);
    }
    if mint.data.len() <= token_mint::MINT_LEN {
        return Ok(MINT_2022_LOOK_COMPUTE_UNITS);
    }
    let mut units =
        EXTENDED_LOOK_COMPUTE_UNITS.saturating_add(LOOK_COMPUTE_UNITS.saturating_mul(look.entries));
    if look.past_the_last {
        units = units.saturating_add(LOOK_PAST_THE_LAST_COMPUTE_UNITS);
    }
    if look.found {
        if let Some(fee) = token_mint::transfer_fee_config(&mint.data)? {
            let names_a_rate = fee.older.transfer_fee_basis_points != 0
                || fee.newer.transfer_fee_basis_points != 0;
            units = units.saturating_add(if names_a_rate {
                FEE_RATE_COMPUTE_UNITS
            } else {
                FEE_COMPUTE_UNITS
            });
        }
    }
    Ok(units)
}

/// Whether the mint of `side` withholds a fee of its transfers, now or at
/// the epoch its next schedule starts.
fn withholds(side: &Side, mint: &Account) -> Result<bool, Refusal> {
    if side.token_program == TOKEN_PROGRAM {
        return Ok(false);
    }
    Ok(
        token_mint::transfer_fee_config(&mint.data)?.is_some_and(|fee| {
            fee.older.transfer_fee_basis_points != 0 || fee.newer.transfer_fee_basis_points != 0
        }),
    )
}

/// **What filling a tick's limit orders burns.** A turn that comes to a
/// tick with orders fills them before it crosses the tick's liquidity,
/// and burns more than a turn that crosses liquidity alone. Measured on
/// the walks across one to eight arrays of the search, against the same
/// walks across ticks on which a sixteenth of the liquidity ends: up to
/// 9,637 units a tick, the most eight ticks of orders burnt more, upward
/// from array 512 on the pool under Token-2022 at a liquidity of 2^64 +
/// 12,345.
const ORDERS_COMPUTE_UNITS: u32 = 9_637;

/// **What a leg counts of its walk** ([`Clmm::walked`]), array by array
/// as it names them: of the initialized ticks ahead of the pool's price,
/// in the swap's order, as many as its quote walked turns (a turn ends
/// at a tick or short of it, so a walk comes to no more ticks than its
/// turns); a step to each array other than the price's that holds one of
/// them, and what the step reads of the bitmaps ([`scan_of`]); and those
/// of them that hold limit orders.
struct Walked {
    zero_for_one: bool,
    tick_current: i32,
    span: i32,
    /// The array the walk is at.
    from: i32,
    ticks_left: u32,
    steps: u32,
    read: Step,
    orders: u32,
    /// The program's dynamic tick arrays, where it has them, and the
    /// turns that read one.
    dynamic: Option<DynamicArrays>,
    dynamic_ticks: u32,
    /// What the program's build burns more.
    more: MoreUnits,
}

impl Walked {
    /// The next array named, which starts at tick `start`, its bytes as
    /// the caller holds them.
    fn over(&mut self, start: i32, data: &[u8]) {
        if self.span == 0 {
            return;
        }
        let Some(array) = TickArray::decode_as(data, self.dynamic.map(|d| d.discriminator)) else {
            return;
        };
        let index = start.div_euclid(self.span);
        for position in 0..TICKS_PER_ARRAY as usize {
            if self.ticks_left == 0 {
                return;
            }
            let i = if self.zero_for_one {
                TICKS_PER_ARRAY as usize - 1 - position
            } else {
                position
            };
            let Some(tick) = array.tick(i) else {
                return;
            };
            if !tick.is_initialized()
                || (self.zero_for_one && tick.tick > self.tick_current)
                || (!self.zero_for_one && tick.tick <= self.tick_current)
            {
                continue;
            }
            self.ticks_left -= 1;
            if array.is_dynamic() {
                self.dynamic_ticks = self.dynamic_ticks.saturating_add(1);
            }
            if index != self.from {
                let step = scan_of(self.from, index);
                self.steps = self.steps.saturating_add(1);
                self.read.inward = self.read.inward.saturating_add(step.inward);
                self.read.outward = self.read.outward.saturating_add(step.outward);
                self.read.passed = self.read.passed.saturating_add(step.passed);
                self.from = index;
            }
            if tick.unfilled_orders != Some(0) {
                self.orders = self.orders.saturating_add(1);
            }
        }
    }

    /// The units it is declared at: each step, each bitmap read past the
    /// first of its step, each array of the extension passed outward, each
    /// tick of orders, and each turn in a dynamic array.
    fn units(&self) -> u32 {
        let dynamic = self.dynamic.map_or(0, |d| d.turn_units);
        STEP_COMPUTE_UNITS
            .saturating_add(self.more.array)
            .saturating_mul(self.steps)
            .saturating_add(SCAN_INWARD_COMPUTE_UNITS.saturating_mul(self.read.inward))
            .saturating_add(SCAN_WORD_COMPUTE_UNITS.saturating_mul(self.read.outward))
            .saturating_add(SCAN_ARRAY_COMPUTE_UNITS.saturating_mul(self.read.passed))
            .saturating_add(ORDERS_COMPUTE_UNITS.saturating_mul(self.orders))
            .saturating_add(dynamic.saturating_mul(self.dynamic_ticks))
    }
}

/// A pool, opened.
#[derive(Debug, Clone)]
pub struct Clmm {
    /// The module it is a pool of: its program, and what the program's
    /// build reads differently.
    module: Concentrated,
    key: Address,
    state: PoolState,
    token_0: Side,
    token_1: Side,
    /// The pool's bitmap extension: an address, whether an account is
    /// there or not.
    extension: Address,
    /// The addresses of the tick arrays around the price, as walks come
    /// to them. Shared by every state of the pool that is opened from the
    /// one before ([`Pool::reopen`]).
    kept: Arc<Kept>,
    /// The tick arrays its walks come to first, worked out from the
    /// accounts it was opened on ([`crate::prepared`]).
    prepared: Arrays,
    /// What its quotes read, where the caller's accounts stand.
    worked: Worked<Read>,
    /// What a swap declares for each token: its transfer, and one look of
    /// the program through its mint, from the mints as they were when the
    /// pool was opened.
    transfer_0: u32,
    transfer_1: u32,
    look_0: u32,
    look_1: u32,
    /// The pool's rewards a swap may bring up to the clock, and those
    /// initialized, from its account as it was when it was opened.
    rewards_open: u8,
    rewards_initialized: u8,
    /// What a transfer of each token from a wallet's account, the
    /// delegate cleared, and to one burns more at the account's
    /// costliest, from the mints as they were when the pool was opened
    /// ([`own_of`]).
    own_0: (u32, u32),
    own_1: (u32, u32),
    /// Whether a schedule of each token's mint names a transfer fee, from
    /// the mints as they were when the pool was opened ([`withholds`]).
    withholds_0: bool,
    withholds_1: bool,
}

/// The wallets' token accounts a swap reads and moves tokens from and to:
/// the trader's of the input and the recipient's of the output. Each is
/// declared at the costliest state its owner can leave it in, on the one
/// transfer from it, the delegate it clears, and the one to the other
/// ([`own_of`]), and what the program reads more of it
/// ([`dad_token::compute::OWN_READ_UNITS`]). Measured with both accounts
/// at their costliest: on the recorded pools up to 389 units a leg, of
/// it 55 at the most the program's own reading of the two
/// (`conformance/tests/compute.rs`); on the swap that set the fixed part
/// with USDC moved to Token-2022, the recipient's account of it, 331,
/// which left that leg 111 units past its burn before they were counted.
const WALLETS_READ: u32 = 2;

/// **What a transfer of `side` from a wallet's account, and to one, burns
/// more at the account's costliest** ([`dad_token::compute::own_units`]):
/// from it, with the call that clears the delegate the trader approved
/// for exactly what the swap takes ([`dad_token::compute::cleared_units`]).
fn own_of(side: &Side, mint: &Account) -> Result<(u32, u32), Refusal> {
    Ok((
        compute::own_units(&mint.data, &side.token_program, true)?
            .saturating_add(compute::cleared_units(&side.token_program)),
        compute::own_units(&mint.data, &side.token_program, false)?,
    ))
}

/// A tick array of a walk: where it is, its index and its first tick,
/// and what the caller holds of it.
#[derive(Debug, Clone)]
pub(crate) struct ArrayOf {
    key: Address,
    index: i32,
    start_tick: i32,
    held: Held,
}

/// Why a walk can go no further than the arrays it has.
enum Stop {
    /// The bitmaps name no more arrays, or the leg names no more.
    End,
    /// An account the walk would read next, and the caller's answer for it.
    Missing(Refusal),
}

impl Clmm {
    /// **The pool at `key`, from what `accounts` hold of it.** `derived`
    /// is what was derived for this pool when it was opened before, where
    /// the caller has it (the bitmap extension's address, and the window
    /// of its arrays'): it is kept, and nothing is derived now. With it
    /// come the arrays worked out then: each one whose account `accounts`
    /// still hold is kept, and the others its walks come to first are
    /// worked out now ([`Clmm::prepare`]).
    pub(crate) fn open(
        module: Concentrated,
        key: Address,
        accounts: &dyn Accounts,
        derived: Option<(Address, &Arc<Kept>, &Arrays)>,
    ) -> Result<Clmm, Refusal> {
        let account = accounts.owned(&key, &module.program())?;
        let state = module
            .pool_state(&account.data)
            .ok_or(Refusal::Degenerate("the account is not a pool"))?;
        // Each mint, a token program's: what a swap declares for it is
        // read off its bytes.
        let mint_of = |mint: &Address| {
            let held = accounts.account(mint)?;
            if is_token_program(&held.owner) {
                Ok(held)
            } else {
                Err(Refusal::Degenerate("the mint is not a token program's"))
            }
        };
        let mint_0 = mint_of(&state.token_mint_0)?;
        let mint_1 = mint_of(&state.token_mint_1)?;
        let extension = match derived {
            Some((extension, ..)) => extension,
            None => program::bitmap_extension_of(&module.program(), &key)
                .ok_or(Refusal::Degenerate("the pool has no bitmap extension"))?,
        };
        // The array the price is in: the window of kept addresses is laid
        // around it. A pool without a tick spacing has no arrays.
        let span = state.array_span();
        let centre = if span == 0 {
            0
        } else {
            state.tick_current.div_euclid(span)
        };
        let kept = match derived {
            Some((_, kept, _)) => kept.at(centre, span),
            None => Arc::new(Kept::around(centre, span)),
        };
        let side = |mint: Address, token_program: Address| Side {
            mint,
            token_program,
            native: false,
        };
        let token_0 = side(state.token_mint_0, mint_0.owner);
        let token_1 = side(state.token_mint_1, mint_1.owner);
        let rewards = PoolState::rewards(&account.data)
            .ok_or(Refusal::Degenerate("the account is not a pool"))?;
        let count = |which: fn(&Reward) -> bool| rewards.iter().filter(|r| which(r)).count() as u8;
        let mut pool = Clmm {
            module,
            rewards_open: count(Reward::may_be_brought_up),
            rewards_initialized: count(Reward::is_initialized),
            key,
            transfer_0: transfer_of(&token_0, &mint_0)?,
            transfer_1: transfer_of(&token_1, &mint_1)?,
            look_0: look_through(&token_0, &mint_0)?,
            look_1: look_through(&token_1, &mint_1)?,
            own_0: own_of(&token_0, &mint_0)?,
            own_1: own_of(&token_1, &mint_1)?,
            withholds_0: withholds(&token_0, &mint_0)?,
            withholds_1: withholds(&token_1, &mint_1)?,
            token_0,
            token_1,
            state,
            extension,
            kept,
            prepared: Arrays::default(),
            worked: Worked::NONE,
        };
        pool.prepared = pool.prepare(accounts, derived.map(|(.., before)| before));
        Ok(pool)
    }

    /// **The arrays the walks of either way come to first, worked out**
    /// ([`Prepared`]): from the price's, those the bitmaps name in the
    /// swap's order, as many as a leg names ([`ARRAYS_MOST`]), while the
    /// address of each is kept and `accounts` hold it as the program's.
    /// One `before` worked out of the same account is kept as it is.
    ///
    /// Nothing is derived and nothing is refused here: where a walk would
    /// stop or be refused, nothing further is worked out, and a quote
    /// reads what it reads without.
    fn prepare(&self, accounts: &dyn Accounts, before: Option<&Arrays>) -> Arrays {
        let span = self.state.array_span();
        if span == 0
            || !(MIN_TICK..=MAX_TICK).contains(&self.state.tick_current)
            || !self.kept.holds_any()
        {
            return Arrays::default();
        }
        let held = accounts.get(&self.extension);
        let Ok(extension) = self.held_extension(&held) else {
            return Arrays::default();
        };
        let most = 2 * ARRAYS_MOST;
        let program = self.module.program();
        let mut prepared = Arrays::default();
        for zero_for_one in [true, false] {
            let Some(scan) = ArrayScan::of(&self.state, zero_for_one, extension) else {
                continue;
            };
            for scanned in scan.take(ARRAYS_MOST) {
                let Scanned::Array(index) = scanned else {
                    break;
                };
                if prepared.has(index) {
                    continue;
                }
                let Some(key) = self.kept.array(index) else {
                    break;
                };
                let Held::Present(account) = accounts.get(&key) else {
                    break;
                };
                let found = before
                    .and_then(|before| before.kept(&program, index, span, &account))
                    .or_else(|| {
                        (account.owner == program)
                            .then(|| {
                                Prepared::of(&self.module, &self.key, index, span, &account.data)
                            })
                            .flatten()
                            .map(Arc::new)
                    });
                match found {
                    Some(array) => prepared.push(array, most),
                    None => break,
                }
            }
        }
        prepared
    }

    /// The pool opened again on `accounts`, as [`Pool::reopen`] opens
    /// it: for a test that reads what it worked out.
    #[cfg(test)]
    pub(crate) fn again(&self, accounts: &dyn Accounts) -> Result<Clmm, Refusal> {
        Clmm::open(
            self.module,
            self.key,
            accounts,
            Some((self.extension, &self.kept, &self.prepared)),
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

    /// The pool's bitmap extension.
    pub fn bitmap_extension(&self) -> Address {
        self.extension
    }

    /// **What a swap declares for its two mints**: the transfer of each,
    /// one look of the program through the input's mint, and one through
    /// the output's, two where the swap pins its output
    /// ([`MINT_2022_LOOK_COMPUTE_UNITS`]); and the wallets' two accounts
    /// at their costliest ([`WALLETS_READ`]).
    fn mints_units(&self, zero_for_one: bool, mode: Mode) -> u32 {
        let ((transfer_in, look_in), (transfer_out, look_out)) = if zero_for_one {
            (
                (self.transfer_0, self.look_0),
                (self.transfer_1, self.look_1),
            )
        } else {
            (
                (self.transfer_1, self.look_1),
                (self.transfer_0, self.look_0),
            )
        };
        let looks_out = match mode {
            Mode::ExactIn => 1,
            Mode::ExactOut => 2,
        };
        let (from, to) = if zero_for_one {
            (self.own_0.0, self.own_1.1)
        } else {
            (self.own_1.0, self.own_0.1)
        };
        transfer_in
            .saturating_add(transfer_out)
            .saturating_add(look_in)
            .saturating_add(look_out.saturating_mul(looks_out))
            .saturating_add(from)
            .saturating_add(to)
            .saturating_add(WALLETS_READ.saturating_mul(compute::OWN_READ_UNITS))
    }

    /// **What a swap of `turns` turns declares for the pool's rewards**:
    /// each one it may bring up to the clock, and each initialized one a
    /// turn ([`REWARD_COMPUTE_UNITS`]).
    fn rewards_units(&self, turns: u32) -> u32 {
        REWARD_COMPUTE_UNITS
            .saturating_mul(u32::from(self.rewards_open))
            .saturating_add(
                REWARD_A_TURN_COMPUTE_UNITS
                    .saturating_mul(u32::from(self.rewards_initialized))
                    .saturating_mul(turns),
            )
    }

    /// **What a walk of `turns` turns declares besides its turns**
    /// ([`Walked`]), counted as a leg names its arrays.
    fn walked(&self, zero_for_one: bool, turns: u32) -> Walked {
        let span = self.state.array_span();
        Walked {
            zero_for_one,
            tick_current: self.state.tick_current,
            span,
            from: if span == 0 {
                0
            } else {
                self.state.tick_current.div_euclid(span)
            },
            ticks_left: turns,
            steps: 0,
            read: Step::default(),
            orders: 0,
            dynamic: self.module.dynamic_arrays,
            more: self.module.more,
            dynamic_ticks: 0,
        }
    }

    /// `true` when `input` is token 0: the price and the tick fall.
    fn zero_for_one(&self, input: &Address) -> Result<bool, Refusal> {
        if *input == self.token_0.mint {
            Ok(true)
        } else if *input == self.token_1.mint {
            Ok(false)
        } else {
            Err(Refusal::NotThePool)
        }
    }

    /// `true` where a swap of `input` pays its fee out of its input.
    /// `None` on a pool whose fee mode this module does not know.
    fn fee_on_input(&self, zero_for_one: bool) -> Option<bool> {
        self.state.fee_on.map(|fee_on| fee_on.input(zero_for_one))
    }

    /// `true` where `swap_v2` pins the output of a swap this way
    /// ([`Concentrated::pins_withheld_output`]).
    fn pins(&self, zero_for_one: bool) -> bool {
        let withholds = if zero_for_one {
            self.withholds_1
        } else {
            self.withholds_0
        };
        self.module.pins_withheld_output || !withholds
    }

    /// The extension as the caller holds it. The account is the pool's
    /// extension only where the program owns it: an address somebody sent
    /// lamports to is not one, and the pool has none there. An account as
    /// long as an extension under another owner is not a state of that
    /// address, which only the program can write to: the program takes
    /// an account of that length for the extension, and refuses it for
    /// its owner. Neither is an account of the program's own of another
    /// length, which the program does not make: it does not read as an
    /// extension ([`BitmapExtension::decode`]).
    fn held_extension<'a>(&self, held: &'a Held) -> Result<Extension<'a>, Refusal> {
        match held {
            Held::Present(account) if account.owner == self.module.program() => {
                BitmapExtension::decode(&account.data)
                    .filter(|ext| ext.pool() == Some(self.key))
                    .map(Extension::Held)
                    .ok_or(Refusal::Degenerate(
                        "the pool's bitmap extension does not read",
                    ))
            }
            Held::Present(account) if account.data.len() == BitmapExtension::LEN => {
                Err(Refusal::Degenerate(
                    "the address of the pool's bitmap extension holds another owner's account",
                ))
            }
            Held::Present(_) | Held::Absent => Ok(Extension::None),
            Held::NotHeld => Ok(Extension::NotHeld),
        }
    }

    /// The array of index `index`: its first tick, and its address, the
    /// one kept or derived now and kept for the next walk that comes to
    /// it.
    fn array_at(&self, index: i32) -> Result<(i32, Address), Refusal> {
        const NO_ADDRESS: Refusal = Refusal::Degenerate("a tick array of the pool has no address");
        let start_tick = index
            .checked_mul(self.state.array_span())
            .ok_or(NO_ADDRESS)?;
        if let Some(key) = self.kept.array(index) {
            return Ok((start_tick, key));
        }
        let key = program::tick_array_of(&self.module.program(), &self.key, start_tick)
            .ok_or(NO_ADDRESS)?;
        self.kept.keep(index, &key);
        Ok((start_tick, key))
    }

    /// **The tick arrays of a swap that gives token 0 or token 1**, in its
    /// order and one at a time: the initialized ones from the array of the
    /// current tick, as many as `walk` allows and a leg names, each with
    /// what the caller holds of it. `each` answers whether to go on. The
    /// result is why the arrays end where they do when `each` never said
    /// to stop.
    ///
    /// An array's address is derived the first time a walk comes to it,
    /// and kept where the window of kept addresses reaches it: a quote
    /// that ends in its first array derives one address once, and the
    /// quotes after it none.
    fn each_array(
        &self,
        zero_for_one: bool,
        walk: Walk,
        accounts: &dyn Accounts,
        mut each: impl FnMut(ArrayOf) -> Result<bool, Refusal>,
    ) -> Result<Stop, Refusal> {
        // No account of the program has its tick outside the scale, and
        // no array is the one of such a tick.
        if !(MIN_TICK..=MAX_TICK).contains(&self.state.tick_current) {
            return Err(Refusal::Degenerate("the pool's tick is outside the scale"));
        }
        let held = accounts.get(&self.extension);
        let extension = self.held_extension(&held)?;
        // The array a price past the pool's own bitmap is in has its bit
        // in the extension: such a pool has one, and a state without it is
        // not one the program leaves.
        if matches!(extension, Extension::None) && self.state.priced_past_its_own_bitmap() {
            return Err(Refusal::Degenerate(
                "the pool is priced past its own bitmap and has no bitmap extension",
            ));
        }
        let scan = ArrayScan::of(&self.state, zero_for_one, extension)
            .ok_or(Refusal::Degenerate("the pool has no price"))?;
        let mut left = usize::from(walk.0).min(ARRAYS_MOST);
        for scanned in scan {
            // The leg names no more: what comes next does not matter.
            if left == 0 {
                return Ok(Stop::End);
            }
            let index = match scanned {
                Scanned::Array(index) => index,
                Scanned::ExtensionNotHeld => {
                    return Ok(Stop::Missing(Refusal::NotHeld(self.extension)));
                }
            };
            let (start_tick, key) = self.array_at(index)?;
            left -= 1;
            let array = ArrayOf {
                key,
                index,
                start_tick,
                held: accounts.get(&key),
            };
            if !each(array)? {
                return Ok(Stop::End);
            }
        }
        Ok(Stop::End)
    }

    /// **The ticks of a swap's walk** ([`Clmm::each_array`],
    /// [`Clmm::each_tick`]), from what the pool worked out of the accounts
    /// where it did.
    fn each_tick_of(
        &self,
        read: Reading<'_, Read>,
        zero_for_one: bool,
        walk: Walk,
        missing: &mut Option<Refusal>,
        mut turn: impl FnMut(&Tick, u128) -> Result<bool, Refusal>,
    ) -> Result<Stop, Refusal> {
        let Some(worked) = read.worked else {
            return self.each_array(zero_for_one, walk, read.accounts, |array| {
                self.each_tick(array, zero_for_one, missing, &mut turn)
            });
        };
        let way = &worked.ways[usize::from(!zero_for_one)];
        if let Some(refusal) = &way.refused {
            return Err(refusal.clone());
        }
        for found in way.under(walk) {
            let on = match found {
                Found::Prepared(array) => {
                    array.each(zero_for_one, self.state.tick_current, &mut turn)?
                }
                Found::Held(array) => {
                    self.each_tick((**array).clone(), zero_for_one, missing, &mut turn)?
                }
            };
            if !on {
                return Ok(Stop::End);
            }
        }
        if way.spent(walk) {
            return Ok(Stop::End);
        }
        match &way.end {
            Ok(None) => Ok(Stop::End),
            Ok(Some(refusal)) => Ok(Stop::Missing(refusal.clone())),
            Err(refusal) => Err(refusal.clone()),
        }
    }

    /// **The arrays of a walk one way, worked out**: those
    /// [`Clmm::each_array`] hands a walk with nothing to swap, to the first
    /// not held.
    fn way_out(&self, zero_for_one: bool, accounts: &dyn Accounts) -> Way {
        // A walk of no array is refused for what any walk is.
        let none = |_: ArrayOf| Ok(true);
        let refused = self.each_array(zero_for_one, Walk(0), accounts, none).err();
        let mut arrays = Vec::with_capacity(ARRAYS_MOST);
        let span = self.state.array_span();
        let program = self.module.program();
        let stop = match refused {
            Some(_) => Ok(Stop::End),
            None => self.each_array(zero_for_one, Walk::WIDEST, accounts, |array| {
                let held = match &array.held {
                    Held::Present(account) => Some(account),
                    Held::Absent | Held::NotHeld => None,
                };
                let on = held.is_some();
                let prepared =
                    held.and_then(|a| self.prepared.kept(&program, array.index, span, a));
                arrays.push(match prepared {
                    Some(prepared) => Found::Prepared(prepared),
                    None => Found::Held(Box::new(array)),
                });
                Ok(on)
            }),
        };
        Way {
            refused,
            arrays: arrays.into(),
            end: stop.map(|stop| match stop {
                Stop::End => None,
                Stop::Missing(refusal) => Some(refusal),
            }),
        }
    }

    /// **The walks of either way, laid** ([`crate::laid`]), of a config
    /// whose rate is `trade_fee_rate`.
    fn laid(&self, trade_fee_rate: u32, ways: &[Way; 2]) -> Ways {
        let [Some(down), Some(up)] = [true, false].map(|way| self.fee_on_input(way)) else {
            return Ways::none();
        };
        let fee = self.state.dynamic_fee.as_ref();
        let regimes = match fee {
            Some(_) => &REGIMES[..],
            None => &[Regime::Held],
        };
        Ways::laid([down, up].map(laid::fee_on), fee, |builder| {
            for (zero_for_one, fee_on_input) in [(true, down), (false, up)] {
                let way = &ways[usize::from(!zero_for_one)];
                if way.refused.is_some() {
                    continue;
                }
                let start = self.start(trade_fee_rate, zero_for_one, fee_on_input);
                let mut edges = Prices::new();
                // The longest first, where it is one: most of its turns
                // are the others'.
                for regime in regimes.iter().rev() {
                    let mut swap = Swap::within(&start, *regime);
                    let first = swap.as_ref().map(Swap::place);
                    builder.lay(zero_for_one, *regime as usize, first, |layer| {
                        let Some(swap) = &mut swap else {
                            return false;
                        };
                        for found in &way.arrays {
                            let Found::Prepared(array) = found else {
                                return false;
                            };
                            if layer.arrays() == ARRAYS_LAID {
                                return false;
                            }
                            layer.array();
                            let tick_current = self.state.tick_current;
                            let all = array.each(zero_for_one, tick_current, |tick, sqrt| {
                                Ok(laid::stop(swap, layer, &mut edges, (tick, sqrt))
                                    && !swap.at_limit())
                            });
                            if swap.at_limit() {
                                return true;
                            }
                            if all != Ok(true) {
                                return false;
                            }
                        }
                        // Where the bitmaps name no more, there is no depth
                        // past them.
                        way.end == Ok(None)
                    });
                }
                builder.way(zero_for_one);
            }
        })
    }

    /// **The walk laid a query is of**, where one is, and a leg of the query
    /// may name the arrays it comes to.
    #[inline]
    /// **What a swap that gives token 0 (`zero_for_one`) or token 1 is
    /// charged**: its config's rate, and what the input's mint and the
    /// output's withhold on a transfer at `epoch`. Refused where a mint does
    /// not move or the config does not read.
    fn rates(
        &self,
        read: Reading<'_, Read>,
        accounts: &dyn Accounts,
        zero_for_one: bool,
        epoch: u64,
    ) -> Result<(u32, Option<TransferFee>, Option<TransferFee>), Refusal> {
        let (fees, rate) = match read.worked {
            Some(worked) => (worked.mints.clone()?, worked.trade_fee_rate.clone()?),
            None => (self.mints_move(accounts)?, self.trade_fee_rate(accounts)?),
        };
        let fee = |side: usize| fees[side].map(|config| *config.active(epoch));
        Ok(if zero_for_one {
            (rate, fee(0), fee(1))
        } else {
            (rate, fee(1), fee(0))
        })
    }

    fn laid_of<'a>(
        &self,
        read: Reading<'a, Read>,
        q: &Query<'_>,
        zero_for_one: bool,
        now: u64,
    ) -> Option<dad_num::laid::Walk<'a>> {
        let walk = read.worked?.laid.at(zero_for_one, now)?;
        (usize::from(q.walk.0) >= walk.arrays()).then_some(walk)
    }

    /// A swap of the pool as it is: its amount, its mode and its clock are
    /// the caller's to say.
    fn start(&self, trade_fee_rate: u32, zero_for_one: bool, fee_on_input: bool) -> Start {
        let state = &self.state;
        Start {
            tick_spacing: state.tick_spacing,
            liquidity: state.liquidity,
            sqrt_price: state.sqrt_price,
            tick_current: state.tick_current,
            dynamic_fee: state.dynamic_fee,
            trade_fee_rate,
            zero_for_one,
            fee_on_input,
            exact_in: true,
            amount: u64::MAX,
            now: 0,
        }
    }

    /// **The walk of `start` in the loop**, from its start or from where
    /// the turns laid took it.
    fn walked_on(
        &self,
        read: Reading<'_, Read>,
        q: &Query<'_>,
        start: &Start,
        from: Option<Resumed>,
    ) -> Result<Traded, Refusal> {
        let mut swap = Swap::new(start).ok_or(Refusal::NoDepth)?;
        let mut skip = 0;
        if let Some(from) = &from {
            swap.resume(from)?;
            skip = from.stops;
        }
        // An array the walk comes to and the caller does not hold, or the
        // chain does not have.
        let mut missing = None;
        let zero_for_one = start.zero_for_one;
        let stop = self.each_tick_of(read, zero_for_one, q.walk, &mut missing, |tick, sqrt| {
            // The first ticks of what was worked out, crossed already.
            if skip > 0 {
                skip -= 1;
                return Ok(true);
            }
            swap.cross_at(tick, sqrt)?;
            Ok(!swap.done())
        })?;
        // The walk needs an account the caller does not hold, or the chain
        // does not have: its name, not a judgement of the pool's depth. The
        // arrays are asked for one at a time and only while the swap is not
        // done, so one that is missing is one the swap needed.
        let needed = missing.or(match stop {
            Stop::Missing(refusal) => Some(refusal),
            Stop::End => None,
        });
        if let Some(refusal) = needed {
            return Err(refusal);
        }
        swap.finish()
    }

    /// The trade fee: the pool's own rate where it sets one
    /// ([`crate::accounts::FeeLayout::Own`]), otherwise its config's. No
    /// default would be the pool's.
    fn trade_fee_rate(&self, accounts: &dyn Accounts) -> Result<u32, Refusal> {
        if self.state.fee_rate != 0 {
            return Ok(self.state.fee_rate);
        }
        let config = accounts.owned(&self.state.amm_config, &self.module.program())?;
        AmmConfig::decode(&config.data)
            .map(|config| config.trade_fee_rate)
            .ok_or(Refusal::Degenerate("the pool's fee config does not read"))
    }

    /// **The next `n` initialized ticks a swap meets**, `zero_for_one` or
    /// not, in the arrays it walks: each its √P as the walk heads for it,
    /// its net liquidity now, its array's address and where the net is in
    /// it. A tick with orders to fill ends the list (a walk across it fills
    /// them); so does an array not held.
    fn next_ticks(
        &self,
        zero_for_one: bool,
        accounts: &dyn Accounts,
        n: usize,
    ) -> Vec<(u128, i128, Address, usize)> {
        let mut out = Vec::new();
        let spacing = i32::from(self.state.tick_spacing);
        if spacing == 0 {
            return out;
        }
        let mut missing = None;
        let _ = self.each_array(zero_for_one, Walk::WIDEST, accounts, |array| {
            let (key, start) = (array.key, array.start_tick);
            self.each_tick(array, zero_for_one, &mut missing, |tick, sqrt| {
                let Ok(i) = usize::try_from((tick.tick - start) / spacing) else {
                    return Ok(false);
                };
                out.push((sqrt, tick.liquidity_net, key, 44 + i * 168 + 4));
                Ok(tick.unfilled_orders == Some(0) && out.len() < n)
            })
        });
        out
    }

    /// [`Clmm::each_array`], all of them: what a leg names and a caller
    /// holds.
    fn arrays(
        &self,
        zero_for_one: bool,
        walk: Walk,
        accounts: &dyn Accounts,
    ) -> Result<(Vec<ArrayOf>, Stop), Refusal> {
        let mut found = Vec::new();
        let stop = self.each_array(zero_for_one, walk, accounts, |array| {
            found.push(array);
            Ok(true)
        })?;
        Ok((found, stop))
    }

    /// **One array of a walk, tick by tick**: the array as the caller
    /// holds it, read as the pool's, and its initialized ticks ahead of
    /// the price handed to `turn` in the order the program finds them,
    /// each with the price a turn headed for it walks to
    /// ([`sqrt_of`]): down from the last position, up from the first; in
    /// the current array only past the tick. `turn` answers whether the
    /// walk goes on, and so does this, for [`Clmm::each_array`]. An array
    /// the caller does not hold, or the chain does not have, ends the
    /// walk with its name in `missing`.
    ///
    /// An array the pool worked out is walked from what was worked out,
    /// where the account held is the one it was worked out from
    /// ([`crate::prepared`]); any other from its bytes.
    fn each_tick(
        &self,
        array: ArrayOf,
        zero_for_one: bool,
        missing: &mut Option<Refusal>,
        mut turn: impl FnMut(&Tick, u128) -> Result<bool, Refusal>,
    ) -> Result<bool, Refusal> {
        let ArrayOf {
            key,
            index,
            start_tick,
            held,
        } = array;
        let account = match held {
            Held::Present(account) => account,
            Held::Absent => {
                *missing = Some(Refusal::Absent(key));
                return Ok(false);
            }
            Held::NotHeld => {
                *missing = Some(Refusal::NotHeld(key));
                return Ok(false);
            }
        };
        let program = self.module.program();
        if let Some(prepared) = self
            .prepared
            .of(&program, index, self.state.array_span(), &account)
        {
            return prepared.each(zero_for_one, self.state.tick_current, turn);
        }
        let array = Some(&account)
            .filter(|account| account.owner == program)
            .and_then(|account| self.module.tick_array(&account.data))
            .filter(|array| array.pool == self.key && array.start_tick == start_tick)
            .ok_or(Refusal::Degenerate("not the pool's tick array"))?;
        for position in 0..TICKS_PER_ARRAY as usize {
            let i = if zero_for_one {
                TICKS_PER_ARRAY as usize - 1 - position
            } else {
                position
            };
            #[cfg(any(test, feature = "count"))]
            crate::count::one();
            let tick = array
                .tick(i)
                .ok_or(Refusal::Degenerate("not the pool's tick array"))?;
            if tick.unfilled_orders.is_none() {
                return Err(ORDERS_PAST_A_U64);
            }
            if !tick.is_initialized()
                || (zero_for_one && tick.tick > self.state.tick_current)
                || (!zero_for_one && tick.tick <= self.state.tick_current)
            {
                continue;
            }
            let sqrt = sqrt_of(&tick).ok_or(Refusal::NoDepth)?;
            if !turn(&tick, sqrt)? {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// **What each of the pool's mints withholds on a transfer**, token
    /// 0's then token 1's, where both move: a mint that is paused, calls a
    /// program on transfer or does not transfer cannot be swapped.
    fn mints_move(&self, accounts: &dyn Accounts) -> Result<Fees, Refusal> {
        let mut fees: Fees = [None; 2];
        for (side, fee) in [&self.token_0, &self.token_1].into_iter().zip(&mut fees) {
            *fee = token_mint::transfer_fee(accounts, &side.mint, &side.token_program)?;
            let guards = token_mint::guards(accounts, &side.mint, &side.token_program)?;
            if guards.paused {
                return Err(Refusal::Inactive("a mint of the pool is paused"));
            }
            if guards.blocks_transfer() {
                return Err(Refusal::Unsupported(
                    "a mint of the pool calls a program on transfer, or does not transfer",
                ));
            }
        }
        Ok(fees)
    }
}

impl Pool for Clmm {
    fn info(&self) -> &'static Info {
        self.module.info
    }

    /// Kernel 3: the price (offset 253) and the liquidity (237) of the
    /// pool's account, the config's rate on the side the pool takes its
    /// fee, and the range its quote holds a swap to: toward the price's
    /// move, as far as one turn of the walk goes; the other way, the next
    /// tick of the spacing. Not for a pool with a dynamic fee, whose rate
    /// moves with the walk, nor for mints of Token-2022.
    fn jit(&self, input: &Address, accounts: &dyn Accounts, clock: &Clock) -> Option<JitReads> {
        if !self.module.jit {
            return None;
        }
        let zero_for_one = self.zero_for_one(input).ok()?;
        if self.state.dynamic_fee.is_some()
            || self.token_0.token_program != TOKEN_PROGRAM
            || self.token_1.token_program != TOKEN_PROGRAM
        {
            return None;
        }
        let on_input = self.fee_on_input(zero_for_one)?;
        let rate = self.trade_fee_rate(accounts).ok()?;
        let fees = if on_input { (rate, 0) } else { (0, rate) };
        let s = &self.state;
        let spacing = i32::from(s.tick_spacing);
        if spacing == 0 {
            return None;
        }
        let floor = s.tick_current.div_euclid(spacing) * spacing;
        let opposite =
            crate::tick::sqrt_price_at_tick(if zero_for_one { floor + spacing } else { floor })?;
        let turn = dad_num::cl::Turn {
            sqrt_price: s.sqrt_price,
            liquidity: s.liquidity,
            fee_in: fees.0,
            fee_out: fees.1,
            a_to_b: zero_for_one,
            lower: 0,
            upper: u128::MAX,
        };
        // The walk across the next ticks where the module's own quote is
        // the walk's; else one turn.
        let ticks: Option<Vec<(u128, i128, JitRead)>> = self
            .next_ticks(zero_for_one, accounts, dad_venue::JIT_WALK_TICKS + 1)
            .into_iter()
            .map(|(sqrt, net, account, off)| {
                Some((
                    sqrt,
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
            fee_in_ppm: fees.0,
            fee_out_ppm: fees.1,
            input: Vec::new(),
            output: Vec::new(),
            curve: None,
            cl: Some(JitCl {
                sqrt_price: read(PoolState::SQRT_PRICE_AT),
                liquidity: read(PoolState::LIQUIDITY_AT),
                a_to_b: zero_for_one,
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

    fn pair(&self) -> Pair {
        Pair {
            base: self.token_0,
            quote: self.token_1,
        }
    }

    /// The pool at the state its account has now, with the addresses that
    /// were derived for it: the bitmap extension's, and the tick arrays'
    /// around the price.
    fn reopen(&self, accounts: &dyn Accounts) -> Option<Result<Arc<dyn Pool>, Refusal>> {
        let derived = (self.extension, &self.kept, &self.prepared);
        Some(
            Clmm::open(self.module, self.key, accounts, Some(derived))
                .map(|pool| Arc::new(pool) as Arc<dyn Pool>),
        )
    }

    /// Whether its mints move whole, its config's rate, and the arrays of
    /// a walk either way.
    fn work_out(&mut self, accounts: &dyn Accounts) {
        self.worked = Worked::out(accounts, |accounts| {
            let ways = [true, false].map(|zero_for_one| self.way_out(zero_for_one, accounts));
            let trade_fee_rate = self.trade_fee_rate(accounts);
            Read {
                laid: match trade_fee_rate {
                    Ok(rate) => self.laid(rate, &ways),
                    Err(_) => Ways::none(),
                },
                mints: self.mints_move(accounts),
                trade_fee_rate,
                ways,
            }
        });
    }

    /// The arrays it worked out when it was opened: their ticks, 80 bytes
    /// each, 56 bytes an array, and 320 for the list of them; its two walks,
    /// 16 bytes an array; and their first turns laid, 64 bytes each, with
    /// 64 for eight of their sums.
    fn prepared_bytes(&self) -> u64 {
        let walks = self.worked.value().map_or(0, Read::bytes);
        (self.prepared.bytes() + walks) as u64
    }

    /// An exact-out is priced where the fee comes from the swap's input.
    /// On a pool that takes it from the output the instruction that pins
    /// the output exists all the same, and what it takes is not computed
    /// here. A build that refuses to pin an output its mint withholds a fee
    /// of is asked for none ([`Concentrated::pins_withheld_output`]).
    fn quotes_exact_out(&self, input: &Address) -> bool {
        self.zero_for_one(input)
            .ok()
            .and_then(|zero_for_one| {
                Some(self.fee_on_input(zero_for_one)? && self.pins(zero_for_one))
            })
            .unwrap_or(false)
    }

    /// The fee config, both mints, the bitmap extension, and the tick
    /// arrays of the walk: every one the bitmaps name up to what `walk`
    /// allows, held or not. A quote reads again each mint under
    /// Token-2022, and a leg declares each transfer and each look of the
    /// program by the mints as the pool read them when it was opened: a
    /// pool is to be opened again when a mint is written.
    fn reads(&self, input: &Address, walk: Walk, accounts: &dyn Accounts) -> Vec<Address> {
        let mut keys = vec![self.state.amm_config, self.token_0.mint, self.token_1.mint];
        keys.push(self.extension);
        if let Ok(zero_for_one) = self.zero_for_one(input) {
            if let Ok((arrays, _)) = self.arrays(zero_for_one, walk, accounts) {
                keys.extend(arrays.into_iter().map(|array| array.key));
            }
        }
        keys
    }

    fn touch(&self, base_in: bool, amount: u64) -> u64 {
        let state = &self.state;
        let worked = self.worked.value().map_or(0, |worked| {
            u64::from(worked.trade_fee_rate.is_ok())
                ^ u64::from(worked.mints.is_ok())
                ^ worked.laid.touch(base_in, amount)
        });
        worked
            ^ state.open_time
            ^ (state.sqrt_price as u64)
            ^ (state.liquidity as u64)
            ^ u64::from(state.status)
            ^ u64::from(self.token_0.mint.as_array()[0])
            ^ u64::from(self.token_0.mint.as_array()[31])
            ^ u64::from(self.token_1.mint.as_array()[0])
            ^ u64::from(self.token_1.mint.as_array()[31])
    }

    fn quote(&self, q: &Query<'_>) -> Result<Quoted, Refusal> {
        if q.amount == 0 {
            return Err(Refusal::Degenerate("zero amount"));
        }
        // What the pool's own account says, before any other is read.
        let state = &self.state;
        if state.tick_spacing == 0 || state.sqrt_price == 0 {
            return Err(Refusal::Degenerate("the pool has no price"));
        }
        if !(MIN_TICK..=MAX_TICK).contains(&state.tick_current) {
            return Err(Refusal::Degenerate("the pool's tick is outside the scale"));
        }
        if state.status & PoolState::SWAP_DISABLED != 0 {
            return Err(Refusal::Inactive("swaps are disabled on the pool"));
        }
        if state.decay_fee {
            return Err(Refusal::Unsupported("a pool on a decay fee is not quoted"));
        }
        // `swap_v2` refuses a pool whose dynamic fee is on
        // (`SwapDynamicFeeEnabled`, 6048): it trades through `swap_v3_dyn`.
        if state.dynamic_fee_on {
            return Err(Refusal::Unsupported(
                "a pool on a dynamic fee trades only through swap_v3_dyn",
            ));
        }
        let zero_for_one = self.zero_for_one(&q.input)?;
        // The program wants the clock past the opening time.
        let now = q.clock.unix_timestamp.max(0) as u64;
        if now <= state.open_time {
            return Err(Refusal::Inactive("the pool is not open yet"));
        }
        let fee_on_input = self.fee_on_input(zero_for_one).ok_or(Refusal::Unsupported(
            "a pool whose fee mode this module does not know",
        ))?;
        let exact_in = q.mode == Mode::ExactIn;
        if !exact_in && !fee_on_input {
            return Err(Refusal::Unsupported(
                "an exact-out on a pool that takes its fee from the output",
            ));
        }
        if !exact_in && !self.pins(zero_for_one) {
            return Err(Refusal::Unsupported(
                "swap_v2 refuses an exact-out whose output's mint withholds a transfer fee",
            ));
        }

        let read = self.worked.read(q.accounts);
        let (trade_fee_rate, fee_in, fee_out) =
            self.rates(read, q.accounts, zero_for_one, q.clock.epoch)?;
        // What a mint withholds is taken as `swap_v2` takes it: of an exact
        // input, the pool swaps what is left once the input's mint took
        // its fee; of an exact output, it sends what leaves the amount once
        // the output's mint took its fee.
        let amount = if exact_in {
            arrives(fee_in.as_ref(), q.amount)
        } else {
            sent_for(fee_out.as_ref(), q.amount)
        }
        .filter(|amount| *amount != 0)
        .ok_or(Refusal::NoDepth)?;

        let walk = self.laid_of(read, q, zero_for_one, now);
        let asked = match &walk {
            Some(walk) => {
                let priced = (state.sqrt_price, state.liquidity);
                walk.ask(priced, laid::fee_on(fee_on_input), exact_in, amount)
            }
            None => Asked::On(None),
        };
        let walked = match asked {
            // The program refuses an output of zero.
            Asked::Ends { amount: 0, .. } if exact_in => return Err(Refusal::NoDepth),
            Asked::Ends { amount, fee, turns } => Traded { amount, fee, turns },
            Asked::NoDepth => return Err(Refusal::NoDepth),
            Asked::On(from) => {
                let start = Start {
                    exact_in,
                    amount,
                    now,
                    ..self.start(trade_fee_rate, zero_for_one, fee_on_input)
                };
                self.walked_on(read, q, &start, from)?
            }
        };
        // The trader receives what the output's mint leaves of what the
        // pool sends, or sends what leaves the pool its cost.
        let amount = if exact_in {
            arrives(fee_out.as_ref(), walked.amount)
        } else {
            sent_for(fee_in.as_ref(), walked.amount)
        }
        .ok_or(Refusal::NoDepth)?;
        Ok(Quoted {
            amount,
            fee_amount: walked.fee,
            fee_mint: if fee_on_input == zero_for_one {
                self.token_0.mint
            } else {
                self.token_1.mint
            },
            walk_steps: Some(u16::try_from(walked.turns).unwrap_or(u16::MAX)),
        })
    }

    fn at_spot(&self, q: &Query<'_>) -> Result<u64, Refusal> {
        self.spot(q)
    }

    fn leg(&self, req: &LegReq, accounts: &dyn Accounts, _clock: &Clock) -> Result<Leg, Decline> {
        let (zero_for_one, input, output) =
            if req.input == self.token_0.mint && req.output == self.token_1.mint {
                (true, &self.token_0, &self.token_1)
            } else if req.input == self.token_1.mint && req.output == self.token_0.mint {
                (false, &self.token_1, &self.token_0)
            } else {
                return Err(Decline::Layout("the mints are not the pool's"));
            };
        // The descriptor rules nothing out: the program pins the output on
        // both sides and pays any token account.

        // The arrays the leg names are the ones the caller holds, in the
        // swap's order: the walk a quote made stops at the first one it
        // does not.
        let (arrays, stop) = self.arrays(zero_for_one, req.walk, accounts)?;
        let mut named = Vec::with_capacity(arrays.len());
        // What the walk comes to besides its turns: the arrays it steps to
        // and what finding them reads, and the ticks of orders.
        let mut walked = self.walked(zero_for_one, req.walk_steps.map_or(0, u32::from));
        let mut missing = match stop {
            Stop::Missing(refusal) => Some(refusal),
            Stop::End => None,
        };
        for ArrayOf {
            key,
            held,
            start_tick,
            ..
        } in arrays
        {
            match held {
                Held::Present(account) if account.owner == self.module.program() => {
                    named.push(key);
                    walked.over(start_tick, &account.data);
                }
                Held::Present(_) | Held::Absent => {
                    missing = Some(Refusal::Absent(key));
                    break;
                }
                Held::NotHeld => {
                    missing = Some(Refusal::NotHeld(key));
                    break;
                }
            }
        }
        if named.is_empty() {
            return Err(match missing {
                Some(refusal) => refusal.into(),
                None if req.walk.0 == 0 => {
                    Decline::Layout("the request lets the leg name no tick array")
                }
                None => Decline::Layout("no initialized tick array in the swap's direction"),
            });
        }

        let no_address = Decline::Layout("an address of the swap cannot be derived");
        let source =
            pda::ata(&req.trader, &input.token_program, &input.mint).ok_or(no_address.clone())?;
        let destination =
            pda::ata(&req.recipient, &output.token_program, &output.mint).ok_or(no_address)?;
        let (input_vault, output_vault) = if zero_for_one {
            (self.state.token_vault_0, self.state.token_vault_1)
        } else {
            (self.state.token_vault_1, self.state.token_vault_0)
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
        let swap = trade::swap_v2(
            self.module.program(),
            &trade::Accounts {
                trader: req.trader,
                amm_config: self.state.amm_config,
                pool: self.key,
                source,
                destination,
                input_vault,
                output_vault,
                observation: self.state.observation_key,
                input_mint: input.mint,
                output_mint: output.mint,
                arrays: named,
                // After the arrays, whatever the caller holds of it: the
                // one place the program takes it in where it is on chain
                // and where it is not.
                extension: self.extension,
            },
            amounts,
        );
        let token_account = |address: Address, owner: Address, side: &Side| TokenAccount {
            address,
            owner,
            mint: side.mint,
            token_program: side.token_program,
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
            payer_rent: 0,
            rent_ahead: 0,
            compute_units: match req.walk_steps {
                Some(turns) => {
                    let a_turn = if self.state.dynamic_fee.is_some() {
                        COMPUTE_UNITS_A_TURN_DYNAMIC_FEE
                    } else {
                        COMPUTE_UNITS_A_TURN
                    };
                    let turns = u32::from(turns);
                    let more = self.module.more;
                    COMPUTE_UNITS_FIXED
                        .saturating_add(more.swap)
                        .saturating_add(a_turn.saturating_add(more.turn).saturating_mul(turns))
                        .saturating_add(self.mints_units(zero_for_one, req.mode))
                        .saturating_add(self.rewards_units(turns))
                        .saturating_add(walked.units())
                }
                None => COMPUTE_UNITS_MOST,
            },
        })
    }
}
