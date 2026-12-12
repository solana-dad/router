//! **A pool in a pool frame**: the shapes of its state, its fees and its
//! closure as a feed publishes them, and a pool opened from them.
//!
//! A reader that follows a pool's frames quotes and builds on it without
//! holding its account or its vaults: the frame's state is the reserves a
//! swap is priced on. It holds what every quote of the pool reads besides:
//! the program's config, the fee program's config and the two mints, the
//! base mint's supply where a market cap picks the fee. What the frames do
//! not carry, the pool opened from them does not know:
//!
//! - the pool's own creator rate, which its account says and its frames
//!   do not. The caller says where it has it from ([`CreatorRate`]): the
//!   pool's account, or what its last swap was charged
//!   ([`Fees::creator_rate`]);
//! - who created the pool: the part of the fee config it is charged from
//!   is the one of a pool a coin's migration made where the pool is at the
//!   address of index 0 the coin's pool authority derives, the only pools
//!   that authority creates, and the flat one elsewhere;
//! - the protocol's fees the quote vault holds until they are swept,
//!   which no sale is paid out of. A frame's quote reserve is the vault
//!   less the coin creator's fees only, and a sale is held to it: one
//!   that would take the protocol's fees too is quoted, and the program
//!   refuses it;
//! - the quote vault's balance itself, which a buy must leave a balance:
//!   it is held to the quote reserve, which is never more;
//! - the lamports and the length of the pool's account, which a pool of
//!   an earlier layout is extended to at its next swap: a leg reads them
//!   off the caller's copy of the account, and names it where the caller
//!   does not hold it.
//!
//! A frame's state is of one moment. A deposit's or a withdrawal's does
//! not state the virtual reserve nor the coin creator's fees in the
//! vault: a pool is not opened from it, and a reader keeps the pool of
//! its last swap until the next one.
//!
//! **The closure as its parts are** ([`TypedClosure`]): a reader that has
//! the closure's keys as addresses opens the pool from them
//! ([`PumpSwapPool::from_typed_frame`]); [`PumpSwapPool::from_frame`] is
//! that, on the closure's text.
//!
//! **A pool from its `create_pool`** ([`PumpSwapPool::created`]): the
//! transaction of a migration carries what the call wrote to the pool's
//! account, and what it put into the vaults. The pool opened from it reads
//! neither, nor a mint the transaction moved whole into the pool, nor the
//! coin's supply where it can have grown past no ceiling the caller knows
//! and the fee row is the same up to it.

use std::collections::BTreeMap;

use dad_frame::{Atoms, Canon, ClosureError, Parts, SignedAtoms};
use dad_venue::{Accounts, Address, Pool, Refusal};
use serde::{Deserialize, Serialize};

use crate::pool::{Creator, CreatorRate, Layout, Mints, Opening, PumpSwapPool};
use crate::price::Reserves;
use crate::INFO;

/// The parts of this venue's frames.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PumpSwapFrame {}

impl Parts for PumpSwapFrame {
    const VENUE: &'static str = INFO.name;
    type State = State;
    type Pre = Pre;
    type Fees = Fees;
    type Closure = Closure;
}

/// The pool after an instruction: the base vault; the quote vault less
/// the coin creator's fees a swap keeps in it until they are swept; and
/// the pool's virtual quote reserve plus those fees, which a sweep does
/// not move: the price is on the sum of the two. The virtual reserve is
/// signed, the sum never below zero. A deposit or a withdrawal states
/// neither the virtual reserve nor the fees: there it is absent, and the
/// quote reserve is the vault.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct State {
    pub base_reserve: Atoms,
    pub quote_reserve: Atoms,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub virtual_quote_reserves: Option<SignedAtoms>,
}

