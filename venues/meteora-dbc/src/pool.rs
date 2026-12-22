//! **A curve, opened**: what its account and its config said when it was
//! written. A quote prices on them and reads nothing else but a mint that
//! can stop or tax a transfer, and the curve's vault of the coin for the
//! buy that completes it, once for a state that stands
//! ([`Pool::work_out`]); a leg derives the wallet's two token accounts
//! and nothing of the curve's, which names its own vaults.

use std::sync::Arc;

use dad_token::address::TOKEN_PROGRAM;
use dad_token::ceiling::{self, MintBytes};
use dad_token::fee::TransferFeeConfig;
use dad_token::mint::MintOf;
use dad_token::{compute, mint as token_mint, pda};
use dad_venue::{
    Accounts, Address, After, Clock, Decline, Info, Leg, LegReq, Mode, Pair, Pool, Query, Quoted,
    Reading, Refusal, Side, TokenAccount, Walk, Worked,
};

use crate::accounts::{BaseFeeMode, MigrationOption, PoolConfig, Terms, VirtualPool};
use crate::price::{BaseFee, Priced, Swap};
use crate::program::{self, PROGRAM};
use crate::trade::{self, Amounts};
use crate::INFO;

/// **What a swap is declared at**: a model of what its instruction
/// burns, each number the most measured on the recorded curves and on
/// written states, with what it grows with counted and not allowed for
/// ([`DbcPool::compute_units`]).
///
/// A buy priced on one segment of a curve of two mints of the token
/// program, at a flat fee, with its input pinned and with its output
/// pinned; what each further segment adds; and what each segment the
/// program's loop passes over under the price adds.
const BUY_COMPUTE_UNITS: u32 = 33_420;
const BUY_PINNED_OUTPUT_COMPUTE_UNITS: u32 = 34_420;
const BUY_SEGMENT_COMPUTE_UNITS: u32 = 3_650;
const PASSED_SEGMENT_COMPUTE_UNITS: u32 = 45;
/// A sale with its input pinned: on the stretch under the curve's lowest
/// point alone; on one segment above a point; what each further segment
/// adds, and what that stretch adds after them.
const SELL_UNDER_COMPUTE_UNITS: u32 = 31_990;
const SELL_COMPUTE_UNITS: u32 = 33_750;
const SELL_SEGMENT_COMPUTE_UNITS: u32 = 2_660;
const SELL_UNDER_AFTER_COMPUTE_UNITS: u32 = 480;
/// A sale with its output pinned, on one segment: the stretch under the
/// lowest point costs it what a segment does.
const SELL_PINNED_OUTPUT_COMPUTE_UNITS: u32 = 33_200;
/// The segments a config can hold past the sixteen the numbers above
/// were measured with: the program's loop looks at each.
const MEASURED_SEGMENTS: usize = 16;
/// What the mode of a partial fill adds, and what a sale adds that is
/// stopped at the start price, where the program works out what of the
/// input the last stretch took.
const PARTIAL_FILL_COMPUTE_UNITS: u32 = 10;
const SELL_STOPPED_COMPUTE_UNITS: u32 = 2_300;
/// What the buy that completes the curve adds: the vault read again, the
/// event, and for a partial fill the input worked back from what the
/// curve took. A buy completes the curve when what the curve tracks of
/// the quote reaches the threshold, wherever its price is: the most was
/// measured on a buy that completes it with the price still inside the
/// last segment, which what a curve tracks above what its segments hold
/// lets a buy do.
const COMPLETION_COMPUTE_UNITS: u32 = 3_270;
/// What a schedule that reduces by a share adds, each time the fee is
/// computed: the program's power.
const EXPONENTIAL_COMPUTE_UNITS: u32 = 2_300;
/// What a dynamic fee adds, and what it adds where the fee is computed
/// again.
const DYNAMIC_FEE_COMPUTE_UNITS: u32 = 3_200;
const DYNAMIC_FEE_AGAIN_COMPUTE_UNITS: u32 = 400;
/// What a buy inside the rate limiter's window adds: the instructions
/// sysvar read and the tiers summed; what it adds where the fee is found
/// from what the input leaves; and the square root, where that takes
/// one.
const RATE_LIMITER_COMPUTE_UNITS: u32 = 8_000;
const RATE_LIMITER_INVERSE_COMPUTE_UNITS: u32 = 4_000;
const RATE_LIMITER_ROOT_COMPUTE_UNITS: u32 = 26_000;
/// What a mint under Token-2022 adds: the program and the token program
/// read its extensions, each one and each byte of them.
const TOKEN_2022_COMPUTE_UNITS: u32 = 2_950;
const TOKEN_2022_EXTENSION_COMPUTE_UNITS: u32 = 345;
const TOKEN_2022_BYTES_A_COMPUTE_UNIT: u32 = 12;
/// What a mint that withholds a transfer fee adds on top.
const TRANSFER_FEE_COMPUTE_UNITS: u32 = 1_600;
/// The wallets' token accounts a swap reads and moves tokens from and to:
/// the trader's of the input and the recipient's of the output. Each is
/// declared at the costliest state its owner can leave it in, on the one
/// transfer from it and the one to the other
/// ([`dad_token::compute::own_units`]), and what the program reads more
/// of it ([`dad_token::compute::OWN_READ_UNITS`]).
const WALLETS_READ: u32 = 2;

