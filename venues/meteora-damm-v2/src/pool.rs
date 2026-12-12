//! **A pool, opened**: what its account said when it was written. A quote
//! prices on it and reads nothing else but a mint that can stop or tax a
//! transfer, once for a state that stands ([`Pool::work_out`]); a leg
//! derives the wallet's two token accounts and nothing of the pool's,
//! which names its own vaults.

use std::sync::Arc;

use dad_token::address::TOKEN_PROGRAM;
use dad_token::ceiling::{self, MintBytes};
use dad_token::fee::TransferFeeConfig;
use dad_token::mint::MintOf;
use dad_token::{compute, mint as token_mint, pda};
use dad_venue::{
    Accounts, Address, Clock, Decline, Info, JitCl, JitRead, JitReads, Leg, LegReq, Mode, Pair,
    Pool, Query, Quoted, Refusal, Side, TokenAccount, Walk, Worked,
};

use crate::accounts::{CollectFeeMode, Layout, PoolState, Terms};
use crate::price::{self, Standing, Swap, Tracked};
use crate::program::PROGRAM;
use crate::trade::{self, Amounts};
use crate::INFO;

mod spot;

/// **What a swap is declared at besides its transfers and the program's
/// looks through its mints**, by what the pool is: whether its fee is
/// dynamic, whether it compounds, and its layout.
///
/// What the program burns moves with the numbers its arithmetic handles,
/// the pool's liquidity, its price and what it tracks, and the size of
/// the swap; and with the fee it computes, more on a dynamic fee and on
/// a schedule that steps down by a power. Each number is the most a swap
/// of the kind burnt, its transfers and its looks taken off, and a
/// hundred units: on every recorded pool as it is, each way, with the
/// input pinned and with the output pinned, from a thousand atoms to
/// fifty thousand SOL in; and on states written for the largest numbers
/// a chain can hold, a grid of a few values each. A pool of one position
/// at a price a fiftieth, a half and forty-nine fiftieths of its range
/// from its lowest, at the most liquidity whose amounts a balance holds
/// there (2^59 lamports of SOL) and at a 2^24th of it, tracking those
/// amounts; a constant product tracking 2^20, 2^40 or the most of each
/// token; each with the clock forty days on, a dynamic fee's reference
/// at its most, a schedule that steps down by a power with its exponent
/// at 4,095 periods, and written back to the first layout; and each swap
/// at every power of two from 2^30 to 2^63 the module prices. The proofs
/// run the grid again at its three largest sizes, and the swap that set
/// each number at its own size, a hundred units under it. It is the
/// highest measured, not the highest there is.
///
/// - **16,150** for a pool with neither, the most a swap burnt 16,050:
///   a schedule in price at a half of its range and the most liquidity,
///   2^60 in, its mint under Token-2022 (on that mint its transfer burns
///   120 units under its number, so the swap comes 220 under its leg);
/// - **21,176** with a dynamic fee, 21,076: a schedule that steps down
///   by a power, over, its exponent at 4,095 periods, at a half of its
///   range and a 2^24th of the most liquidity;
/// - **31,849** on a compounding pool, 31,749: a constant product of
///   2^40 and 2^20 asked 2^62;
/// - **31,896** on a compounding pool with a dynamic fee, 31,796: one of
///   2^20 and 2^40 asked 2^62.
///
/// A pool of the first layout, whose account the program rewrites before
/// it swaps and which no recorded pool is, burns more: 4,433 units over
/// the same swap of today's layout at the most, on the recorded pools
/// written back to it and on the grid's states, which a leg of such a
/// pool declares besides ([`FIRST_LAYOUT_COMPUTE_UNITS`]).
///
/// What a leg declares for its mints is read off them when the pool is
/// opened, and a mint can change after: its issuer can make its fee name
/// a rate, and its metadata can grow. Until the pool is opened again a
/// leg is then under by what the change adds: 1,113 units a mint whose
/// fee comes to name a rate (386 for its transfer, 727 for the program's
/// look), 54 more for each other entry the mint obliges its accounts to
/// carry, and a unit for every 250 bytes the mint grows. [`Pool::reads`]
/// names both mints, so that a caller that opens the pool again when an
/// account of the list is written keeps the leg to its mints; between
/// the write and that, the margin `dad-tx` adds to a transaction pays it,
/// as it pays for a copy of the chain that is behind.
///
/// The most is a swap far larger than people trade. On the recorded
/// pools as they are, up to fifty thousand SOL in, a swap burns besides
/// its transfers and its looks 13,219 to 14,594 on a pool with neither,
/// 15,782 to 19,928 with a dynamic fee, 21,206 to 26,188 compounding and
/// 23,973 to 27,888 with both.
///
/// The number is the swap's alone. A transaction carries beside it the
/// creation of the wallet's two token accounts, which burns compute also
/// where the account is there: that is the assembler's to count, creation
/// by creation (`dad_tx::budget::Creation`), and none of it is in these.
const SWAP_COMPUTE_UNITS: u32 = 16_150;
const DYNAMIC_FEE_COMPUTE_UNITS: u32 = 21_176;
const COMPOUNDING_COMPUTE_UNITS: u32 = 31_849;
const COMPOUNDING_DYNAMIC_FEE_COMPUTE_UNITS: u32 = 31_896;