impl State {
    /// The reserves of this state, `None` where it does not state the
    /// virtual reserve or where the effective quote reserve is not an
    /// amount.
    pub fn reserves(&self) -> Option<Reserves> {
        let virtual_quote = self.virtual_quote_reserves?.0;
        let quote = i128::from(self.quote_reserve.0)
            .checked_add(virtual_quote)
            .and_then(|quote| u64::try_from(quote).ok())?;
        Some(Reserves {
            base: self.base_reserve.0,
            quote,
            payable: self.quote_reserve.0,
            vault: self.quote_reserve.0,
        })
    }
}

/// The two vaults before the instruction, from its event.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Pre {
    pub base_reserve: Atoms,
    pub quote_reserve: Atoms,
}

/// What a swap was charged, in atoms of the quote, and the rates: the
/// liquidity providers' stays in the pool, the others leave it.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Fees {
    pub lp_bps: u64,
    pub lp_amount: Atoms,
    pub protocol_bps: u64,
    pub protocol_amount: Atoms,
    pub coin_creator_bps: u64,
    pub coin_creator_amount: Atoms,
    pub cashback_bps: u64,
    /// The base mint's supply the fee program priced the market cap on,
    /// as the event states it (`10¹⁵` on a mayhem pool); absent on an
    /// event from before it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_supply: Option<Atoms>,
    /// That market cap in quote atoms, before the swap: the row of the
    /// fee config is the last whose threshold is at most it. Absent with
    /// `baseSupply`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub market_cap: Option<Atoms>,
}

impl Fees {
    /// **What this swap says of the pool's creator rate**, for a caller
    /// that does not hold the pool's account. `None` for a swap charged
    /// nothing at all, which was exempt from the fee program and says
    /// nothing of what the pool charges anyone else, and for an event
    /// from before the market cap: the caller keeps what an earlier swap
    /// said.
    pub fn creator_rate(&self) -> Option<CreatorRate> {
        let nothing = self.lp_bps == 0
            && self.protocol_bps == 0
            && self.coin_creator_bps == 0
            && self.cashback_bps == 0;
        if nothing {
            return None;
        }
        Some(CreatorRate::Charged {
            creator_bps: self.coin_creator_bps.saturating_add(self.cashback_bps),
            market_cap: self.market_cap?.0,
        })
    }
}

/// What of a pool does not move with trading. `isMayhemMode` is whether
/// the pool's swaps pay the config's reserved fee recipient, which only
/// the config says: a frame whose producer did not hold it leaves it out
/// and names it in `missing`.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Closure {
    pub base_mint: String,
    pub quote_mint: String,
    pub pool_base_vault: String,
    pub pool_quote_vault: String,
    /// The zero key on a pool with no coin creator. The one field a
    /// `config` frame changes.
    pub coin_creator: String,
    pub base_token_program: String,
    pub quote_token_program: String,
    pub is_cashback: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub is_mayhem_mode: Option<bool>,
    pub base_decimals: u8,
    pub quote_decimals: u8,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub missing: Vec<String>,
}

impl Closure {
    /// **`closureHash`** of this closure for the pool at `pool`: its
    /// fields in this order, keys as their bytes, flags and decimals as
    /// one byte each. [`ClosureError::Incomplete`] for a closure that
    /// lacks a field: its hash is `null`.
    pub fn hash(&self, pool: &str) -> Result<String, ClosureError> {
        let Some(mayhem) = self.is_mayhem_mode.filter(|_| self.missing.is_empty()) else {
            return Err(ClosureError::Incomplete);
        };
        let mut canon = Canon::new();
        canon.key("baseMint", &self.base_mint)?;
        canon.key("quoteMint", &self.quote_mint)?;
        canon.key("poolBaseVault", &self.pool_base_vault)?;
        canon.key("poolQuoteVault", &self.pool_quote_vault)?;
        canon.key("coinCreator", &self.coin_creator)?;
        canon.key("baseTokenProgram", &self.base_token_program)?;
        canon.key("quoteTokenProgram", &self.quote_token_program)?;
        canon.byte(u8::from(self.is_cashback));
        canon.byte(u8::from(mayhem));
        canon.byte(self.base_decimals);
        canon.byte(self.quote_decimals);
        dad_frame::closure_hash(INFO.id, pool, &canon)
    }