/// A curve, opened.
///
/// # What a curve keeps across its states
///
/// Nothing derived: a curve's account names its own vaults, and the
/// program's two fixed accounts are constants. A curve opened again
/// ([`Pool::reopen`]) is the curve opened from what the accounts hold
/// now, and neither derives an address.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DbcPool {
    key: Address,
    state: VirtualPool,
    config: PoolConfig,
    terms: Terms,
    base: Side,
    quote: Side,
    /// Whether a quote reads the mint of each side again: one that can
    /// come to stop or to tax a transfer.
    base_watched: bool,
    quote_watched: bool,
    /// What a swap declares for the two mints, as they were when the
    /// curve was opened. `None` on a curve opened from its creation with a
    /// mint under Token-2022: its leg reads the mint.
    units: Option<MintUnits>,
    /// The vault of the coin as the curve's last frame states it, on a
    /// curve opened from its frames: no quote reads it then. `None` where
    /// the curve was opened from its account, or the frame did not state
    /// it.
    stated_vault: Option<u64>,
    /// What its quotes read, where the caller's accounts stand.
    worked: Worked<Read>,
}

/// **What a swap declares for the curve's two mints.**
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct MintUnits {
    /// What the two mints add to what a swap burns.
    compute: u32,
    /// What a transfer of each side from a wallet's account and to one
    /// burns more at the account's costliest
    /// ([`dad_token::compute::own_units`]).
    base_own: (u32, u32),
    quote_own: (u32, u32),
}

impl MintUnits {
    /// The units of the coin's mint and the quote's, each its bytes and
    /// its token program.
    fn of(base: (&[u8], &Address), quote: (&[u8], &Address)) -> Result<MintUnits, Refusal> {
        // From the account, its one transfer clearing the delegate too.
        let own = |(data, owner): (&[u8], &Address)| -> Result<(u32, u32), Refusal> {
            Ok((
                compute::own_units(data, owner, true)?
                    .saturating_add(compute::cleared_units(owner)),
                compute::own_units(data, owner, false)?,
            ))
        };
        Ok(MintUnits {
            compute: mint_compute_units(base.0, base.1)?
                .saturating_add(mint_compute_units(quote.0, quote.1)?),
            base_own: own(base)?,
            quote_own: own(quote)?,
        })
    }
}

/// **A mint of SPL Token, whichever**: what a swap declares for such a
/// mint is its program's, whatever else its bytes say, so a curve that
/// has not read it declares it on these.
const TOKEN_MINT: [u8; token_mint::MINT_LEN] = {
    let mut mint = [0; token_mint::MINT_LEN];
    // Its `is_initialized`.
    mint[45] = 1;
    mint
};

/// Where a curve's mints are known from.
pub(crate) enum Mints {
    /// Read when the curve is opened.
    Read,
    /// Not read: the token program of each, the coin's first. The program
    /// makes the coin itself, with a transfer fee only where the config
    /// gives it one: a quote reads it then alone. It reads a quote under
    /// Token-2022, and a leg each mint under Token-2022.
    Shown { programs: [Address; 2] },
}

/// What each side's mint withholds, the base's first, as each is refused.
type MintFees = [Result<Option<TransferFeeConfig>, Refusal>; 2];

/// **What a curve's quotes read**, each as it is refused.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Read {
    /// Where a quote reads a mint.
    fees: Option<Box<MintFees>>,
    /// What the vault of the coin holds.
    base_vault: Result<u64, Refusal>,
}

/// What a mint adds to the compute of a swap: nothing under the token
/// program; under Token-2022, by its extensions and their bytes.
fn mint_compute_units(mint: &[u8], owner: &Address) -> Result<u32, Refusal> {
    if *owner == TOKEN_PROGRAM {
        return Ok(0);
    }
    let extensions = token_mint::extensions(mint)?.count();
    let taxed = token_mint::transfer_fee_config(mint)?.is_some();
    // A mint's account is ten megabytes at most.
    let bytes = u32::try_from(mint.len()).unwrap_or(u32::MAX);
    Ok(TOKEN_2022_COMPUTE_UNITS
        .saturating_add(
            TOKEN_2022_EXTENSION_COMPUTE_UNITS
                .saturating_mul(u32::try_from(extensions).unwrap_or(u32::MAX)),
        )
        .saturating_add(bytes / TOKEN_2022_BYTES_A_COMPUTE_UNIT)
        .saturating_add(if taxed { TRANSFER_FEE_COMPUTE_UNITS } else { 0 }))
}

/// What a partial fill does: what it takes of the amount it was given,
/// what it pays, and the fee. The amounts are the trader's.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Filled {
    /// What leaves the trader: all it gave where the curve took it whole,
    /// less where it did not.
    pub amount_in: u64,
    /// What the recipient receives.
    pub amount_out: u64,
    pub fee_amount: u64,
    pub fee_mint: Address,
    /// `true` where the curve took less than it was given.
    pub partial: bool,
}

