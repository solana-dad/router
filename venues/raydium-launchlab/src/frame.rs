//! **A curve in a pool frame**: the shapes of its state, its fees and its
//! closure as a feed publishes them, and a curve opened from them.
//!
//! A feed names this venue by the module's label, `RaydiumLaunchpad`.
//!
//! A reader that follows a curve's frames quotes and builds on it without
//! reading its account again at every trade: the frame's state is what a
//! trade moves of it (the real and virtual reserves, what it sells, its
//! status). It holds what every quote of the curve reads besides: its
//! global config and its platform's, and its two mints. What the frames do
//! not carry, the curve opened from them takes from the curve's account of
//! any moment ([`PoolState`]): its creator, its supply, the quote it
//! raises, its migration and its vesting, none of which a trade moves.
//! The protocol's and the platform's fees the curve holds are the copy's:
//! a quote does not read them, and the curve a swap leaves
//! ([`LaunchLabPool::after`]) counts what it adds to them on the copy's.
//!
//! **The closure as its parts are** ([`TypedClosure`]): a reader that has
//! the closure's keys as addresses opens the curve from them
//! ([`LaunchLabPool::from_typed_frame`]); [`LaunchLabPool::from_frame`] is
//! that, on the closure's text.
//!
//! **A curve from its creation** ([`LaunchLabPool::created`]): the call
//! that made a curve, `initialize`, `initialize_v2` or
//! `initialize_with_token_2022`, names its keys and states its curve, its
//! vesting and its coin's fee; the program derives the curve's account
//! from them ([`Created::of_initialize`]). The curve opened from it reads
//! neither its own account nor a coin the call shows withholds nothing.

use dad_frame::{Atoms, Canon, ClosureError, Parts};
use dad_token::address::{TOKEN_2022_PROGRAM, TOKEN_PROGRAM};
use dad_venue::{Accounts, Address, Refusal};
use serde::{Deserialize, Serialize};

use crate::accounts::{PoolState, Vesting};
use crate::decode::discriminator;
use crate::pool::Mints;
use crate::LaunchLabPool;
use crate::INFO;

/// The parts of this venue's frames.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RaydiumLaunchLabFrame {}

impl Parts for RaydiumLaunchLabFrame {
    /// The feed's spelling of the venue: the module's label.
    const VENUE: &'static str = INFO.label;
    type State = State;
    type Pre = Pre;
    type Fees = Fees;
    type Closure = Closure;
}

/// The curve after an instruction.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct State {
    pub real_base: Atoms,
    pub real_quote: Atoms,
    pub virtual_base: Atoms,
    pub virtual_quote: Atoms,
    pub total_base_sell: Atoms,
    /// The curve's status as its account numbers it.
    pub pool_status: u8,
}

impl State {
    /// The curve's account of another moment, at this state.
    pub fn over(&self, account: &PoolState) -> PoolState {
        PoolState {
            real_base: self.real_base.0,
            real_quote: self.real_quote.0,
            virtual_base: self.virtual_base.0,
            virtual_quote: self.virtual_quote.0,
            total_base_sell: self.total_base_sell.0,
            status: self.pool_status,
            ..*account
        }
    }
}

/// The real reserves before the instruction, from its `TradeEvent`.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Pre {
    pub real_base: Atoms,
    pub real_quote: Atoms,
}

/// The four fees a trade was charged, in the quote.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Fees {
    pub protocol_fee: Atoms,
    pub platform_fee: Atoms,
    pub creator_fee: Atoms,
    pub share_fee: Atoms,
}

/// What of a curve does not move with trading. The two fee recipients are
/// the token accounts the platform's fee and the creator's were paid into
/// by the trade the frame is of: a short form of the instruction does not
/// name them, and then they are absent and named in `missing`. The program
/// takes any token account of the quote its fee authority holds there, and
/// trades on mainnet name others than the ones derived from the platform
/// and the creator (`2FsMc4Nt…` beside `BAngq8b7…`, of one authority): a
/// curve's leg names the derived ones, whatever a closure says.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Closure {
    pub global_config: String,
    pub platform_config: String,
    pub base_mint: String,
    pub quote_mint: String,
    pub base_vault: String,
    pub quote_vault: String,
    pub base_token_program: String,
    pub quote_token_program: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub platform_fee_recipient: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub creator_fee_recipient: Option<String>,
    pub base_decimals: u8,
    pub quote_decimals: u8,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub missing: Vec<String>,
}