    /// The closure with a `config` frame's `set` applied. `None` when
    /// `set` names a field a `config` of this venue does not change: only
    /// the coin creator is.
    pub fn with_set(&self, set: &BTreeMap<String, String>) -> Option<Closure> {
        let mut changed = self.clone();
        for (field, value) in set {
            match field.as_str() {
                "coinCreator" => changed.coin_creator.clone_from(value),
                _ => return None,
            }
        }
        Some(changed)
    }
}

fn key(text: &str, what: &'static str) -> Result<Address, Refusal> {
    text.parse().map_err(|_| Refusal::Degenerate(what))
}

/// **A closure as its parts are**: the keys of a [`Closure`] as addresses,
/// its flags and decimals as they are, whether the pool is a mayhem one
/// said. What a reader that reads the keys off a transaction has, and
/// what a pool is opened from without reading a key from its text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TypedClosure {
    pub base_mint: Address,
    pub quote_mint: Address,
    pub pool_base_vault: Address,
    pub pool_quote_vault: Address,
    /// The zero key on a pool with no coin creator.
    pub coin_creator: Address,
    pub base_token_program: Address,
    pub quote_token_program: Address,
    pub is_cashback: bool,
    pub is_mayhem_mode: bool,
    pub base_decimals: u8,
    pub quote_decimals: u8,
}

impl Closure {
    /// The closure as its parts are. A key that does not read is
    /// [`Refusal::Degenerate`], named, and so is a closure that does not
    /// say whether the pool is a mayhem one.
    pub fn typed(&self) -> Result<TypedClosure, Refusal> {
        let is_mayhem_mode = self.is_mayhem_mode.ok_or(Refusal::Degenerate(
            "the closure does not say whether the pool is a mayhem one",
        ))?;
        Ok(TypedClosure {
            base_mint: key(&self.base_mint, "the closure's base mint does not read")?,
            quote_mint: key(&self.quote_mint, "the closure's quote mint does not read")?,
            pool_base_vault: key(
                &self.pool_base_vault,
                "the closure's base vault does not read",
            )?,
            pool_quote_vault: key(
                &self.pool_quote_vault,
                "the closure's quote vault does not read",
            )?,
            coin_creator: key(
                &self.coin_creator,
                "the closure's coin creator does not read",
            )?,
            base_token_program: key(
                &self.base_token_program,
                "the closure's token program does not read",
            )?,
            quote_token_program: key(
                &self.quote_token_program,
                "the closure's token program does not read",
            )?,
            is_cashback: self.is_cashback,
            is_mayhem_mode,
            base_decimals: self.base_decimals,
            quote_decimals: self.quote_decimals,
        })
    }
}

/// **What a `create_pool` put in**, as its transaction states it: the
/// call's amounts and the pool's own creator rate, its vaults' balances
/// and the pool's account after the transaction.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Created {
    /// `base_amount_in` and `quote_amount_in`.
    pub base_in: u64,
    pub quote_in: u64,
    /// The pool's two token accounts after the transaction, where its
    /// token balances state them.
    pub base_vault_after: Option<u64>,
    pub quote_vault_after: Option<u64>,
    /// The call's `creator_fee_bps`: 0 for none, or in a call from before
    /// the field.
    pub creator_fee_bps: u64,
    /// The pool's account after the transaction: its lamports, and the
    /// length the call made it.
    pub lamports: u64,
    pub data_len: usize,
    /// The most the base mint's supply can be, where the caller knows it:
    /// a coin whose mint can mint no more, at its supply when it could.
    /// `None` reads the mint where the fee row is picked by market cap.
    pub supply_ceiling: Option<u64>,
}