/// How a swap's amounts are pinned, for the pricing the three share.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Pin {
    Input,
    InputAtMost,
    Output,
}

/// A swap priced at the trader's boundary.
struct Answer {
    /// What leaves the trader.
    paid: u64,
    /// What the recipient receives.
    received: u64,
    fee: u64,
    fee_mint: Address,
    partial: bool,
    /// The curve as the swap leaves it.
    after: VirtualPool,
    /// What the swap's compute grows with.
    burn: Burn,
}

/// What a swap's compute grows with, beside what the curve is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Burn {
    /// The segments the swap is priced on, the stretch under a sale's
    /// lowest point among them where `under`.
    steps: u8,
    under: bool,
    /// Whether the curve took only a part of the input, and whether a
    /// sale was stopped at the start price.
    left: bool,
    stopped: bool,
    /// Whether the swap completes the curve.
    completes: bool,
    /// Whether the rate limiter's fee was found by its square root.
    rooted: bool,
}

impl DbcPool {
    /// **The curve at `key`, from what `accounts` hold of it**: its
    /// account, its config and its two mints. What
    /// [`dad_venue::Venue::open`] opens, as its own type, for a caller
    /// that asks it what the contract does not.
    pub fn at(key: Address, accounts: &dyn Accounts) -> Result<DbcPool, Refusal> {
        let account = accounts.owned(&key, &PROGRAM)?;
        let state = VirtualPool::decode(&account.data)
            .ok_or(Refusal::Degenerate("the account is not a curve"))?;
        Self::opened(key, state, None, accounts)
    }

    /// The curve of `state`, with the vault of its coin as its frames
    /// state it where they do, and its config and mints as `accounts`
    /// hold them.
    pub(crate) fn opened(
        key: Address,
        state: VirtualPool,
        stated_vault: Option<u64>,
        accounts: &dyn Accounts,
    ) -> Result<DbcPool, Refusal> {
        if state.transfer_hook {
            return Err(Refusal::Unsupported(
                "a curve whose coin calls a program on transfer",
            ));
        }
        let config = PoolConfig::decode(&accounts.owned(&state.config, &PROGRAM)?.data)
            .ok_or(Refusal::Degenerate("the curve's config is not a config"))?;
        Ok(DbcPool {
            stated_vault,
            ..Self::new(key, state, config, Mints::Read, accounts)?
        })
    }

    /// The same curve at `state`, a state of its frames over its account,
    /// with the vault of its coin as that frame states it: nothing is read
    /// again.
    pub(crate) fn at_state(&self, state: VirtualPool, stated_vault: Option<u64>) -> DbcPool {
        DbcPool {
            state,
            stated_vault,
            worked: Worked::NONE,
            ..self.clone()
        }
    }

