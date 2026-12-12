//! **A pool in a pool frame**: the shapes of its state, its fees and its
//! closure as a feed publishes them, and a pool opened from them.
//!
//! A reader that follows a pool's frames quotes and builds on it without
//! holding its vaults: the frame's state is the reserves a swap is priced
//! on. It holds what every quote of the pool reads besides: its config,
//! whose rates its admin can change, and each of its mints under
//! Token-2022. What the frames do not carry, the pool opened from them
//! takes from the pool's account of any moment ([`PoolState`]): its
//! status, its opening time and its creator fee's switch and side, none of
//! which a swap or a deposit moves. Only the pool's admin moves the status
//! and nobody the rest: a pool opened from a copy of its account older
//! than a change of its status quotes on the status of that copy.
//!
//! What the frames do not say, the pool opened from them does not see: a
//! vault frozen by its mint's freeze authority, which the program stops
//! at. A vault's balance is in the state where the transaction shows it
//! at its last touch; where it is not, the vault is taken to hold the
//! reserve, and the one check a quote makes of it, that the vault can
//! take the input, is made on the reserve, which is never more.
//!
//! **The closure as its parts are** ([`TypedClosure`]): a reader that has
//! the closure's keys as addresses opens the pool from them
//! ([`CpmmPool::from_typed_frame`]); [`CpmmPool::from_frame`] is that, on
//! the closure's text.
//!
//! **A pool from its creation** ([`CpmmPool::created`]): the transaction
//! of an `initialize` or an `initialize_with_permission`, which a launchpad's
//! migration calls, carries what the call wrote to the pool's account and
//! put into its vaults ([`Created::of_initialize`]). The pool opened from
//! it reads neither, nor a mint the call moved whole into its vault.

use dad_frame::{Atoms, Canon, ClosureError, Parts};
use dad_venue::{Accounts, Address, Refusal};
use serde::{Deserialize, Serialize};

use crate::accounts::PoolState;
use crate::pool::{CpmmPool, Mints, Reserves};
use crate::program::AUTHORITY_BUMP;
use crate::INFO;

/// The parts of this venue's frames.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RaydiumCpmmFrame {}

impl Parts for RaydiumCpmmFrame {
    const VENUE: &'static str = INFO.name;
    type State = State;
    type Pre = Pre;
    type Fees = Fees;
    type Closure = Closure;
}

/// The pool after an instruction, in its own order (token 0 is the mint
/// with the smaller key): the reserves the curve trades on, each vault net
/// of the protocol's, the fund's and the creator's fees it holds, and the
/// vaults themselves where the transaction shows them at their last
/// touch.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct State {
    pub reserve0: Atoms,
    pub reserve1: Atoms,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vault0: Option<Atoms>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vault1: Option<Atoms>,
}

impl State {
    /// The reserves of this state. A vault the state does not carry is
    /// taken to hold the reserve.
    pub fn reserves(&self) -> Reserves {
        Reserves {
            token_0: self.reserve0.0,
            token_1: self.reserve1.0,
            vault_0: self.vault0.map_or(self.reserve0.0, |vault| vault.0),
            vault_1: self.vault1.map_or(self.reserve1.0, |vault| vault.0),
        }
    }
}

/// The reserves before the instruction, net of the fees the vaults hold,
/// from its `SwapEvent`.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Pre {
    pub reserve0: Atoms,
    pub reserve1: Atoms,
}

/// What a swap was charged, as its event states it; the protocol's and
/// the fund's shares of the trade fee where the producer held the pool's
/// config.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Fees {
    pub trade_fee_amount: Atoms,
    pub creator_fee_amount: Atoms,
    pub creator_fee_on_input: bool,
    pub input_transfer_fee: Atoms,
    pub output_transfer_fee: Atoms,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub protocol_fee_amount: Option<Atoms>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fund_fee_amount: Option<Atoms>,
}

/// What of a pool does not move with trading, in its own order:
/// `baseDecimals` and `quoteDecimals` are token 0's and token 1's.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Closure {
    pub amm_config: String,
    pub observation_state: String,
    pub token0_mint: String,
    pub token1_mint: String,
    pub token0_vault: String,
    pub token1_vault: String,
    pub token0_program: String,
    pub token1_program: String,
    pub base_decimals: u8,
    pub quote_decimals: u8,
}

impl Closure {
    /// **`closureHash`** of this closure for the pool at `pool`: its
    /// fields in this order, keys as their bytes, decimals as one byte
    /// each.
    pub fn hash(&self, pool: &str) -> Result<String, ClosureError> {
        let mut canon = Canon::new();
        canon.key("ammConfig", &self.amm_config)?;
        canon.key("observationState", &self.observation_state)?;
        canon.key("token0Mint", &self.token0_mint)?;
        canon.key("token1Mint", &self.token1_mint)?;
        canon.key("token0Vault", &self.token0_vault)?;
        canon.key("token1Vault", &self.token1_vault)?;
        canon.key("token0Program", &self.token0_program)?;
        canon.key("token1Program", &self.token1_program)?;
        canon.byte(self.base_decimals);
        canon.byte(self.quote_decimals);
        dad_frame::closure_hash(INFO.id, pool, &canon)
    }
}