impl Closure {
    /// **`closureHash`** of this closure for the curve at `pool`: its
    /// fields in this order, keys as their bytes, decimals as one byte
    /// each. [`ClosureError::Incomplete`] for a closure that lacks a fee
    /// recipient: its hash is `null`.
    pub fn hash(&self, pool: &str) -> Result<String, ClosureError> {
        let (Some(platform), Some(creator)) =
            (&self.platform_fee_recipient, &self.creator_fee_recipient)
        else {
            return Err(ClosureError::Incomplete);
        };
        if !self.missing.is_empty() {
            return Err(ClosureError::Incomplete);
        }
        let mut canon = Canon::new();
        canon.key("globalConfig", &self.global_config)?;
        canon.key("platformConfig", &self.platform_config)?;
        canon.key("baseMint", &self.base_mint)?;
        canon.key("quoteMint", &self.quote_mint)?;
        canon.key("baseVault", &self.base_vault)?;
        canon.key("quoteVault", &self.quote_vault)?;
        canon.key("baseTokenProgram", &self.base_token_program)?;
        canon.key("quoteTokenProgram", &self.quote_token_program)?;
        canon.key("platformFeeRecipient", platform)?;
        canon.key("creatorFeeRecipient", creator)?;
        canon.byte(self.base_decimals);
        canon.byte(self.quote_decimals);
        dad_frame::closure_hash(INFO.id, pool, &canon)
    }
}

fn key(text: &str, what: &'static str) -> Result<Address, Refusal> {
    text.parse().map_err(|_| Refusal::Degenerate(what))
}

const ANOTHER_CURVE: Refusal = Refusal::Degenerate("the closure is not the curve's account's");

/// **A closure as its parts are**: the keys of a [`Closure`] as
/// addresses, its decimals as they are, a fee recipient it lacks `None`.
/// What a reader that reads the keys off a transaction has, and what a
/// curve is opened from without reading a key from its text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TypedClosure {
    pub global_config: Address,
    pub platform_config: Address,
    pub base_mint: Address,
    pub quote_mint: Address,
    pub base_vault: Address,
    pub quote_vault: Address,
    pub base_token_program: Address,
    pub quote_token_program: Address,
    pub platform_fee_recipient: Option<Address>,
    pub creator_fee_recipient: Option<Address>,
    pub base_decimals: u8,
    pub quote_decimals: u8,
}

impl Closure {
    /// The closure as its parts are. A key that does not read is
    /// [`Refusal::Degenerate`].
    pub fn typed(&self) -> Result<TypedClosure, Refusal> {
        let read = |text: &str| key(text, "a key of the closure does not read");
        let program = |text: &str| key(text, "a token program of the closure does not read");
        let recipient = |text: &Option<String>| text.as_deref().map(read).transpose();
        Ok(TypedClosure {
            global_config: read(&self.global_config)?,
            platform_config: read(&self.platform_config)?,
            base_mint: read(&self.base_mint)?,
            quote_mint: read(&self.quote_mint)?,
            base_vault: read(&self.base_vault)?,
            quote_vault: read(&self.quote_vault)?,
            base_token_program: program(&self.base_token_program)?,
            quote_token_program: program(&self.quote_token_program)?,
            platform_fee_recipient: recipient(&self.platform_fee_recipient)?,
            creator_fee_recipient: recipient(&self.creator_fee_recipient)?,
            base_decimals: self.base_decimals,
            quote_decimals: self.quote_decimals,
        })
    }
}

/// **What a call that made a curve says of it**: the curve's account as
/// the program writes it ([`Created::account`]), its token programs, and
/// whether the call shows its coin withholds nothing on a transfer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Created {
    pub account: PoolState,
    /// The coin's token program, then the quote's.
    pub programs: [Address; 2],
    /// The call made the coin with no transfer fee: an `initialize` or an
    /// `initialize_v2`, whose coin is of SPL Token, or an
    /// `initialize_with_token_2022` that gave it no fee.
    pub base_untaxed: bool,
}

/// The fields of a call's data, read in turn: `None` past its end.
struct Fields<'a>(&'a [u8]);