/// **What a swap of a pool of the first layout is declared at more**:
/// the program writes what the pool tracks from its position before it
/// swaps, and the account is of the next layout after it. The most
/// measured, the same swap on a pool as it is and written back to the
/// first layout, with a dynamic fee and without.
const FIRST_LAYOUT_COMPUTE_UNITS: u32 = 4_433;

/// **What the program's own look through a mint under Token-2022
/// burns**: at every swap it looks for a transfer fee among the
/// extensions of each mint of the pool under that program, once a mint.
/// It burns 30 units for a mint with no extension, and for one with
/// bytes for extensions 113, and 54 for each extension it goes past
/// ([`dad_token::compute::fee_look`]); where bytes follow the last it
/// stops on them, 36 units at the most (25 where they are fewer than
/// four). Where the mint carries a fee the program computes it on the
/// swap's amounts: a fee neither schedule of which takes anything costs
/// it the first number at the most, 215 units on a swap that pins its
/// input and 245 on one that pins its output; one that names a rate the
/// second, 442 and 941 to 972. Under SPL Token it reads no mint.
const MINT_2022_LOOK_COMPUTE_UNITS: u32 = 30;
const EXTENDED_LOOK_COMPUTE_UNITS: u32 = 113;
const LOOK_COMPUTE_UNITS: u32 = 54;
const LOOK_PAST_THE_LAST_COMPUTE_UNITS: u32 = 36;
const FEE_COMPUTE_UNITS: u32 = 245;
const FEE_RATE_COMPUTE_UNITS: u32 = 972;

/// A pool, opened.
///
/// # What a pool keeps across its states
///
/// Nothing derived: a pool's account names its own vaults, and the
/// program's two fixed accounts are constants. A pool opened again
/// ([`Pool::reopen`]) is the pool opened from what the accounts hold now,
/// and neither derives an address.
#[derive(Debug, Clone)]
pub struct DammV2Pool {
    key: Address,
    state: PoolState,
    terms: Terms,
    /// What a swap is priced on that no clock moves.
    standing: Standing,
    a: Side,
    b: Side,
    /// Whether a quote reads the mint of each side again: one that can
    /// come to stop or to tax a transfer.
    a_watched: bool,
    b_watched: bool,
    /// What a swap declares for the pool's mints, from the mints as they
    /// were when the pool was opened. `None` on a pool opened from its
    /// creation with a mint under Token-2022: its leg reads the mint.
    units: Option<Units>,
    /// What the mints of token a and of token b withhold, as each is
    /// refused, where a quote reads one and the caller's accounts stand.
    worked: Worked<Box<MintFees>>,
}

/// **What a swap declares for the pool's mints.**
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Units {
    /// For each side: its transfer, and the program's own look through
    /// its mint ([`side_units`]).
    a: u32,
    b: u32,
    /// What a transfer of each side from a wallet's account, the delegate
    /// cleared, and to one burns more at the account's costliest
    /// ([`own_of`]).
    a_own: (u32, u32),
    b_own: (u32, u32),
}