fn key(text: &str, what: &'static str) -> Result<Address, Refusal> {
    text.parse().map_err(|_| Refusal::Degenerate(what))
}

/// **A closure as its parts are**: the keys of a [`Closure`] as
/// addresses, its decimals as they are. What a reader that reads the keys
/// off a transaction has, and what a pool is opened from without reading
/// a key from its text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TypedClosure {
    pub amm_config: Address,
    pub observation_state: Address,
    pub token0_mint: Address,
    pub token1_mint: Address,
    pub token0_vault: Address,
    pub token1_vault: Address,
    pub token0_program: Address,
    pub token1_program: Address,
    pub base_decimals: u8,
    pub quote_decimals: u8,
}

impl Closure {
    /// The closure as its parts are. A key that does not read is
    /// [`Refusal::Degenerate`].
    pub fn typed(&self) -> Result<TypedClosure, Refusal> {
        let read = |text: &str| key(text, "a key of the closure does not read");
        Ok(TypedClosure {
            amm_config: read(&self.amm_config)?,
            observation_state: read(&self.observation_state)?,
            token0_mint: read(&self.token0_mint)?,
            token1_mint: read(&self.token1_mint)?,
            token0_vault: read(&self.token0_vault)?,
            token1_vault: read(&self.token1_vault)?,
            token0_program: read(&self.token0_program)?,
            token1_program: read(&self.token1_program)?,
            base_decimals: self.base_decimals,
            quote_decimals: self.quote_decimals,
        })
    }
}

/// `initialize_with_permission`, the creation a launchpad's
/// `migrate_to_cpswap` calls.
pub const INITIALIZE_WITH_PERMISSION: [u8; 8] = [63, 55, 254, 65, 49, 178, 89, 121];

/// **What an `initialize` wrote**, as its transaction states it: what
/// the call put into each vault, token 0's first, and each vault's balance
/// after the transaction; when the pool opens, and the creator's fee.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Created {
    /// `init_amount_0` and `init_amount_1`.
    pub put_in: [u64; 2],
    pub vaults_after: [u64; 2],
    /// The pool's `open_time` as the program wrote it: the call's, or the
    /// second after the block's where the call's is not later. The
    /// call's where the caller does not have the block's time: the
    /// program refuses every swap until the block's next second all the
    /// same.
    pub open_time: u64,
    /// `initialize_with_permission`'s `creator_fee_on`: the side the
    /// creator's fee is taken on. `None` for `initialize`, which takes
    /// none.
    pub creator_fee_on: Option<u8>,
}

impl Created {
    /// **What a creation's data and accounts say**: the closure it names
    /// and what it wrote but the vaults' balances after, which are the
    /// transaction's (`vaults_after` as `put_in` here). `accounts` are the
    /// call's, in order. `None` for a call that is neither creation, or
    /// that does not read.
    pub fn of_initialize(
        data: &[u8],
        accounts: &[Address],
        base_decimals: u8,
        quote_decimals: u8,
    ) -> Option<(TypedClosure, Created)> {
        // initialize: the creator, the config at 1, the authority, the
        // pool, the mints at 4 and 5, the lp mint, the creator's three,
        // the vaults at 10 and 11, the fee receiver, the price account at
        // 13, the token program, the mints' programs at 15 and 16. Its
        // amounts at 8 and 16, `open_time` at 24.
        // initialize_with_permission: the payer first, the permission
        // after the price account; `creator_fee_on` at 32.
        let (at, creator_fee_on) = match data.get(..8)? {
            head if head == crate::decode::discriminator::INITIALIZE => {
                ([1, 4, 5, 10, 11, 13, 15, 16], None)
            }
            head if head == INITIALIZE_WITH_PERMISSION => {
                ([2, 5, 6, 11, 12, 14, 17, 18], Some(*data.get(32)?))
            }
            _ => return None,
        };
        let [config, mint_0, mint_1, vault_0, vault_1, observation, program_0, program_1] =
            at.map(|at| accounts.get(at).copied());
        let amount = |at: usize| -> Option<u64> {
            Some(u64::from_le_bytes(data.get(at..at + 8)?.try_into().ok()?))
        };
        let put_in = [amount(8)?, amount(16)?];
        Some((
            TypedClosure {
                amm_config: config?,
                observation_state: observation?,
                token0_mint: mint_0?,
                token1_mint: mint_1?,
                token0_vault: vault_0?,
                token1_vault: vault_1?,
                token0_program: program_0?,
                token1_program: program_1?,
                base_decimals,
                quote_decimals,
            },
            Created {
                put_in,
                vaults_after: put_in,
                open_time: amount(24)?,
                creator_fee_on,
            },
        ))
    }