    fn new(
        key: Address,
        state: VirtualPool,
        config: PoolConfig,
        mints: Mints,
        accounts: &dyn Accounts,
    ) -> Result<DbcPool, Refusal> {
        let terms = Terms::of(&config).ok_or(Refusal::Unsupported(
            "a kind of curve this module does not know",
        ))?;
        if state.base_mint == config.quote_mint {
            return Err(Refusal::Degenerate("the curve's two mints are one"));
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
        let (base, quote, units, base_watched, quote_watched) = match mints {
            Mints::Read => {
                let base_mint = accounts.account(&state.base_mint)?;
                let quote_mint = accounts.account(&config.quote_mint)?;
                let (base, quote) = (
                    side(state.base_mint, base_mint.owner)?,
                    side(config.quote_mint, quote_mint.owner)?,
                );
                let units = MintUnits::of(
                    (&base_mint.data, &base_mint.owner),
                    (&quote_mint.data, &quote_mint.owner),
                )?;
                (
                    base,
                    quote,
                    Some(units),
                    token_mint::watched(&base_mint)?,
                    token_mint::watched(&quote_mint)?,
                )
            }
            Mints::Shown { programs } => {
                let (base, quote) = (
                    side(state.base_mint, programs[0])?,
                    side(config.quote_mint, programs[1])?,
                );
                let by_token = programs.map(|p| p == TOKEN_PROGRAM);
                let units = match by_token {
                    [true, true] => Some(MintUnits::of(
                        (&TOKEN_MINT, &TOKEN_PROGRAM),
                        (&TOKEN_MINT, &TOKEN_PROGRAM),
                    )?),
                    _ => None,
                };
                // The coin is the program's: it has a transfer fee where its
                // config gives it one, and no other extension that taxes or
                // stops a transfer.
                (base, quote, units, config.base_transfer_fee, !by_token[1])
            }
        };
        Ok(DbcPool {
            key,
            base,
            quote,
            units,
            base_watched,
            quote_watched,
            state,
            config,
            terms,
            stated_vault: None,
            worked: Worked::NONE,
        })
    }

    /// The curve of `state`, its mints shown, under `config`: nothing is
    /// read.
    pub(crate) fn opened_under(
        key: Address,
        state: VirtualPool,
        config: PoolConfig,
        mints: Mints,
    ) -> Result<DbcPool, Refusal> {
        Self::new(key, state, config, mints, &())
    }

    /// The curve of `state`, its mints shown, with its config as
    /// `accounts` hold it.
    pub(crate) fn opened_shown(
        key: Address,
        state: VirtualPool,
        mints: Mints,
        accounts: &dyn Accounts,
    ) -> Result<DbcPool, Refusal> {
        let config = PoolConfig::decode(&accounts.owned(&state.config, &PROGRAM)?.data)
            .ok_or(Refusal::Degenerate("the curve's config is not a config"))?;
        Self::new(key, state, config, mints, accounts)
    }

    /// What a swap declares for the two mints: as they were read when the
    /// curve was opened, or, on a curve that did not read them, each mint
    /// under Token-2022 as `accounts` hold it now; the coin, which its
    /// config gives no fee, where they do not hold it, at the costliest mint
    /// that moves whole ([`ceiling::WHOLE_MINT`]). One a quote reads at
    /// every call is named.
    fn units_now(&self, accounts: &dyn Accounts) -> Result<MintUnits, Refusal> {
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
        let (base, quote) = (
            held(&self.base, self.base_watched)?,
            held(&self.quote, self.quote_watched)?,
        );
        MintUnits::of(
            (&base, &self.base.token_program),
            (&quote, &self.quote.token_program),
        )
    }

    /// The curve's account, as it was opened.
    pub const fn state(&self) -> &VirtualPool {
        &self.state
    }

    /// The config the curve was made under, as it was opened.
    pub const fn config(&self) -> &PoolConfig {
        &self.config
    }

    /// **The whole fee a swap that gives `input` is charged at `clock`**,
    /// over 10⁹ ([`crate::price::FEE_DENOMINATOR`]): the base fee where its
    /// schedule has brought it, and the variable fee of the accumulator
    /// the curve holds, capped. `Ok(None)` where the fee depends on the
    /// size of the swap: a buy inside the rate limiter's window
    /// ([`DbcPool::fee_numerator_of`]).
    ///
    /// It is taken from the input or from the output as the config says
    /// for that direction, and it is the curve's own: what a mint
    /// withholds on a transfer is not in it.
    pub fn fee_numerator(&self, input: &Address, clock: &Clock) -> Result<Option<u64>, Refusal> {
        let swap = self.swap(input, clock)?;
        match swap.base {
            BaseFee::Flat(_) => Ok(swap.fee_of_included(0)),
            BaseFee::Limited(_) => Ok(None),
        }
    }

    /// **The whole fee of a swap that gives `amount` of `input` to the
    /// pool at `clock`**, over 10⁹: [`DbcPool::fee_numerator`], and inside
    /// the rate limiter's window the fee of a buy of that size. `amount`
    /// is what reaches the pool, its fee included.
    pub fn fee_numerator_of(
        &self,
        input: &Address,
        amount: u64,
        clock: &Clock,
    ) -> Result<u64, Refusal> {
        self.swap(input, clock)?
            .fee_of_included(amount)
            .ok_or(Refusal::Degenerate("the curve's fee does not compute"))
    }

    /// **The pool a complete curve migrates into under the config the
    /// venue publishes for its migration**, and the program it is of: an
    /// address that derives from the config's migration and fee option
    /// and from the two mints, whether the curve is complete or not. The
    /// migration names the other program's config, and the curve's
    /// program takes another one only its own authority may create pools
    /// under, on the option's terms where the option fixes them: a curve
    /// migrated under such a config is at another address
    /// ([`program::migration`]). `None` for a migration this module does
    /// not know.
    pub fn successor(&self) -> Option<(Address, Address)> {
        program::migration::successor(
            MigrationOption::of(self.config.migration_option)?,
            self.config.migration_fee_option,
            &self.state.base_mint,
            &self.config.quote_mint,
        )
    }

    /// **What a swap on this curve is declared at**, by what moves its
    /// burn: the side and what is pinned; the segments it is priced on
    /// and the ones the program's loop passes over; each mint's token
    /// program and extensions; a schedule that reduces by a share, a
    /// dynamic fee and the rate limiter's window; whether the curve takes
    /// only a part of the input; and the completion of the curve.
    fn compute_units(&self, swap: &Swap<'_>, pin: Pin, burn: &Burn, mints: &MintUnits) -> u32 {
        let price = self.state.sqrt_price;
        let live = self
            .config
            .curve
            .iter()
            .take_while(|segment| segment.sqrt_price != 0 && segment.liquidity != 0);
        let (count, passed) = live.fold((0usize, 0u32), |(count, passed), segment| {
            (
                count + 1,
                passed + u32::from(swap.buy && segment.sqrt_price <= price),
            )
        });
        let further = u32::from(burn.steps.saturating_sub(1));
        let mut units = match (swap.buy, pin == Pin::Output) {
            (true, false) => BUY_COMPUTE_UNITS + BUY_SEGMENT_COMPUTE_UNITS * further,
            (true, true) => BUY_PINNED_OUTPUT_COMPUTE_UNITS + BUY_SEGMENT_COMPUTE_UNITS * further,
            (false, false) if burn.under && burn.steps <= 1 => SELL_UNDER_COMPUTE_UNITS,
            (false, false) if burn.under => {
                // The stretch is the last of the steps, and not a segment.
                SELL_COMPUTE_UNITS
                    + SELL_SEGMENT_COMPUTE_UNITS * further.saturating_sub(1)
                    + SELL_UNDER_AFTER_COMPUTE_UNITS
            }
            (false, false) => SELL_COMPUTE_UNITS + SELL_SEGMENT_COMPUTE_UNITS * further,
            (false, true) => {
                SELL_PINNED_OUTPUT_COMPUTE_UNITS + SELL_SEGMENT_COMPUTE_UNITS * further
            }
        };
        units += PASSED_SEGMENT_COMPUTE_UNITS
            * (passed + count.saturating_sub(MEASURED_SEGMENTS) as u32);
        units += mints.compute;
        // The wallets' two accounts at their costliest.
        let (from, to) = if swap.buy {
            (mints.quote_own.0, mints.base_own.1)
        } else {
            (mints.base_own.0, mints.quote_own.1)
        };
        units += from + to + WALLETS_READ * compute::OWN_READ_UNITS;
        // The fee is computed once, and again where a partial fill works
        // the input back from what the curve took of it.
        let again = burn.left && swap.fee_on_input;
        let times = 1 + u32::from(again);
        if self.terms.base_fee == BaseFeeMode::SchedulerExponential
            && self.config.base_fee.second_factor != 0
        {
            units += EXPONENTIAL_COMPUTE_UNITS * times;
        }
        if self.config.dynamic_fee.is_some() {
            units += DYNAMIC_FEE_COMPUTE_UNITS;
            if again {
                units += DYNAMIC_FEE_AGAIN_COMPUTE_UNITS;
            }
        }
        if matches!(swap.base, BaseFee::Limited(_)) {
            units += RATE_LIMITER_COMPUTE_UNITS;
            if again || (pin == Pin::Output && swap.fee_on_input) {
                units += RATE_LIMITER_INVERSE_COMPUTE_UNITS;
            }
            if burn.rooted {
                units += RATE_LIMITER_ROOT_COMPUTE_UNITS;
            }
        }
        if pin == Pin::InputAtMost {
            units += PARTIAL_FILL_COMPUTE_UNITS;
        }
        if burn.stopped {
            units += SELL_STOPPED_COMPUTE_UNITS;
        }
        if burn.completes {
            units += COMPLETION_COMPUTE_UNITS;
        }
        units
    }

    /// What a swap one way is declared at where the curve does not price
    /// it: the most the program can come to before it refuses it, every
    /// segment that way priced on.
    fn most_burn(&self, buy: bool) -> Burn {
        let price = self.state.sqrt_price;
        let live = self
            .config
            .curve
            .iter()
            .take_while(|segment| segment.sqrt_price != 0 && segment.liquidity != 0);
        let steps = if buy {
            live.filter(|segment| segment.sqrt_price > price).count()
        } else {
            live.filter(|segment| segment.sqrt_price < price).count() + 1
        };
        Burn {
            // At most the twenty segments a config holds, and one.
            steps: steps as u8,
            under: !buy,
            left: true,
            stopped: !buy,
            completes: buy,
            rooted: true,
        }
    }

    /// `true` for a buy: the quote goes in.
    fn buys(&self, input: &Address) -> Result<bool, Refusal> {
        if *input == self.quote.mint {
            Ok(true)
        } else if *input == self.base.mint {
            Ok(false)
        } else {
            Err(Refusal::NotThePool)
        }
    }

    fn swap(&self, input: &Address, clock: &Clock) -> Result<Swap<'_>, Refusal> {
        Swap::at(
            &self.state,
            &self.config,
            &self.terms,
            self.buys(input)?,
            clock,
        )
    }