impl Created {
    /// **The pool's state after the transaction**: the base the call put
    /// in, or the vault where its balance is stated; the quote vault
    /// after it, and as the virtual reserve what of the call's quote is no
    /// longer there.
    pub fn state(&self) -> State {
        let quote = self.quote_vault_after.unwrap_or(self.quote_in);
        State {
            base_reserve: Atoms(self.base_vault_after.unwrap_or(self.base_in)),
            quote_reserve: Atoms(quote),
            virtual_quote_reserves: Some(SignedAtoms(
                i128::from(self.quote_in) - i128::from(quote),
            )),
        }
    }

    /// **What a `create_pool` call's data says**: its two amounts, at 10
    /// and 18, and its `creator_fee_bps`, at 60 (0 where the data ends
    /// before it). The rest is the transaction's. `None` for data that is
    /// not the call's.
    pub fn of_create_pool(data: &[u8]) -> Option<(u64, u64, u64)> {
        if data.get(..8)? != crate::decode::discriminator::CREATE_POOL {
            return None;
        }
        let at = |at: usize| -> Option<u64> {
            Some(u64::from_le_bytes(data.get(at..at + 8)?.try_into().ok()?))
        };
        Some((at(10)?, at(18)?, at(60).unwrap_or(0)))
    }
}

impl TypedClosure {
    /// **The closure a `create_pool` call names**: from its accounts (the
    /// pool, its config, its creator, the base mint at 3 and the quote at
    /// 4, the vaults at 9 and 10, the token programs at 13 and 14), and
    /// its data (the coin creator at 26, then whether the coin is a
    /// mayhem one and pays cashback). `accounts` are the call's, in order,
    /// and the decimals the mints'. `None` for a call that does not read.
    pub fn of_create_pool(
        data: &[u8],
        accounts: &[Address],
        base_decimals: u8,
        quote_decimals: u8,
    ) -> Option<TypedClosure> {
        Created::of_create_pool(data)?;
        let key = |at: usize| accounts.get(at).copied();
        let creator: [u8; 32] = data.get(26..58)?.try_into().ok()?;
        Some(TypedClosure {
            base_mint: key(3)?,
            quote_mint: key(4)?,
            pool_base_vault: key(9)?,
            pool_quote_vault: key(10)?,
            coin_creator: Address::new_from_array(creator),
            base_token_program: key(13)?,
            quote_token_program: key(14)?,
            is_mayhem_mode: *data.get(58)? != 0,
            is_cashback: *data.get(59)? != 0,
            base_decimals,
            quote_decimals,
        })
    }
}

const NO_VIRTUAL: Refusal =
    Refusal::Degenerate("the state does not state the pool's virtual quote reserve");

impl PumpSwapPool {
    /// **A pool from its frames**: the closure of the pool at `pool`, its
    /// last swap's state, where the caller has its creator rate from, and
    /// what `accounts` hold of the program's config and of the pool's two
    /// mints, which it reads as a pool opened from its account does.
    ///
    /// Nothing else is read: the pool's address must be the one its
    /// frames name, and the closure the pool's. The addresses of the pool
    /// are derived here, once: at the pool's next frame, [`PumpSwapPool::with_state`]
    /// moves the same pool to the new state.
    pub fn from_frame(
        pool: Address,
        closure: &Closure,
        state: &State,
        creator_rate: CreatorRate,
        accounts: &dyn Accounts,
    ) -> Result<PumpSwapPool, Refusal> {
        PumpSwapPool::from_typed_frame(pool, &closure.typed()?, state, creator_rate, accounts)
    }

    /// [`PumpSwapPool::from_frame`], on the closure as its parts are: the
    /// same pool, and no key read from its text.
    pub fn from_typed_frame(
        pool: Address,
        closure: &TypedClosure,
        state: &State,
        creator_rate: CreatorRate,
        accounts: &dyn Accounts,
    ) -> Result<PumpSwapPool, Refusal> {
        let opened = PumpSwapPool::opened(
            Self::opening(pool, closure, state, creator_rate, Mints::Read, None)?,
            accounts,
            None,
        )?;
        // The token programs are the mints' owners as the caller holds
        // them: a closure that names others is another pool's.
        let named = [
            (closure.base_token_program, opened.pair().base.token_program),
            (
                closure.quote_token_program,
                opened.pair().quote.token_program,
            ),
        ];
        if named.iter().any(|(named, held)| named != held) {
            return Err(Refusal::Degenerate(
                "the closure's token program is not its mint's",
            ));
        }
        Ok(opened)
    }

