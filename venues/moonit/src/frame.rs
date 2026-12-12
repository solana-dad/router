//! **A curve in a pool frame**: the shapes of its state, its fees and its
//! closure as a feed publishes them, and a curve opened from them.
//!
//! A frame's state is the balance of the curve's token account of its coin.
//! The program prices on a field of the curve's account instead, what the
//! curve has not sold, which is that balance less the tokens anyone sent
//! the token account outside a trade: they sit there and do not move the
//! price. The frames do not carry them. The caller says how many there are
//! ([`MoonitPool::from_frame`]): the balance of the curve's token account
//! less the field, both read at one moment, and the same at every later
//! moment until someone sends more.
//!
//! What else the frames do not carry, the curve opened from them takes
//! from the curve's account of any moment: its supply, its curve, its
//! threshold, its migration, none of which a trade moves. It holds what
//! every quote of the curve reads besides: the program's config.

use dad_frame::{Atoms, Canon, ClosureError, Parts};
use dad_venue::{Accounts, Address, Pool, Refusal};
use serde::{Deserialize, Serialize};

use crate::accounts::CurveAccount;
use crate::MoonitPool;
use crate::INFO;

/// The parts of this venue's frames.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MoonitFrame {}

impl Parts for MoonitFrame {
    const VENUE: &'static str = INFO.name;
    type State = State;
    type Pre = Pre;
    type Fees = Fees;
    type Closure = Closure;
}

/// The curve after an instruction: its token account of its coin, and its
/// lamports where the transaction lets them be known at the instruction.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct State {
    pub curve_amount: Atoms,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub curve_lamports: Option<Atoms>,
}

impl State {
    /// The curve's account of another moment at this state, where `outside`
    /// tokens sit in its token account outside the curve. `None` where the
    /// balance is less than that.
    pub fn over(&self, account: &CurveAccount, outside: u64) -> Option<CurveAccount> {
        Some(CurveAccount {
            curve_amount: self.curve_amount.0.checked_sub(outside)?,
            ..*account
        })
    }
}

/// The curve's token account before the instruction.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Pre {
    pub curve_amount: Atoms,
}

/// The two fees a trade was charged, in lamports.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Fees {
    pub dex_fee: Atoms,
    pub helio_fee: Atoms,
}

/// What of a curve does not move with trading: its coin. Its quote is SOL.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Closure {
    pub mint: String,
    pub base_token_program: String,
    pub base_decimals: u8,
    pub quote_decimals: u8,
}

impl Closure {
    /// **`closureHash`** of this closure for the curve at `pool`: its
    /// fields in this order, keys as their bytes, decimals as one byte
    /// each.
    pub fn hash(&self, pool: &str) -> Result<String, ClosureError> {
        let mut canon = Canon::new();
        canon.key("mint", &self.mint)?;
        canon.key("baseTokenProgram", &self.base_token_program)?;
        canon.byte(self.base_decimals);
        canon.byte(self.quote_decimals);
        dad_frame::closure_hash(INFO.id, pool, &canon)
    }
}

fn key(text: &str, what: &'static str) -> Result<Address, Refusal> {
    text.parse().map_err(|_| Refusal::Degenerate(what))
}

const ANOTHER_CURVE: Refusal = Refusal::Degenerate("the closure is not the curve's account's");
const OUTSIDE: Refusal =
    Refusal::Degenerate("the curve's token account holds less than what is outside the curve");

impl MoonitPool {
    /// **A curve from its frames**: the closure of the curve at `pool`, its
    /// last state, the curve's account of any moment for what the frames
    /// do not carry, the tokens its token account holds outside the curve
    /// (`outside`, as the module's page says), and its coin's mint as
    /// `accounts` hold it.
    ///
    /// The account must be the closure's curve: the same coin, under the
    /// token program the closure names. At the curve's next frame,
    /// [`MoonitPool::with_state`] moves the same curve to the new state.
    pub fn from_frame(
        pool: Address,
        closure: &Closure,
        state: &State,
        account: &CurveAccount,
        outside: u64,
        accounts: &dyn Accounts,
    ) -> Result<MoonitPool, Refusal> {
        if key(&closure.mint, "the closure's coin does not read")? != account.mint {
            return Err(ANOTHER_CURVE);
        }
        let curve =
            MoonitPool::opened(pool, state.over(account, outside).ok_or(OUTSIDE)?, accounts)?;
        let program = key(
            &closure.base_token_program,
            "the closure's token program does not read",
        )?;
        if program != curve.pair().base.token_program {
            return Err(ANOTHER_CURVE);
        }
        Ok(curve)
    }

    /// **The same curve at another state of its frames**, the same tokens
    /// outside it. Nothing is read again: this is what a reader does at
    /// every frame of a curve it has opened.
    pub fn with_state(&self, state: &State, outside: u64) -> Result<MoonitPool, Refusal> {
        self.at_state(state.over(self.state(), outside).ok_or(OUTSIDE)?)
    }
}