    /// What the mint of the base (`base`) or of the quote withholds on a
    /// transfer, as it was worked out or as it reads
    /// ([`DbcPool::transfer_fee`]).
    fn fee_of(
        &self,
        read: Reading<'_, Read>,
        base: bool,
    ) -> Result<Option<TransferFeeConfig>, Refusal> {
        match read.worked {
            Some(worked) => match &worked.fees {
                Some(fees) => fees[usize::from(!base)].clone(),
                None => Ok(None),
            },
            None if base => Self::transfer_fee(read.accounts, &self.base, self.base_watched),
            None => Self::transfer_fee(read.accounts, &self.quote, self.quote_watched),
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
        token_mint::movable_fee(&mint.data, MintOf::Curve)
    }

    /// The swap of `q`, with its amounts pinned as `pin` says, at the
    /// trader's boundary.
    fn priced(&self, q: &Query<'_>, pin: Pin) -> Result<Answer, Refusal> {
        if q.amount == 0 {
            return Err(Refusal::Degenerate("zero amount"));
        }
        let swap = self.swap(&q.input, q.clock)?;
        let read = self.worked.read(q.accounts);
        let fee_in = self.fee_of(read, !swap.buy)?;
        let fee_out = self.fee_of(read, swap.buy)?;
        let epoch = Some(q.clock.epoch);
        // What a mint withholds is taken on the way in, where the curve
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
        let (priced, paid, received): (Priced, u64, u64) = match pin {
            Pin::Input | Pin::InputAtMost => {
                let arrived = arrives(&fee_in, q.amount)
                    .filter(|arrived| *arrived != 0)
                    .ok_or(Refusal::NoDepth)?;
                let priced = if pin == Pin::Input {
                    swap.exact_in(arrived)
                } else {
                    swap.partial_fill(arrived)
                }
                .ok_or(Refusal::NoDepth)?;
                // A swap taken whole takes what the trader gave; one
                // taken in part, what must be sent for what the curve
                // took to arrive, which is never more.
                let paid = if priced.left == 0 {
                    q.amount
                } else {
                    sent_for(&fee_in, priced.taken)
                        .filter(|paid| *paid <= q.amount)
                        .ok_or(Refusal::NoDepth)?
                };
                let received = arrives(&fee_out, priced.sent).ok_or(Refusal::NoDepth)?;
                (priced, paid, received)
            }
            Pin::Output => {
                let sent = sent_for(&fee_out, q.amount).ok_or(Refusal::NoDepth)?;
                let priced = swap.exact_out(sent).ok_or(Refusal::NoDepth)?;
                let paid = sent_for(&fee_in, priced.taken).ok_or(Refusal::NoDepth)?;
                (priced, paid, q.amount)
            }
        };
        if paid == 0 || received == 0 {
            return Err(Refusal::NoDepth);
        }
        let after = swap.applied(&priced, false).ok_or(Refusal::NoDepth)?;
        // The swap that completes the curve is held to its vault of the
        // coin, which the program reads then and at no other swap.
        // Only a buy completes a curve: a sale lowers what it tracks of
        // the quote.
        let completes = swap.completes(&after);
        let after = if completes {
            let vault = match (self.stated_vault, read.worked) {
                (Some(stated), _) => stated,
                (None, Some(worked)) => worked.base_vault.clone()?,
                (None, None) => dad_token::account::balance(q.accounts, &self.state.base_vault)?,
            };
            let left = vault.checked_sub(priced.sent).ok_or(Refusal::NoDepth)?;
            swap.completed(&after, left).ok_or(Refusal::NoDepth)?
        } else {
            after
        };
        Ok(Answer {
            paid,
            received,
            fee: priced.fee,
            fee_mint: if swap.fee_in_base {
                self.base.mint
            } else {
                self.quote.mint
            },
            partial: priced.left != 0,
            after,
            burn: Burn {
                steps: priced.steps,
                under: priced.tail,
                left: priced.left != 0,
                stopped: priced.stopped,
                completes,
                rooted: priced.rooted,
            },
        })
    }

    /// The curve with another state of its account, and everything else
    /// as it was opened.
    fn with(&self, state: VirtualPool) -> DbcPool {
        DbcPool {
            state,
            // What the swap left in the vault is the vault's to say.
            stated_vault: None,
            ..self.clone()
        }
    }

    /// **The quote of `q`, and the curve as that swap leaves it**, as the
    /// program writes it: what [`Pool::quote_after`] answers, as its own
    /// type. The mints are as they were read when this curve was opened.
    pub fn after(&self, q: &Query<'_>) -> Result<(Quoted, DbcPool), Refusal> {
        let answer = match q.mode {
            Mode::ExactIn => self.priced(q, Pin::Input)?,
            Mode::ExactOut => self.priced(q, Pin::Output)?,
        };
        Ok((
            Quoted {
                amount: match q.mode {
                    Mode::ExactIn => answer.received,
                    Mode::ExactOut => answer.paid,
                },
                fee_amount: answer.fee,
                fee_mint: answer.fee_mint,
                walk_steps: None,
            },
            self.with(answer.after),
        ))
    }

    /// **A partial fill of `q.amount` of `q.input`** (`swap2`, mode 1),
    /// and the curve as it leaves it: the curve takes what it can of the
    /// amount, up to the price it migrates at or down to its start price,
    /// and the rest stays with the trader. `q.mode` is not read. A swap
    /// the curve takes whole is the exact-in swap of the same amount.
    pub fn partial_fill(&self, q: &Query<'_>) -> Result<(Filled, DbcPool), Refusal> {
        let answer = self.priced(q, Pin::InputAtMost)?;
        Ok((
            Filled {
                amount_in: answer.paid,
                amount_out: answer.received,
                fee_amount: answer.fee,
                fee_mint: answer.fee_mint,
                partial: answer.partial,
            },
            self.with(answer.after),
        ))
    }

    /// **The leg of a partial fill** (`swap2`, mode 1): the request's
    /// `amount_in` is the most the trader gives, and its minimum
    /// ([`LegReq::min_out`]) is held to what the curve pays for what it
    /// took. `req.mode` is not read.
    pub fn partial_fill_leg(
        &self,
        req: &LegReq,
        accounts: &dyn Accounts,
        clock: &Clock,
    ) -> Result<Leg, Decline> {
        self.built(
            req,
            accounts,
            clock,
            Amounts::PartialFill {
                amount_in: req.amount_in,
                min_out: req.min_out(),
            },
        )
    }

    fn built(
        &self,
        req: &LegReq,
        accounts: &dyn Accounts,
        clock: &Clock,
        amounts: Amounts,
    ) -> Result<Leg, Decline> {
        let buy = if req.input == self.quote.mint && req.output == self.base.mint {
            true
        } else if req.input == self.base.mint && req.output == self.quote.mint {
            false
        } else {
            return Err(Decline::Layout("the mints are not the curve's"));
        };
        // A swap with no quote has no leg: on a curve that is complete,
        // or not open yet.
        let swap = Swap::at(&self.state, &self.config, &self.terms, buy, clock)?;
        let (gives, receives) = if buy {
            (&self.quote, &self.base)
        } else {
            (&self.base, &self.quote)
        };
        // The only addresses a leg derives: the wallets' two token
        // accounts.
        let no_address = Decline::Layout("an address of the swap cannot be derived");
        let source =
            pda::ata(&req.trader, &gives.token_program, &gives.mint).ok_or(no_address.clone())?;
        let destination =
            pda::ata(&req.recipient, &receives.token_program, &receives.mint).ok_or(no_address)?;
        let swap_ix = trade::swap2(
            &trade::Accounts {
                config: self.state.config,
                pool: self.key,
                trader: req.trader,
                input_token_account: source,
                output_token_account: destination,
                base_vault: self.state.base_vault,
                quote_vault: self.state.quote_vault,
                base_mint: self.base.mint,
                quote_mint: self.quote.mint,
                base_token_program: self.base.token_program,
                quote_token_program: self.quote.token_program,
                referral_token_account: None,
                // Inside the rate limiter's window the program takes a
                // buy only with the sysvar it looks for another swap in.
                instructions_sysvar: matches!(swap.base, BaseFee::Limited(_)),
            },
            amounts,
        );
        // What the swap of the request's own amount is priced on, where
        // the curve prices it; where it does not, the most a swap that
        // way can be: the program walks until it refuses.
        let (pin, amount) = match amounts {
            Amounts::ExactIn { amount_in, .. } => (Pin::Input, amount_in),
            Amounts::PartialFill { amount_in, .. } => (Pin::InputAtMost, amount_in),
            Amounts::ExactOut { amount_out, .. } => (Pin::Output, amount_out),
        };
        let query = Query {
            accounts,
            clock,
            input: req.input,
            amount,
            mode: req.mode,
            walk: req.walk,
        };
        let burn = match self.priced(&query, pin) {
            Ok(answer) => answer.burn,
            Err(_) => self.most_burn(buy),
        };
        let mints = self.units_now(accounts)?;
        let compute_units = self.compute_units(&swap, pin, &burn, &mints);
        let needs = |address: Address, owner: Address, side: &Side| TokenAccount {
            address,
            owner,
            mint: side.mint,
            token_program: side.token_program,
        };
        Ok(Leg {
            swap: swap_ix,
            // A pinned output goes verbatim: its first amount is the
            // output wanted.
            amount_in_at: match amounts {
                Amounts::ExactIn { .. } | Amounts::PartialFill { .. } => {
                    Some(trade::FIRST_AMOUNT_AT)
                }
                Amounts::ExactOut { .. } => None,
            },
            amount_in_mask: None,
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
            compute_units,
        })
    }
}

impl Pool for DbcPool {
    fn info(&self) -> &'static Info {
        &INFO
    }

