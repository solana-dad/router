//! **A curve in a pool frame**: the shapes of its state, its fees and its
//! closure as a feed publishes them, and a curve opened from them.
//!
//! A reader that follows a curve's frames quotes and builds on it without
//! reading its account again at every swap: the frame's state is the
//! curve's price and the quote it tracks. It holds what every quote of the
//! curve reads besides: its config, which does not change once created,
//! and its two mints. What the frames do not carry, the curve opened from
//! them takes from the curve's account of any moment ([`VirtualPool`]):
//!
//! - the point its fee schedule counts from, which no swap moves;
//! - the dynamic fee's tracker, which every swap of a config with a
//!   dynamic fee moves: on such a curve the fee is the copy's, and a quote
//!   is exact only on a copy of the curve's last swap;
//! - the base it tracks, which every swap moves and a buy is paid out of:
//!   a buy is held to the copy's;
//! - the fees it holds and its migration, which a quote does not read.
//!
//! The curve's vault of its coin, which the swap that completes the curve
//! reads, is the state's where the transaction shows it at its last touch,
//! and read from the caller's accounts where it does not.
//!
//! **The closure as its parts are** ([`TypedClosure`]): a reader that has
//! the closure's keys as addresses opens the curve from them
//! ([`DbcPool::from_typed_frame`]); [`DbcPool::from_frame`] is that, on the
//! closure's text.
//!
//! **A curve from its creation** ([`DbcPool::created`]): the call that made
//! a curve names its keys, the event the program logged states when it
//! activates, and the transaction what the program minted into its vault;
//! the curve's account is what the program writes from them and its
//! config ([`Created`]). The curve opened from it reads neither its own
//! account nor its coin, which the program makes with a transfer fee only
//! where the config gives it one. A config made in the same transaction
//! is what its call says ([`Created::config_of`]), and the curve opened
//! under it reads nothing ([`DbcPool::created_under`]).

use dad_frame::{Atoms, Big, Canon, ClosureError, Never, Parts};
use dad_venue::{Accounts, Address, Pool, Refusal};
use serde::{Deserialize, Serialize};

use crate::accounts::{
    BaseFee, DynamicFee, Fees as HeldFees, LockedVesting, PoolConfig, Segment, VirtualPool,
    Volatility, SEGMENTS,
};
use crate::decode::{discriminator, Fields, InitializePool};
use crate::pool::Mints;
use crate::price;
use crate::DbcPool;
use crate::INFO;

/// The parts of this venue's frames. A frame of the curve carries no
/// state before.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MeteoraDbcFrame {}

impl Parts for MeteoraDbcFrame {
    const VENUE: &'static str = INFO.name;
    type State = State;
    type Pre = Never;
    type Fees = Fees;
    type Closure = Closure;
}

/// The curve after an instruction: its price, the quote it tracks, and its
/// vault of the coin where the transaction shows it at its last touch.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct State {
    pub sqrt_price: Big,
    pub quote_reserve: Atoms,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_vault: Option<Atoms>,
}

impl State {
    /// The curve's account of another moment, at this state.
    pub fn over(&self, account: &VirtualPool) -> VirtualPool {
        VirtualPool {
            sqrt_price: self.sqrt_price.0,
            quote_reserve: self.quote_reserve.0,
            ..*account
        }
    }
}

/// What a swap was charged.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Fees {
    pub trading_fee: Atoms,
    pub protocol_fee: Atoms,
    pub referral_fee: Atoms,
}

/// What of a curve does not move with trading. A curve whose coin calls a
/// program on transfer trades through its own instruction, which takes
/// the accounts that program's transfers need after its own: these, on
/// that curve alone.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Closure {
    pub config: String,
    pub base_mint: String,
    pub quote_mint: String,
    pub base_vault: String,
    pub quote_vault: String,
    pub base_token_program: String,
    pub quote_token_program: String,
    pub base_decimals: u8,
    pub quote_decimals: u8,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transfer_hook_accounts: Option<Vec<String>>,
}

