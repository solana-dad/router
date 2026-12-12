//! **A pool in a pool frame**: the shapes of its state and its closure as
//! a feed publishes them, and a pool opened from them.
//!
//! A reader that follows a pool's frames quotes and builds on it without
//! holding its vaults: the frame's state is the reserves a swap is priced
//! on. What the frames do not carry, the pool opened from them takes from
//! the pool's account of any moment ([`AmmInfo`]): its swap fee, its
//! status, its opening time and the nonce of its vaults' authority, none
//! of which a swap or a deposit moves. Only the pool's admin moves them:
//! a pool opened from a copy of its account older than such a change
//! quotes on the terms of that copy.
//!
//! What the frames do not say, the pool opened from them does not see: a
//! vault frozen by its mint's freeze authority, which the program stops
//! at. A vault's balance is in the state where the transaction shows it at
//! its last touch. Where it is not, the vault is taken to hold the
//! reserve: the one check a quote makes of it, that the vault can take
//! the input without passing the most a balance holds, is then made on
//! the reserve, which is never more than the vault.

use dad_frame::{Atoms, Canon, ClosureError, Never, Parts};
use dad_venue::{Address, Refusal};
use serde::{Deserialize, Serialize};

use crate::accounts::AmmInfo;
use crate::pool::{Reserves, V4Pool};
use crate::INFO;

/// The parts of this venue's frames. A frame of the pool carries no fees.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RaydiumV4Frame {}

impl Parts for RaydiumV4Frame {
    const VENUE: &'static str = INFO.name;
    type State = State;
    type Pre = Pre;
    type Fees = Never;
    type Closure = Closure;
}

/// The pool after an instruction: the reserves it prices on (each vault
/// net of the profit the pool owes out of it, `need_take_pnl`), and the
/// vaults themselves where the transaction shows them at their last
/// touch.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct State {
    pub coin_reserve: Atoms,
    pub pc_reserve: Atoms,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub coin_vault: Option<Atoms>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pc_vault: Option<Atoms>,
}

impl State {
    /// The reserves of this state. A vault the state does not carry is
    /// taken to hold the reserve.
    pub fn reserves(&self) -> Reserves {
        Reserves {
            coin: self.coin_reserve.0,
            pc: self.pc_reserve.0,
            coin_vault: self.coin_vault.map_or(self.coin_reserve.0, |vault| vault.0),
            pc_vault: self.pc_vault.map_or(self.pc_reserve.0, |vault| vault.0),
        }
    }
}

/// The reserves before the instruction, from its `ray_log`.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Pre {
    pub coin_reserve: Atoms,
    pub pc_reserve: Atoms,
}

/// What of a pool does not move with trading: its two vaults and mints,
/// the coin as the base and the pc as the quote. A frame written before
/// the feed dropped them may carry the order book's keys too: a reader
/// ignores them.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Closure {
    pub base_vault: String,
    pub quote_vault: String,
    pub base_mint: String,
    pub quote_mint: String,
    pub base_decimals: u8,
    pub quote_decimals: u8,
}

impl Closure {
    /// **`closureHash`** of this closure for the pool at `pool`: its
    /// fields in this order, keys as their bytes, decimals as one byte
    /// each.
    pub fn hash(&self, pool: &str) -> Result<String, ClosureError> {
        let mut canon = Canon::new();
        canon.key("baseVault", &self.base_vault)?;
        canon.key("quoteVault", &self.quote_vault)?;
        canon.key("baseMint", &self.base_mint)?;
        canon.key("quoteMint", &self.quote_mint)?;
        canon.byte(self.base_decimals);
        canon.byte(self.quote_decimals);
        dad_frame::closure_hash(INFO.id, pool, &canon)
    }
}

fn key(text: &str, what: &'static str) -> Result<Address, Refusal> {
    text.parse().map_err(|_| Refusal::Degenerate(what))
}

impl V4Pool {
    /// **A pool from its frames**: the closure of the pool at `pool`, its
    /// last state, and the pool's account of any moment for the terms the
    /// frames do not carry.
    ///
    /// The account must be the closure's pool: the same vaults and the
    /// same mints, or the frames are another pool's. Nothing is read from
    /// the chain: a quote reads no account, and a leg derives the wallets'
    /// two token accounts. At the pool's next frame, [`V4Pool::with_state`] moves
    /// the same pool to the new state.
    pub fn from_frame(
        pool: Address,
        closure: &Closure,
        state: &State,
        account: &AmmInfo,
    ) -> Result<V4Pool, Refusal> {
        let named = [
            (&closure.base_vault, account.coin_vault),
            (&closure.quote_vault, account.pc_vault),
            (&closure.base_mint, account.coin_mint),
            (&closure.quote_mint, account.pc_mint),
        ];
        for (text, held) in named {
            if key(text, "a key of the closure does not read")? != held {
                return Err(Refusal::Degenerate(
                    "the closure is not the pool's account's",
                ));
            }
        }
        V4Pool::opened(pool, *account, None, Some(state.reserves()))
    }

    /// **The same pool at another state of its frames.** Nothing is
    /// derived again: this is what a reader does at every frame of a pool
    /// it has opened.
    pub fn with_state(&self, state: &State) -> V4Pool {
        self.with_reserves(state.reserves())
    }
}