    fn key(&self) -> Address {
        self.key
    }

    /// The coin is the base and the config's quote mint the quote.
    fn pair(&self) -> Pair {
        Pair {
            base: self.base,
            quote: self.quote,
        }
    }

    /// Each mint that can come to stop or tax a transfer, and for a buy
    /// the curve's vault of the coin, which the buy that completes the
    /// curve is held to. The curve's own account and its config, which
    /// the program writes once, say the rest.
    fn reads(&self, input: &Address, _walk: Walk, _accounts: &dyn Accounts) -> Vec<Address> {
        let mut keys = Vec::new();
        if self.base_watched {
            keys.push(self.base.mint);
        }
        if self.quote_watched {
            keys.push(self.quote.mint);
        }
        if *input == self.quote.mint && self.stated_vault.is_none() {
            keys.push(self.state.base_vault);
        }
        keys
    }

    fn quote(&self, q: &Query<'_>) -> Result<Quoted, Refusal> {
        let answer = match q.mode {
            Mode::ExactIn => self.priced(q, Pin::Input)?,
            Mode::ExactOut => self.priced(q, Pin::Output)?,
        };
        Ok(Quoted {
            amount: match q.mode {
                Mode::ExactIn => answer.received,
                Mode::ExactOut => answer.paid,
            },
            fee_amount: answer.fee,
            fee_mint: answer.fee_mint,
            walk_steps: None,
        })
    }