impl Closure {
    /// **`closureHash`** of this closure for the curve at `pool`: its
    /// fields in this order, keys as their bytes, decimals as one byte
    /// each; then, on a curve whose coin calls a program on transfer
    /// alone, how many accounts that program's transfers need, in one
    /// byte, and each of them.
    pub fn hash(&self, pool: &str) -> Result<String, ClosureError> {
        let mut canon = Canon::new();
        canon.key("config", &self.config)?;
        canon.key("baseMint", &self.base_mint)?;
        canon.key("quoteMint", &self.quote_mint)?;
        canon.key("baseVault", &self.base_vault)?;
        canon.key("quoteVault", &self.quote_vault)?;
        canon.key("baseTokenProgram", &self.base_token_program)?;
        canon.key("quoteTokenProgram", &self.quote_token_program)?;
        canon.byte(self.base_decimals);
        canon.byte(self.quote_decimals);
        if let Some(hook) = &self.transfer_hook_accounts {
            canon.keys("transferHookAccounts", hook)?;
        }
        dad_frame::closure_hash(INFO.id, pool, &canon)
    }
}

fn key(text: &str, what: &'static str) -> Result<Address, Refusal> {
    text.parse().map_err(|_| Refusal::Degenerate(what))
}

const ANOTHER_CURVE: Refusal = Refusal::Degenerate("the closure is not the curve's account's");

/// **A closure as its parts are**: the keys of a [`Closure`] as
/// addresses, its decimals as they are. A curve whose coin calls a program
/// on transfer is not opened ([`DbcPool::from_frame`]): the accounts that
/// program needs are not among the parts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TypedClosure {
    pub config: Address,
    pub base_mint: Address,
    pub quote_mint: Address,
    pub base_vault: Address,
    pub quote_vault: Address,
    pub base_token_program: Address,
    pub quote_token_program: Address,
    pub base_decimals: u8,
    pub quote_decimals: u8,
}

impl Closure {
    /// The closure as its parts are. A key that does not read is
    /// [`Refusal::Degenerate`].
    pub fn typed(&self) -> Result<TypedClosure, Refusal> {
        let read = |text: &str| key(text, "a key of the closure does not read");
        Ok(TypedClosure {
            config: read(&self.config)?,
            base_mint: read(&self.base_mint)?,
            quote_mint: read(&self.quote_mint)?,
            base_vault: read(&self.base_vault)?,
            quote_vault: read(&self.quote_vault)?,
            base_token_program: read(&self.base_token_program)?,
            quote_token_program: read(&self.quote_token_program)?,
            base_decimals: self.base_decimals,
            quote_decimals: self.quote_decimals,
        })
    }
}

/// **What the transaction that made a curve says of it**: the curve's
/// account as the program writes it, before any swap, and its two mints'
/// token programs, the coin's first.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Created {
    pub account: VirtualPool,
    pub programs: [Address; 2],
}