impl<'a> Fields<'a> {
    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let (head, rest) = (self.0.get(..n)?, self.0.get(n..)?);
        self.0 = rest;
        Some(head)
    }

    fn u8(&mut self) -> Option<u8> {
        Some(self.take(1)?[0])
    }

    fn u64(&mut self) -> Option<u64> {
        Some(u64::from_le_bytes(self.take(8)?.try_into().ok()?))
    }

    /// A text: its length, then its bytes, past which it reads.
    fn text(&mut self) -> Option<()> {
        let len = u32::from_le_bytes(self.take(4)?.try_into().ok()?);
        self.take(usize::try_from(len).ok()?).map(|_| ())
    }
}

impl Created {
    /// **The curve a call made, from its data and its accounts in order**,
    /// with the quote's decimals (the call names the quote's mint, not its
    /// decimals): `[payer, creator, global config, platform config,
    /// authority, curve, coin's mint, quote's mint, coin's vault, quote's
    /// vault, …]`, the quote's token program 11th under
    /// `initialize_with_token_2022` (the coin's is Token-2022) and 12th
    /// under the two others (the coin's 11th). The curve's address and its
    /// closure, its fee recipients not named; `None` for another call, one
    /// with fewer accounts, data that does not read whole, or a curve
    /// that is not a constant product, which this module does not price.
    ///
    /// The account is the one the program writes: the virtual reserves it
    /// derives from the supply, what the curve sells and raises and what
    /// is locked ([`opening`]), nothing real yet, nothing owed, the vesting
    /// not started.
    pub fn of_initialize(
        data: &[u8],
        accounts: &[Address],
        quote_decimals: u8,
    ) -> Option<(Address, TypedClosure, Created)> {
        let disc: [u8; 8] = data.get(..8)?.try_into().ok()?;
        let (t22, amm_fee_on) = match disc {
            discriminator::INITIALIZE => (false, false),
            discriminator::INITIALIZE_V2 => (false, true),
            discriminator::INITIALIZE_WITH_TOKEN_2022 => (true, true),
            _ => return None,
        };
        let at = |i: usize| accounts.get(i).copied();
        let programs = if t22 {
            [TOKEN_2022_PROGRAM, at(11)?]
        } else {
            [at(11)?, at(12)?]
        };
        let mut f = Fields(&data[8..]);
        let base_decimals = f.u8()?;
        f.text()?;
        f.text()?;
        f.text()?;
        // The curve: a constant product, its supply, what it sells, what it
        // raises and where it migrates.
        if f.u8()? != 0 {
            return None;
        }
        let (supply, sell, raise, migrate_type) = (f.u64()?, f.u64()?, f.u64()?, f.u8()?);
        let (locked, cliff, unlock) = (f.u64()?, f.u64()?, f.u64()?);
        if amm_fee_on {
            f.u8()?;
        }
        let base_untaxed = if t22 {
            // The coin's transfer fee: none, or its rate and its most.
            f.u8()? == 0
        } else {
            programs[0] == TOKEN_PROGRAM
        };
        let (virtual_base, virtual_quote) = opening(supply, sell, raise, locked)?;
        let pool = at(5)?;
        let closure = TypedClosure {
            global_config: at(2)?,
            platform_config: at(3)?,
            base_mint: at(6)?,
            quote_mint: at(7)?,
            base_vault: at(8)?,
            quote_vault: at(9)?,
            base_token_program: programs[0],
            quote_token_program: programs[1],
            platform_fee_recipient: None,
            creator_fee_recipient: None,
            base_decimals,
            quote_decimals,
        };
        let account = PoolState {
            status: 0,
            base_decimals,
            quote_decimals,
            migrate_type,
            supply,
            total_base_sell: sell,
            virtual_base,
            virtual_quote,
            real_base: 0,
            real_quote: 0,
            total_quote_fund_raising: raise,
            quote_protocol_fee: 0,
            platform_fee: 0,
            migrate_fee: 0,
            vesting: Vesting {
                total_locked_amount: locked,
                cliff_period: cliff,
                unlock_period: unlock,
                start_time: 0,
                allocated_share_amount: 0,
            },
            global_config: closure.global_config,
            platform_config: closure.platform_config,
            base_mint: closure.base_mint,
            quote_mint: closure.quote_mint,
            base_vault: closure.base_vault,
            quote_vault: closure.quote_vault,
            creator: at(1)?,
            token_program_flag: u8::from(programs[0] == TOKEN_2022_PROGRAM)
                | u8::from(programs[1] == TOKEN_2022_PROGRAM) << 1,
        };
        Some((
            pool,
            closure,
            Created {
                account,
                programs,
                base_untaxed,
            },
        ))
    }
}