impl Units {
    /// The units of the two sides, of the mints `mint_a` and `mint_b`
    /// (their bytes).
    fn of(a: &Side, b: &Side, mint_a: &[u8], mint_b: &[u8]) -> Result<Units, Refusal> {
        Ok(Units {
            a: side_units(a, mint_a)?,
            b: side_units(b, mint_b)?,
            a_own: own_of(a, mint_a)?,
            b_own: own_of(b, mint_b)?,
        })
    }
}

/// Where a pool's mints are known from.
pub(crate) enum Mints<'a> {
    /// Read when the pool is opened, from these accounts.
    Read(&'a dyn Accounts),
    /// Not read: the token program of each, token a's first, and whether
    /// the pool's creation moved each whole into the pool. A quote reads
    /// a mint under Token-2022 that was not moved whole; a leg reads each
    /// mint under Token-2022.
    Shown {
        programs: [Address; 2],
        whole: [bool; 2],
    },
}

/// **A mint of SPL Token, whichever**: what a swap declares for such a
/// mint is its program's and its address's, whatever else its bytes say
/// ([`dad_token::compute`]), so a pool that has not read it declares it
/// on these.
const TOKEN_MINT: [u8; token_mint::MINT_LEN] = {
    let mut mint = [0; token_mint::MINT_LEN];
    // Its `is_initialized`.
    mint[45] = 1;
    mint
};

/// What each side's mint withholds, token a's first, as each is refused.
type MintFees = [Result<Option<TransferFeeConfig>, Refusal>; 2];

/// The wallets' token accounts a swap reads and moves tokens from and to:
/// the trader's of the input and the recipient's of the output. Each is
/// declared at the costliest state its owner can leave it in, on the one
/// transfer from it, the delegate it clears, and the one to the other
/// ([`own_of`]), and what the program reads more of it
/// ([`dad_token::compute::OWN_READ_UNITS`]). Measured with both accounts
/// at their costliest: on the recorded pools up to 336 units a leg, of
/// it 2 at the most the program's own reading of the two
/// (`conformance/tests/compute.rs`); on the swap that set the number of a
/// pool with neither a dynamic fee nor compounding, whose mint under
/// Token-2022 is the recipient's, 278, which left that leg 58 units past
/// its burn before they were counted.
const WALLETS_READ: u32 = 2;

/// **What a transfer of `side` from a wallet's account, and to one, burns
/// more at the account's costliest** ([`dad_token::compute::own_units`]):
/// from it, with the call that clears the delegate the trader approved
/// for exactly what the swap takes ([`dad_token::compute::cleared_units`]).
fn own_of(side: &Side, mint: &[u8]) -> Result<(u32, u32), Refusal> {
    Ok((
        compute::own_units(mint, &side.token_program, true)?
            .saturating_add(compute::cleared_units(&side.token_program)),
        compute::own_units(mint, &side.token_program, false)?,
    ))
}

/// **What a swap declares for a side**: a swap makes two transfers, the
/// input from the trader's account to the pool's vault and the output
/// from the other vault to the recipient's, one of each mint. Each is
/// declared at what its token program burns for the mint
/// ([`dad_token::compute::transfer_units`]) and what the runtime charges
/// the program for handing it the mint
/// ([`dad_token::compute::handed_units`]): under SPL Token 105 units, 112
/// for wrapped SOL; under Token-2022 2,031 for a mint with no extension,
/// and more by the extensions it carries. And with it the program's own
/// look through the mint ([`look_through`]).
///
/// The token program's number is that of a transfer between two accounts
/// as the associated-token program makes them. A pool's vaults are the
/// program's own, with no extension where the mint obliges none: a
/// transfer under Token-2022 burns 120 to 192 units under its number on
/// the recorded mints and on a mint with no extension.
fn side_units(side: &Side, mint: &[u8]) -> Result<u32, Refusal> {
    let transfer = compute::transfer_units(&side.mint, mint, &side.token_program)?
        .saturating_add(compute::handed_units(mint.len()));
    Ok(transfer.saturating_add(look_through(side, mint)?))
}