impl Created {
    /// **The curve a call made**: the call's data and its accounts in
    /// order (`initialize_virtual_pool_with_spl_token` or
    /// `..._with_token2022`: `[config, …, creator, coin's mint, quote's
    /// mint, curve, coin's vault, quote's vault, …]`, the quote's token
    /// program and the coin's at 11 and 12 under the first, at 9 and 10
    /// under the second), the `EvtInitializePool` the program logged under
    /// it (its data past the event tag, its discriminator first), and what
    /// the program minted into the coin's vault. The curve's address, its
    /// closure and its creation; `None` for another call or event, one of
    /// another curve, or one that does not read whole.
    ///
    /// The account is the one the program writes: the price the config
    /// starts at, nothing of the quote, what it minted of the coin,
    /// nothing owed, the dynamic fee's tracker at nothing, and the point
    /// the event says it activates at. The price is the config's: the
    /// curve opened from it reads the config ([`DbcPool::created`]).
    pub fn of_initialize(
        data: &[u8],
        accounts: &[Address],
        event: &[u8],
        minted: u64,
        decimals: (u8, u8),
    ) -> Option<(Address, TypedClosure, Created)> {
        let disc: [u8; 8] = data.get(..8)?.try_into().ok()?;
        let at = |i: usize| accounts.get(i).copied();
        let programs = match disc {
            discriminator::INITIALIZE_WITH_SPL_TOKEN => [at(12)?, at(11)?],
            discriminator::INITIALIZE_WITH_TOKEN2022 => [at(10)?, at(9)?],
            _ => return None,
        };
        if event.get(..8)? != discriminator::EVT_INITIALIZE_POOL {
            return None;
        }
        let e = InitializePool::read(&event[8..], false)?;
        let (pool, config, base_mint) = (at(5)?, at(0)?, at(3)?);
        if e.pool != pool || e.config != config || e.base_mint != base_mint {
            return None;
        }
        let closure = TypedClosure {
            config,
            base_mint,
            quote_mint: at(4)?,
            base_vault: at(6)?,
            quote_vault: at(7)?,
            base_token_program: programs[0],
            quote_token_program: programs[1],
            base_decimals: decimals.0,
            quote_decimals: decimals.1,
        };
        let nothing = HeldFees {
            protocol: 0,
            partner: 0,
            creator: 0,
            total_protocol: 0,
            total_trading: 0,
        };
        let account = VirtualPool {
            transfer_hook: false,
            volatility: Volatility {
                last_update_timestamp: 0,
                sqrt_price_reference: 0,
                volatility_accumulator: 0,
                volatility_reference: 0,
            },
            config,
            base_mint,
            base_vault: closure.base_vault,
            quote_vault: closure.quote_vault,
            base_reserve: minted,
            quote_reserve: 0,
            base_fees: nothing,
            quote_fees: nothing,
            // The config's start price, written when the curve is opened.
            sqrt_price: 0,
            activation_point: e.activation_point,
            is_migrated: 0,
            migration_progress: 0,
            has_swap: 0,
        };
        Some((pool, closure, Created { account, programs }))
    }
}