/// **The virtual reserves a constant product opens with**, as the program
/// derives them: selling all of `sell` of the `supply` raises `raise`,
/// and what is neither sold nor `locked` migrates at the last price.
/// `None` outside what the program accepts.
pub fn opening(supply: u64, sell: u64, raise: u64, locked: u64) -> Option<(u64, u64)> {
    let (supply, sell, raise) = (u128::from(supply), u128::from(sell), u128::from(raise));
    let rest = supply.checked_sub(sell)?.checked_sub(u128::from(locked))?;
    if sell == 0 || rest == 0 || raise == 0 {
        return None;
    }
    let numerator = dad_num::mul_div_floor(raise.checked_mul(sell)?, sell, rest)?;
    let denominator = (raise.checked_mul(sell)? / rest).checked_sub(raise)?;
    if denominator == 0 {
        return None;
    }
    let virtual_base = numerator / denominator;
    let virtual_quote = raise.checked_mul(raise)? / denominator;
    if virtual_quote == 0 || virtual_base <= sell {
        return None;
    }
    Some((
        u64::try_from(virtual_base).ok()?,
        u64::try_from(virtual_quote).ok()?,
    ))
}

impl LaunchLabPool {
    /// **A curve from its frames**: the closure of the curve at `pool`, its
    /// last state, the curve's account of any moment for what the frames
    /// do not carry, and its configs and mints as `accounts` hold them,
    /// which it reads as a curve opened from its account does.
    ///
    /// The account must be the closure's curve: the same configs, mints and
    /// vaults, and the token programs its mints'. The fee recipients the
    /// closure names are not held to it ([`Closure`]). At the curve's next
    /// frame, [`LaunchLabPool::with_state`] moves the same curve to the new
    /// state.
    pub fn from_frame(
        pool: Address,
        closure: &Closure,
        state: &State,
        account: &PoolState,
        accounts: &dyn Accounts,
    ) -> Result<LaunchLabPool, Refusal> {
        Self::from_typed_frame(pool, &closure.typed()?, state, account, accounts)
    }

    /// [`LaunchLabPool::from_frame`] on a closure as its parts are.
    pub fn from_typed_frame(
        pool: Address,
        closure: &TypedClosure,
        state: &State,
        account: &PoolState,
        accounts: &dyn Accounts,
    ) -> Result<LaunchLabPool, Refusal> {
        let named = [
            (closure.global_config, account.global_config),
            (closure.platform_config, account.platform_config),
            (closure.base_mint, account.base_mint),
            (closure.quote_mint, account.quote_mint),
            (closure.base_vault, account.base_vault),
            (closure.quote_vault, account.quote_vault),
        ];
        if named.iter().any(|(named, held)| named != held) {
            return Err(ANOTHER_CURVE);
        }
        let curve = LaunchLabPool::opened(pool, state.over(account), accounts)?;
        let (base, quote) = curve.pair_sides();
        if closure.base_token_program != base || closure.quote_token_program != quote {
            return Err(ANOTHER_CURVE);
        }
        Ok(curve)
    }

    /// **The curve at `pool` from the call that made it**
    /// ([`Created::of_initialize`]), its configs as `accounts` hold them.
    /// Its own account is not read: it is the one the call wrote, before
    /// any trade. A coin the call shows withholds nothing is not read; a
    /// coin under Token-2022 with a fee, and a quote under Token-2022, are
    /// read at every quote. A leg reads each mint under Token-2022 for
    /// what its transfers are declared at.
    pub fn created(
        pool: Address,
        created: &Created,
        accounts: &dyn Accounts,
    ) -> Result<LaunchLabPool, Refusal> {
        LaunchLabPool::opened_shown(
            pool,
            created.account,
            Mints::Shown {
                programs: created.programs,
                base_untaxed: created.base_untaxed,
            },
            accounts,
        )
    }

    /// **The same curve at another state of its frames.** Nothing is read
    /// again: this is what a reader does at every frame of a curve it has
    /// opened.
    pub fn with_state(&self, state: &State) -> LaunchLabPool {
        self.at_state(state.over(self.state()))
    }
}