    /// **What an amount is worth at the curve's price before a swap moves
    /// it**: the curve's rate, its fee at no size taken
    /// ([`Swap::at_spot`]), and what each mint withholds on a transfer as
    /// it is charged at the amount, by the schedule in force at the
    /// clock's epoch, as the quote takes it.
    ///
    /// - [`Mode::ExactIn`]: of `q.amount` sent, what arrives is priced at
    ///   the rate, rounded up, and of what the curve sends for it, what is
    ///   left is the answer. An amount of which nothing arrives is worth
    ///   nothing.
    /// - [`Mode::ExactOut`]: the least the curve can send for `q.amount`
    ///   to be left costs its worth at the rate, rounded down, and the
    ///   answer is the least sent in that leaves the curve that.
    ///
    /// An answer past a u64 at any step is [`u64::MAX`]. It reads the
    /// mints a quote reads and is refused as a quote is for the curve's
    /// state and its mints; never for the amount but zero, and never for
    /// the mode. A way nothing trades at any amount has no depth, nor one
    /// across a mint of which no transfer leaves anything.
    fn at_spot(&self, q: &Query<'_>) -> Result<u64, Refusal> {
        if q.amount == 0 {
            return Err(Refusal::Degenerate("zero amount"));
        }
        let swap = self.swap(&q.input, q.clock)?;
        let read = self.worked.read(q.accounts);
        let fee_in = self.fee_of(read, !swap.buy)?;
        let fee_out = self.fee_of(read, swap.buy)?;
        let epoch = Some(q.clock.epoch);
        // What is left of an amount sent, and the least sent that leaves
        // an amount; the second is none where it is past a u64.
        let left = |fee: &Option<TransferFeeConfig>, sent: u64| match fee {
            Some(fee) => fee.after_fee_at(sent, epoch),
            None => Some(sent),
        };
        let sent_for = |fee: &Option<TransferFeeConfig>, left: u64| match fee {
            Some(fee) => fee.pre_fee_amount_at(left, epoch),
            None => Some(left),
        };
        // A mint that leaves nothing of the largest transfer there is
        // leaves nothing of any: nothing trades across it.
        let trades = |fee: &Option<TransferFeeConfig>| left(fee, u64::MAX) != Some(0);
        if !trades(&fee_in) || !trades(&fee_out) {
            return Err(Refusal::NoDepth);
        }
        let at_rate =
            |amount: u64, exact_in: bool| swap.at_spot(amount, exact_in).ok_or(Refusal::NoDepth);
        match q.mode {
            Mode::ExactIn => {
                let arrived = left(&fee_in, q.amount).ok_or(Refusal::NoDepth)?;
                let sent = at_rate(arrived, true)?;
                // Past a u64 the answer is the most one holds, whatever
                // the mint would withhold of it.
                if sent == u64::MAX {
                    return Ok(sent);
                }
                left(&fee_out, sent).ok_or(Refusal::NoDepth)
            }
            Mode::ExactOut => {
                // The least the curve sends for the amount to be left, and
                // what it costs at the rate: the rate is asked also where
                // that is past a u64, so that where nothing trades the
                // amount is not why.
                let sent = sent_for(&fee_out, q.amount);
                let takes = at_rate(sent.unwrap_or(q.amount), false)?;
                Ok(sent
                    .and_then(|_| sent_for(&fee_in, takes))
                    .unwrap_or(u64::MAX))
            }
        }
    }