impl Created {
    /// **The config a call made**: the data of a `create_config` or a
    /// `create_config2` and the call's accounts in order (`[config, fee
    /// claimer, leftover receiver, quote's mint, …]`). The config's
    /// address and the config, as far as a swap reads it, as the program
    /// writes it: its parameters as they are, and what the program derives
    /// from them, the price the curve stops at, where the quote it takes up
    /// its segments reaches the threshold
    /// ([`price::migration_sqrt_price`]), and the coin the curve must still
    /// hold at that price for the pool it migrates to
    /// ([`price::migration_base_threshold`]). `None` for another call, or
    /// one that does not read whole.
    ///
    /// A curve made in the same transaction opens on it
    /// ([`DbcPool::created_under`]): no account is read for it.
    pub fn config_of(data: &[u8], accounts: &[Address]) -> Option<(Address, PoolConfig)> {
        let disc: [u8; 8] = data.get(..8)?.try_into().ok()?;
        let second = match disc {
            discriminator::CREATE_CONFIG => false,
            discriminator::CREATE_CONFIG2 => true,
            _ => return None,
        };
        let mut f = Fields::new(&data[8..]);
        let cliff_fee_numerator = f.u64()?;
        let first_factor = f.u16()?;
        let second_factor = f.u64()?;
        let third_factor = f.u64()?;
        let mode = f.u8()?;
        let base_fee = BaseFee {
            cliff_fee_numerator,
            mode,
            first_factor,
            second_factor,
            third_factor,
        };
        let dynamic_fee = if f.flag()? {
            let bin_step = f.u16()?;
            let bin_step_u128 = f.u128()?;
            let filter_period = f.u16()?;
            let decay_period = f.u16()?;
            let reduction_factor = f.u16()?;
            let max_volatility_accumulator = f.u32()?;
            let variable_fee_control = f.u32()?;
            Some(DynamicFee {
                max_volatility_accumulator,
                variable_fee_control,
                bin_step,
                filter_period,
                decay_period,
                reduction_factor,
                bin_step_u128,
            })
        } else {
            None
        };
        let collect_fee_mode = f.u8()?;
        let migration_option = f.u8()?;
        let activation_type = f.u8()?;
        // The token's type and decimals, and the four shares of the
        // liquidity the migration locks.
        f.bytes(6)?;
        let migration_quote_threshold = f.u64()?;
        let sqrt_start_price = f.u128()?;
        let amount_per_period = f.u64()?;
        let cliff_duration_from_migration_time = f.u64()?;
        let frequency = f.u64()?;
        let number_of_period = f.u64()?;
        let cliff_unlock_amount = f.u64()?;
        let migration_fee_option = f.u8()?;
        // The supply before and after the migration, where the config
        // fixes it.
        if f.flag()? {
            f.bytes(16)?;
        }
        let creator_trading_fee_percentage = f.u8()?;
        // Who may update the coin's metadata.
        f.u8()?;
        let migration_fee_percentage = f.u8()?;
        // The creator's part of the migration's share.
        f.u8()?;
        let migrated_collect_fee_mode = f.u8()?;
        // The migrated pool's dynamic fee and its fee, what creating a
        // curve costs, the two shares' vesting of their liquidity, the
        // migrated pool's base fee and its schedule.
        f.bytes(1 + 2 + 8 + 13 + 13 + 1 + 16)?;
        let enable_first_swap_with_min_fee = u8::from(f.flag()?);
        // What the migrated pool compounds, and the padding.
        f.bytes(4)?;
        let points = usize::try_from(f.u32()?).ok()?;
        if points == 0 || points > SEGMENTS {
            return None;
        }
        let mut curve = [Segment {
            sqrt_price: 0,
            liquidity: 0,
        }; SEGMENTS];
        for segment in &mut curve[..points] {
            let sqrt_price = f.u128()?;
            let liquidity = f.u128()?;
            *segment = Segment {
                sqrt_price,
                liquidity,
            };
        }
        // `create_config2`'s transfer fee: its rate, who withholds it, and
        // who holds it after the migration.
        let base_transfer_fee = second && f.flag()?;
        if base_transfer_fee {
            f.bytes(4)?;
        }
        if !f.done() {
            return None;
        }
        let migration_sqrt_price = price::migration_sqrt_price(
            migration_quote_threshold,
            sqrt_start_price,
            &curve[..points],
        )?;
        // The first pool program a curve migrates to is of constant
        // product, and so is the other one where it compounds its fees.
        let constant_product = migration_option == 0 || migrated_collect_fee_mode == 2;
        let migration_base_threshold = price::migration_base_threshold(
            migration_quote_threshold,
            migration_fee_percentage,
            migration_sqrt_price,
            constant_product,
        )?;
        let config = PoolConfig {
            quote_mint: *accounts.get(3)?,
            base_fee,
            dynamic_fee,
            collect_fee_mode,
            migration_option,
            activation_type,
            migration_fee_option,
            creator_trading_fee_percentage,
            migration_quote_threshold,
            migration_base_threshold,
            migration_sqrt_price,
            locked_vesting: LockedVesting {
                amount_per_period,
                cliff_duration_from_migration_time,
                frequency,
                number_of_period,
                cliff_unlock_amount,
            },
            enable_first_swap_with_min_fee,
            sqrt_start_price,
            curve,
            base_transfer_fee,
        };
        Some((*accounts.first()?, config))
    }
}