    /// The pool's state after the transaction: its two vaults, no fee
    /// in them yet.
    pub fn state(&self) -> State {
        State {
            reserve0: Atoms(self.vaults_after[0]),
            reserve1: Atoms(self.vaults_after[1]),
            vault0: Some(Atoms(self.vaults_after[0])),
            vault1: Some(Atoms(self.vaults_after[1])),
        }
    }

    /// **The pool's account as the call wrote it**: the closure's keys,
    /// the program's one bump, no fee owed, open at `open_time`, and the
    /// creator's fee where the call takes one.
    pub fn account(&self, closure: &TypedClosure) -> PoolState {
        PoolState {
            amm_config: closure.amm_config,
            token_0_vault: closure.token0_vault,
            token_1_vault: closure.token1_vault,
            token_0_mint: closure.token0_mint,
            token_1_mint: closure.token1_mint,
            token_0_program: closure.token0_program,
            token_1_program: closure.token1_program,
            observation_key: closure.observation_state,
            auth_bump: AUTHORITY_BUMP,
            status: 0,
            protocol_fees_token_0: 0,
            protocol_fees_token_1: 0,
            fund_fees_token_0: 0,
            fund_fees_token_1: 0,
            open_time: self.open_time,
            creator_fee_on: self.creator_fee_on.unwrap_or(0),
            enable_creator_fee: u8::from(self.creator_fee_on.is_some()),
            creator_fees_token_0: 0,
            creator_fees_token_1: 0,
        }
    }
}

impl CpmmPool {
    /// **A pool from its frames**: the closure of the pool at `pool`, its
    /// last state, the pool's account of any moment for the terms the
    /// frames do not carry, and each of its mints under Token-2022 as
    /// `accounts` hold it, which it reads as a pool opened from its
    /// account does.
    ///
    /// The account must be the closure's pool: the same config, price
    /// account, mints, vaults and token programs, or the frames are
    /// another pool's. At the pool's next frame, [`CpmmPool::with_state`]
    /// moves the same pool to the new state.
    pub fn from_frame(
        pool: Address,
        closure: &Closure,
        state: &State,
        account: &PoolState,
        accounts: &dyn Accounts,
    ) -> Result<CpmmPool, Refusal> {
        CpmmPool::from_typed_frame(pool, &closure.typed()?, state, account, accounts)
    }

    /// [`CpmmPool::from_frame`], on the closure as its parts are: the
    /// same pool, and no key read from its text.
    pub fn from_typed_frame(
        pool: Address,
        closure: &TypedClosure,
        state: &State,
        account: &PoolState,
        accounts: &dyn Accounts,
    ) -> Result<CpmmPool, Refusal> {
        let named = [
            (closure.amm_config, account.amm_config),
            (closure.observation_state, account.observation_key),
            (closure.token0_mint, account.token_0_mint),
            (closure.token1_mint, account.token_1_mint),
            (closure.token0_vault, account.token_0_vault),
            (closure.token1_vault, account.token_1_vault),
            (closure.token0_program, account.token_0_program),
            (closure.token1_program, account.token_1_program),
        ];
        if named.iter().any(|(named, held)| named != held) {
            return Err(Refusal::Degenerate(
                "the closure is not the pool's account's",
            ));
        }
        CpmmPool::opened(
            pool,
            *account,
            Some(state.reserves()),
            Mints::Read,
            accounts,
        )
    }

    /// **The pool an `initialize` made, from its transaction**: the
    /// closure the call names and what it wrote ([`Created`]). No account
    /// of the pool is read, nor its vaults: the account is what the call
    /// wrote, and the reserves the vaults' balances after the
    /// transaction. Nor a mint under Token-2022 that the call moved whole
    /// into its vault, its balance after what the call put in: a quote
    /// reads any other, and names it where the caller does not hold it,
    /// and a leg reads each, for what a swap burns. The config is read as
    /// for any pool.
    pub fn created(
        pool: Address,
        closure: &TypedClosure,
        created: &Created,
        accounts: &dyn Accounts,
    ) -> Result<CpmmPool, Refusal> {
        let whole = [0, 1].map(|at| created.vaults_after[at] == created.put_in[at]);
        CpmmPool::opened(
            pool,
            created.account(closure),
            Some(created.state().reserves()),
            Mints::Shown(whole),
            accounts,
        )
    }

    /// **The same pool at another state of its frames.** Nothing is read
    /// again: this is what a reader does at every frame of a pool it has
    /// opened.
    pub fn with_state(&self, state: &State) -> CpmmPool {
        self.with_reserves(state.reserves())
    }
}