/// What the program's own look through the mint of `side` is declared at
/// ([`MINT_2022_LOOK_COMPUTE_UNITS`]).
fn look_through(side: &Side, mint: &[u8]) -> Result<u32, Refusal> {
    let look = compute::fee_look(mint, &side.token_program)?;
    if side.token_program == TOKEN_PROGRAM {
        return Ok(0);
    }
    if mint.len() <= token_mint::MINT_LEN {
        return Ok(MINT_2022_LOOK_COMPUTE_UNITS);
    }
    let mut units =
        EXTENDED_LOOK_COMPUTE_UNITS.saturating_add(LOOK_COMPUTE_UNITS.saturating_mul(look.entries));
    if look.past_the_last {
        units = units.saturating_add(LOOK_PAST_THE_LAST_COMPUTE_UNITS);
    }
    if look.found {
        if let Some(fee) = token_mint::transfer_fee_config(mint)? {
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

impl DammV2Pool {
    /// **The pool at `key`, from what `accounts` hold of it**: its account
    /// and its two mints. What [`dad_venue::Venue::open`] opens, as its
    /// own type, for a caller that asks it what the contract does not.
    pub fn at(key: Address, accounts: &dyn Accounts) -> Result<DammV2Pool, Refusal> {
        let account = accounts.owned(&key, &PROGRAM)?;
        let state = PoolState::decode(&account.data)
            .ok_or(Refusal::Degenerate("the account is not a pool"))?;
        let terms = Terms::of(&state).ok_or(Refusal::Unsupported(
            "a kind of pool this module does not know",
        ))?;
        DammV2Pool::opened(key, state, terms, Mints::Read(accounts))
    }

    /// The pool of `state`, its account's, its mints read or shown.
    pub(crate) fn opened(
        key: Address,
        state: PoolState,
        terms: Terms,
        mints: Mints<'_>,
    ) -> Result<DammV2Pool, Refusal> {
        if state.token_a_mint == state.token_b_mint {
            return Err(Refusal::Degenerate("the pool's two mints are one"));
        }
        let side = |mint: Address, token_program: Address| -> Result<Side, Refusal> {
            if !dad_token::address::is_token_program(&token_program) {
                return Err(Refusal::Degenerate("the mint is not a token program's"));
            }
            Ok(Side {
                mint,
                token_program,
                // Both sides are token accounts: SOL is traded wrapped.
                native: false,
            })
        };
        let (a, b, units, watched_a, watched_b) = match mints {
            Mints::Read(accounts) => {
                let mint_a = accounts.account(&state.token_a_mint)?;
                let mint_b = accounts.account(&state.token_b_mint)?;
                let (a, b) = (
                    side(state.token_a_mint, mint_a.owner)?,
                    side(state.token_b_mint, mint_b.owner)?,
                );
                let units = Units::of(&a, &b, &mint_a.data, &mint_b.data)?;
                (
                    a,
                    b,
                    Some(units),
                    token_mint::watched(&mint_a)?,
                    token_mint::watched(&mint_b)?,
                )
            }
            Mints::Shown { programs, whole } => {
                let (a, b) = (
                    side(state.token_a_mint, programs[0])?,
                    side(state.token_b_mint, programs[1])?,
                );
                // A mint of SPL Token has nothing to read; one of
                // Token-2022 moved whole is taken as it moved.
                let by_token = [a.token_program, b.token_program].map(|p| p == TOKEN_PROGRAM);
                let units = match by_token {
                    [true, true] => Some(Units::of(&a, &b, &TOKEN_MINT, &TOKEN_MINT)?),
                    _ => None,
                };
                let watched = |i: usize| !by_token[i] && !whole[i];
                (a, b, units, watched(0), watched(1))
            }
        };
        Ok(DammV2Pool {
            key,
            units,
            a,
            b,
            a_watched: watched_a,
            b_watched: watched_b,
            standing: Standing::of(&state, &terms),
            state,
            terms,
            worked: Worked::NONE,
        })
    }

    /// The pool's two vaults: token a's, then token b's.
    pub(crate) const fn vaults(&self) -> (Address, Address) {
        (self.state.token_a_vault, self.state.token_b_vault)
    }

    /// **What the pool tracks of each token, and the curve it prices
    /// on**: what a swap is priced on and paid out of. Not the vaults'
    /// balances, which are higher by the fees nobody has collected.
    pub fn tracked_reserves(&self) -> Result<Tracked, Refusal> {
        Tracked::of(&self.state, &self.terms)
    }

    /// **The whole fee a swap that gives `input` is charged at `clock`**,
    /// over 10⁹ ([`price::FEE_DENOMINATOR`]): the base fee where its
    /// schedule has brought it, and the variable fee of the accumulator
    /// the pool holds, capped. `Ok(None)` where the fee depends on the
    /// size of the swap: inside the rate limiter's window.
    ///
    /// It is taken from the input or from the output as the pool's mode
    /// says for that direction, and it is the pool's own: what a mint
    /// withholds on a transfer is not in it.
    pub fn fee_numerator(&self, input: &Address, clock: &Clock) -> Result<Option<u64>, Refusal> {
        let a_to_b = self.a_to_b(input)?;
        price::fee_numerator(&self.state, &self.terms, a_to_b, clock)
    }

    /// [`DammV2Pool::fee_numerator`] in basis points, rounded up: a fee
    /// under a basis point is one.
    pub fn fee_bps(&self, input: &Address, clock: &Clock) -> Result<Option<u64>, Refusal> {
        Ok(self
            .fee_numerator(input, clock)?
            .map(|numerator| numerator.div_ceil(price::FEE_DENOMINATOR / 10_000)))
    }

    /// What a swap on this pool that gives token a (`a_to_b`) or token b
    /// is declared at: the program's own number by what the pool is, what
    /// it declares for each side, the transfer and the look
    /// ([`side_units`]), and the wallets' two accounts at their costliest
    /// ([`WALLETS_READ`]).
    fn compute_units(&self, a_to_b: bool, units: &Units) -> u32 {
        let dynamic = self.state.dynamic_fee.is_some();
        let own = match (self.terms.collect == CollectFeeMode::Compounding, dynamic) {
            (false, false) => SWAP_COMPUTE_UNITS,
            (false, true) => DYNAMIC_FEE_COMPUTE_UNITS,
            (true, false) => COMPOUNDING_COMPUTE_UNITS,
            (true, true) => COMPOUNDING_DYNAMIC_FEE_COMPUTE_UNITS,
        };
        let layout = if self.terms.layout == Layout::BeforeTrackedAmounts {
            FIRST_LAYOUT_COMPUTE_UNITS
        } else {
            0
        };
        let (from, to) = if a_to_b {
            (units.a_own.0, units.b_own.1)
        } else {
            (units.b_own.0, units.a_own.1)
        };
        own.saturating_add(layout)
            .saturating_add(units.a)
            .saturating_add(units.b)
            .saturating_add(from)
            .saturating_add(to)
            .saturating_add(WALLETS_READ.saturating_mul(compute::OWN_READ_UNITS))
    }

    /// What a swap declares for the pool's mints: as they were read when
    /// the pool was opened, or, on a pool that did not read them, each
    /// mint under Token-2022 as `accounts` hold it now; one its creation
    /// moved whole that they do not hold, at the costliest mint that moves
    /// whole ([`ceiling::WHOLE_MINT`]). One a quote reads at every call is
    /// named.
    fn units_now(&self, accounts: &dyn Accounts) -> Result<Units, Refusal> {
        if let Some(units) = self.units {
            return Ok(units);
        }
        let held = |side: &Side, watched: bool| -> Result<MintBytes, Refusal> {
            if side.token_program == TOKEN_PROGRAM {
                return Ok(MintBytes::StandIn(&TOKEN_MINT));
            }
            let stand_in = (!watched).then_some(&ceiling::WHOLE_MINT[..]);
            ceiling::held_or(accounts, &side.mint, &side.token_program, stand_in)
        };
        let (mint_a, mint_b) = (
            held(&self.a, self.a_watched)?,
            held(&self.b, self.b_watched)?,
        );
        Units::of(&self.a, &self.b, &mint_a, &mint_b)
    }

    /// `true` for a swap that gives token a.
    fn a_to_b(&self, input: &Address) -> Result<bool, Refusal> {
        if *input == self.a.mint {
            Ok(true)
        } else if *input == self.b.mint {
            Ok(false)
        } else {
            Err(Refusal::NotThePool)
        }
    }

    /// What the mint of token a (`a`) or of token b withholds on a transfer,
    /// as it was worked out or as it reads ([`DammV2Pool::transfer_fee`]).
    fn fee_of(
        &self,
        accounts: &dyn Accounts,
        a: bool,
    ) -> Result<Option<TransferFeeConfig>, Refusal> {
        let (side, read) = if a {
            (&self.a, self.a_watched)
        } else {
            (&self.b, self.b_watched)
        };
        if !read {
            return Ok(None);
        }
        match self.worked.at(accounts) {
            Some(fees) => fees[usize::from(!a)].clone(),
            None => Self::transfer_fee(accounts, side, read),
        }
    }

    /// What the mint of `side` withholds on a transfer now, where it is
    /// one a quote reads. A mint its issuer has paused does not trade, and
    /// one that calls a program on transfer, or does not transfer, is not
    /// priced.
    fn transfer_fee(
        accounts: &dyn Accounts,
        side: &Side,
        read: bool,
    ) -> Result<Option<TransferFeeConfig>, Refusal> {
        if !read {
            return Ok(None);
        }
        let mint = accounts.owned(&side.mint, &side.token_program)?;
        token_mint::movable_fee(&mint.data, MintOf::Pool)
    }

    fn priced(&self, q: &Query<'_>) -> Result<Quoted, Refusal> {
        if q.amount == 0 {
            return Err(Refusal::Degenerate("zero amount"));
        }
        let a_to_b = self.a_to_b(&q.input)?;
        let swap = Swap::of(&self.state, &self.terms, &self.standing, a_to_b, q.clock)?;
        let (gives, receives) = if a_to_b {
            (&self.a, &self.b)
        } else {
            (&self.b, &self.a)
        };
        let fee_in = self.fee_of(q.accounts, a_to_b)?;
        let fee_out = self.fee_of(q.accounts, !a_to_b)?;
        let epoch = Some(q.clock.epoch);
        // What a mint withholds is taken on the way in, where the pool
        // prices what arrives, and on the way out, where the trader
        // receives what is left.
        let arrives = |fee: &Option<TransferFeeConfig>, amount: u64| match fee {
            Some(fee) => fee.after_fee_at(amount, epoch),
            None => Some(amount),
        };
        let sent_for = |fee: &Option<TransferFeeConfig>, amount: u64| match fee {
            Some(fee) => fee.pre_fee_amount_at(amount, epoch),
            None => Some(amount),
        };
        let (amount, fee) = match q.mode {
            Mode::ExactIn => {
                let arrived = arrives(&fee_in, q.amount).ok_or(Refusal::NoDepth)?;
                let priced = swap.exact_in(arrived).ok_or(Refusal::NoDepth)?;
                let received = arrives(&fee_out, priced.amount).ok_or(Refusal::NoDepth)?;
                (received, priced.fee)
            }
            Mode::ExactOut => {
                let sent = sent_for(&fee_out, q.amount).ok_or(Refusal::NoDepth)?;
                let priced = swap.exact_out(sent).ok_or(Refusal::NoDepth)?;
                let paid = sent_for(&fee_in, priced.amount).ok_or(Refusal::NoDepth)?;
                (paid, priced.fee)
            }
        };
        if amount == 0 {
            return Err(Refusal::NoDepth);
        }
        Ok(Quoted {
            amount,
            fee_amount: fee,
            fee_mint: if swap.fee_on_input {
                gives.mint
            } else {
                receives.mint
            },
            walk_steps: None,
        })
    }
}

impl Pool for DammV2Pool {
    fn info(&self) -> &'static Info {
        &INFO
    }

    /// Kernel 3 in its position form: the pool's price (offset 456) and
    /// liquidity (360), its range (424 and 440) and what it tracks of the
    /// output (680 for token a, 688 for token b); the fee a numerator over
    /// 10⁹, from the input or the output as the pool's mode says. Only for
    /// a pool on one position, with the tracked amounts, of two mints of
    /// the token program, whose fee stands: no dynamic fee, no fee that
    /// moves with the price or the size of a swap, and the same a day
    /// later. The side the fee is taken on is held to the module's own
    /// quotes.
    fn jit(&self, input: &Address, accounts: &dyn Accounts, clock: &Clock) -> Option<JitReads> {
        use crate::accounts::{BaseFeeMode, CollectFeeMode, Layout};
        let a_to_b = self.a_to_b(input).ok()?;
        let (s, t) = (&self.state, &self.terms);
        if s.dynamic_fee.is_some()
            || t.layout != Layout::TrackedAmounts
            || t.collect == CollectFeeMode::Compounding
            || !matches!(
                t.base_fee,
                BaseFeeMode::TimeLinear | BaseFeeMode::TimeExponential
            )
            || self.a.token_program != dad_token::address::TOKEN_PROGRAM
            || self.b.token_program != dad_token::address::TOKEN_PROGRAM
        {
            return None;
        }
        let fee = self.fee_numerator(input, clock).ok()??;
        let later = Clock {
            slot: clock.slot + 216_000,
            unix_timestamp: clock.unix_timestamp + 86_400,
            epoch: clock.epoch,
        };
        if self.fee_numerator(input, &later).ok()?? != fee {
            return None;
        }
        // Token b in pays its fee on the input where the pool takes it in b.
        let on_input = t.collect == CollectFeeMode::OnlyB && !a_to_b;
        let fee32 = u32::try_from(fee).ok()?;
        let position = dad_num::cl::Position {
            sqrt_price: s.sqrt_price,
            liquidity: s.liquidity,
            fee_numerator: fee,
            fee_on_input: on_input,
            a_to_b,
            min: s.sqrt_min_price,
            max: s.sqrt_max_price,
            tracked_out: if a_to_b {
                s.token_b_amount
            } else {
                s.token_a_amount
            },
        };
        // The module's quotes and the kernel's agree on a ladder, or the
        // pool is no candidate.
        let out_tracked = if a_to_b {
            s.token_b_amount
        } else {
            s.token_a_amount
        };
        for amount in [
            out_tracked / 1_000_000,
            out_tracked / 10_000,
            out_tracked / 100,
        ]
        .into_iter()
        .filter(|a| *a > 0)
        {
            let module = self
                .quote(&Query {
                    accounts,
                    clock,
                    input: *input,
                    amount,
                    mode: Mode::ExactIn,
                    walk: Walk::WIDEST,
                })
                .ok()
                .map(|q| q.amount);
            if module.is_some() && module != dad_num::cl::position_exact_in(&position, amount) {
                return None;
            }
        }
        let read = |off: u16| JitRead {
            account: self.key,
            neg: false,
            off,
            signed: false,
        };
        Some(JitReads {
            bins: None,
            fee_in_ppm: if on_input { fee32 } else { 0 },
            fee_out_ppm: if on_input { 0 } else { fee32 },
            input: Vec::new(),
            output: Vec::new(),
            curve: None,
            cl: Some(JitCl {
                sqrt_price: read(456),
                liquidity: read(360),
                a_to_b,
                lower: s.sqrt_min_price,
                upper: s.sqrt_max_price,
                tracked_out: Some(read(if a_to_b { 688 } else { 680 })),
                crossings: Vec::new(),
            }),
        })
    }

    fn key(&self) -> Address {
        self.key
    }

    /// Token a is the base and token b the quote, as the pool orders
    /// them.
    fn pair(&self) -> Pair {
        Pair {
            base: self.a,
            quote: self.b,
        }
    }

    /// Both mints, and nothing else: the pool's own account says the
    /// rest. A quote reads again each mint that can come to stop or tax a
    /// transfer, and a leg declares each transfer and each look of the
    /// program by the mint as the pool read it when it was opened: a pool
    /// is to be opened again when a mint is written.
    fn reads(&self, _input: &Address, _walk: Walk, _accounts: &dyn Accounts) -> Vec<Address> {
        vec![self.a.mint, self.b.mint]
    }

    fn touch(&self, _base_in: bool, _amount: u64) -> u64 {
        let state = &self.state;
        (state.sqrt_price as u64)
            ^ (state.liquidity as u64)
            ^ state.activation_point
            ^ self.standing.touch()
            ^ u64::from(self.a_watched)
            ^ u64::from(self.a.mint.as_array()[0])
            ^ u64::from(self.a.mint.as_array()[31])
            ^ u64::from(self.b.mint.as_array()[0])
            ^ u64::from(self.b.mint.as_array()[31])
    }

    fn quote(&self, q: &Query<'_>) -> Result<Quoted, Refusal> {
        self.priced(q)
    }

    fn at_spot(&self, q: &Query<'_>) -> Result<u64, Refusal> {
        self.spot(q)
    }

    /// The pool as its account is now ([`DammV2Pool`]).
    fn reopen(&self, accounts: &dyn Accounts) -> Option<Result<Arc<dyn Pool>, Refusal>> {
        Some(DammV2Pool::at(self.key, accounts).map(|pool| Arc::new(pool) as Arc<dyn Pool>))
    }

    /// What each mint a quote reads withholds; nothing on a pool whose
    /// quotes read none.
    fn work_out(&mut self, accounts: &dyn Accounts) {
        self.worked = Worked::NONE;
        if self.a_watched || self.b_watched {
            self.worked = Worked::out(accounts, |accounts| {
                Box::new([
                    Self::transfer_fee(accounts, &self.a, self.a_watched),
                    Self::transfer_fee(accounts, &self.b, self.b_watched),
                ])
            });
        }
    }

    /// What its mints withhold, where a quote reads one.
    fn prepared_bytes(&self) -> u64 {
        let fees = self
            .worked
            .value()
            .map(|fees| std::mem::size_of_val(&**fees));
        fees.unwrap_or(0) as u64
    }

    fn leg(&self, req: &LegReq, accounts: &dyn Accounts, clock: &Clock) -> Result<Leg, Decline> {
        let a_to_b = if req.input == self.a.mint && req.output == self.b.mint {
            true
        } else if req.input == self.b.mint && req.output == self.a.mint {
            false
        } else {
            return Err(Decline::Layout("the mints are not the pool's"));
        };
        // A swap with no quote has no leg: on a pool that is disabled or
        // not open yet, and inside the rate limiter's window.
        if price::fee_numerator(&self.state, &self.terms, a_to_b, clock)?.is_none() {
            return Err(Decline::Layout(price::RATE_LIMITED));
        }
        let units = self.units_now(accounts)?;
        let (gives, receives) = if a_to_b {
            (&self.a, &self.b)
        } else {
            (&self.b, &self.a)
        };
        // The only addresses a leg derives: the wallets' two token
        // accounts.
        let no_address = Decline::Layout("an address of the swap cannot be derived");
        let source =
            pda::ata(&req.trader, &gives.token_program, &gives.mint).ok_or(no_address.clone())?;
        let destination =
            pda::ata(&req.recipient, &receives.token_program, &receives.mint).ok_or(no_address)?;
        // The limit is the request's own, zero included: the program takes
        // a minimum of zero.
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
        let swap = trade::swap2(
            &trade::Accounts {
                pool: self.key,
                trader: req.trader,
                input_token_account: source,
                output_token_account: destination,
                token_a_vault: self.state.token_a_vault,
                token_b_vault: self.state.token_b_vault,
                token_a_mint: self.a.mint,
                token_b_mint: self.b.mint,
                token_a_program: self.a.token_program,
                token_b_program: self.b.token_program,
            },
            amounts,
        );
        let needs = |address: Address, owner: Address, side: &Side| TokenAccount {
            address,
            owner,
            mint: side.mint,
            token_program: side.token_program,
        };
        Ok(Leg {
            swap,
            // A pinned output goes verbatim: its first amount is the
            // output wanted.
            amount_in_at: match req.mode {
                Mode::ExactIn => Some(trade::FIRST_AMOUNT_AT),
                Mode::ExactOut => None,
            },
            source,
            destination,
            input_token_program: gives.token_program,
            output_token_program: receives.token_program,
            before: Vec::new(),
            token_accounts: vec![
                needs(source, req.trader, gives),
                needs(destination, req.recipient, receives),
            ],
            // A swap creates nothing and extends nothing.
            payer_rent: 0,
            rent_ahead: 0,
            compute_units: self.compute_units(a_to_b, &units),
        })
    }
}