impl DbcPool {
    /// **The curve at `pool` from the transaction that made it**
    /// ([`Created::of_initialize`]), its config as `accounts` hold it, at
    /// the price the config starts at. Its own account is not read, nor
    /// its vault of the coin, which holds what the program minted. The
    /// coin is not read by a quote where its config gives it no transfer
    /// fee, nor a quote's mint of SPL Token; a quote's mint under
    /// Token-2022 is read at every quote. A leg reads each mint under
    /// Token-2022 for what its transfers are declared at.
    pub fn created(
        pool: Address,
        created: &Created,
        accounts: &dyn Accounts,
    ) -> Result<DbcPool, Refusal> {
        let curve = DbcPool::opened_shown(
            pool,
            created.account,
            Mints::Shown {
                programs: created.programs,
            },
            accounts,
        )?;
        Ok(curve.started(created))
    }

    /// [`DbcPool::created`] under the config at `config` as the same
    /// transaction made it ([`Created::config_of`]): nothing is read.
    pub fn created_under(
        pool: Address,
        created: &Created,
        config: (Address, &PoolConfig),
    ) -> Result<DbcPool, Refusal> {
        if config.0 != created.account.config {
            return Err(Refusal::Degenerate("the config is not the curve's"));
        }
        let curve = DbcPool::opened_under(
            pool,
            created.account,
            *config.1,
            Mints::Shown {
                programs: created.programs,
            },
        )?;
        Ok(curve.started(created))
    }

    /// The curve as `created` left it: at the price its config starts at,
    /// its vault of the coin what the program minted.
    fn started(self, created: &Created) -> DbcPool {
        let account = VirtualPool {
            sqrt_price: self.config().sqrt_start_price,
            ..created.account
        };
        self.at_state(account, Some(created.account.base_reserve))
    }

    /// **A curve from its frames**: the closure of the curve at `pool`, its
    /// last state, the curve's account of any moment for what the frames
    /// do not carry, and its config and mints as `accounts` hold them,
    /// which it reads as a curve opened from its account does.
    ///
    /// The account must be the closure's curve: the same config, coin and
    /// vaults, and the quote and token programs its config's and its
    /// mints'. At the curve's next frame, [`DbcPool::with_state`] moves the
    /// same curve to the new state.
    pub fn from_frame(
        pool: Address,
        closure: &Closure,
        state: &State,
        account: &VirtualPool,
        accounts: &dyn Accounts,
    ) -> Result<DbcPool, Refusal> {
        Self::from_typed_frame(pool, &closure.typed()?, state, account, accounts)
    }

    /// [`DbcPool::from_frame`] on a closure as its parts are.
    pub fn from_typed_frame(
        pool: Address,
        closure: &TypedClosure,
        state: &State,
        account: &VirtualPool,
        accounts: &dyn Accounts,
    ) -> Result<DbcPool, Refusal> {
        let named = [
            (closure.config, account.config),
            (closure.base_mint, account.base_mint),
            (closure.base_vault, account.base_vault),
            (closure.quote_vault, account.quote_vault),
        ];
        if named.iter().any(|(named, held)| named != held) {
            return Err(ANOTHER_CURVE);
        }
        let curve = DbcPool::opened(
            pool,
            state.over(account),
            state.base_vault.map(|vault| vault.0),
            accounts,
        )?;
        let pair = curve.pair();
        let sides = [
            (closure.quote_mint, pair.quote.mint),
            (closure.base_token_program, pair.base.token_program),
            (closure.quote_token_program, pair.quote.token_program),
        ];
        if sides.iter().any(|(named, held)| named != held) {
            return Err(ANOTHER_CURVE);
        }
        Ok(curve)
    }

    /// **The same curve at another state of its frames.** Nothing is read
    /// again: this is what a reader does at every frame of a curve it has
    /// opened.
    pub fn with_state(&self, state: &State) -> DbcPool {
        self.at_state(
            state.over(self.state()),
            state.base_vault.map(|vault| vault.0),
        )
    }
}