    /// The quote, and the curve as the program leaves it
    /// ([`DbcPool::after`]).
    fn quote_after(&self, q: &Query<'_>) -> Option<After> {
        Some(
            self.after(q)
                .map(|(quoted, after)| (quoted, Arc::new(after) as Arc<dyn Pool>)),
        )
    }

    /// The curve as its account is now ([`DbcPool`]).
    fn reopen(&self, accounts: &dyn Accounts) -> Option<Result<Arc<dyn Pool>, Refusal>> {
        Some(DbcPool::at(self.key, accounts).map(|pool| Arc::new(pool) as Arc<dyn Pool>))
    }

    /// What each mint a quote reads withholds, and the vault of the coin,
    /// which the swap that completes the curve is held to.
    fn work_out(&mut self, accounts: &dyn Accounts) {
        self.worked = Worked::out(accounts, |accounts| Read {
            fees: (self.base_watched || self.quote_watched).then(|| {
                Box::new([
                    Self::transfer_fee(accounts, &self.base, self.base_watched),
                    Self::transfer_fee(accounts, &self.quote, self.quote_watched),
                ])
            }),
            base_vault: dad_token::account::balance(accounts, &self.state.base_vault),
        });
    }

    /// What its mints withhold, where a quote reads one.
    fn prepared_bytes(&self) -> u64 {
        let fees = self.worked.value().and_then(|read| read.fees.as_deref());
        fees.map_or(0, |fees| size_of_val(fees) as u64)
    }

    fn leg(&self, req: &LegReq, accounts: &dyn Accounts, clock: &Clock) -> Result<Leg, Decline> {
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
        self.built(req, accounts, clock, amounts)
    }
}