    /// **The pool a `create_pool` made, from its transaction**: the
    /// closure the call names, and what it put in ([`Created`]). No
    /// account of the pool is read, nor its vaults: what the call wrote is
    /// the account. Nor its mints, where the transaction shows enough of
    /// them: their token programs are the call's, a mint of SPL Token
    /// moves whole, and so does one of Token-2022 that the call moved
    /// whole into the pool's vault, its balance after the transaction what
    /// the call put in. A quote reads any other mint under Token-2022, as
    /// a pool opened from its account does, and names it where the caller
    /// does not hold it; a leg reads both, for what a transfer of each
    /// burns. The program's config is read as for any pool.
    ///
    /// The pool's state is what the call put in, its quote vault after
    /// the transaction and the virtual reserve the rest of it: a boost
    /// that follows the creation moves the quote from the vault into the
    /// virtual reserve, and the pool prices on the two together.
    pub fn created(
        pool: Address,
        closure: &TypedClosure,
        created: &Created,
        accounts: &dyn Accounts,
    ) -> Result<PumpSwapPool, Refusal> {
        let whole = |after: Option<u64>, put_in: u64| after == Some(put_in);
        let mints = Mints::Shown {
            base_token_program: closure.base_token_program,
            quote_token_program: closure.quote_token_program,
            base_whole: whole(created.base_vault_after, created.base_in),
            quote_whole: whole(created.quote_vault_after, created.quote_in),
        };
        let state = created.state();
        let mut at = Self::opening(
            pool,
            closure,
            &state,
            CreatorRate::Known(created.creator_fee_bps),
            mints,
            created.supply_ceiling,
        )?;
        at.layout = Layout::Opened {
            lamports: created.lamports,
            data_len: created.data_len,
        };
        PumpSwapPool::opened(at, accounts, None)
    }

    /// What a pool of `closure` at `state` is opened from, its account
    /// not held.
    fn opening(
        pool: Address,
        closure: &TypedClosure,
        state: &State,
        creator_rate: CreatorRate,
        mints: Mints,
        supply_ceiling: Option<u64>,
    ) -> Result<Opening, Refusal> {
        let stated = state.reserves().ok_or(NO_VIRTUAL)?;
        let virtual_quote = state.virtual_quote_reserves.ok_or(NO_VIRTUAL)?.0;
        Ok(Opening {
            key: pool,
            found_from: None,
            base_mint: closure.base_mint,
            quote_mint: closure.quote_mint,
            base_vault: closure.pool_base_vault,
            quote_vault: closure.pool_quote_vault,
            creator: Creator::OfTheAddress,
            coin_creator: closure.coin_creator,
            cashback: closure.is_cashback,
            mayhem: closure.is_mayhem_mode,
            virtual_quote,
            creator_rate,
            // Not stated: the frame's quote reserve is the vault less
            // the coin creator's fees, which is what is held to.
            held_fees: 0,
            layout: Layout::Read,
            stated: Some(stated),
            mints,
            supply_ceiling,
        })
    }

    /// **The same pool at another state of its frames**, with the
    /// creator rate the caller has for it now. Nothing is derived again:
    /// this is what a reader does at every swap of a pool it has opened.
    /// A state that does not state the virtual reserve, a deposit's or a
    /// withdrawal's, is refused: the reader keeps the pool it has.
    pub fn with_state(
        &self,
        state: &State,
        creator_rate: CreatorRate,
    ) -> Result<PumpSwapPool, Refusal> {
        let stated = state.reserves().ok_or(NO_VIRTUAL)?;
        let virtual_quote = state.virtual_quote_reserves.ok_or(NO_VIRTUAL)?.0;
        Ok(self.with_stated(stated, virtual_quote, creator_rate))
    }
}
