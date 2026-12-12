//! **A curve in a pool frame**: the shapes of its state, its fees and its
//! closure as a feed publishes them, and a curve opened from them.
//!
//! A reader that follows a curve's frames quotes and builds on it without
//! holding its account. What the frames do not carry, the curve opened
//! from them does not know:
//!
//! - the lamports of the curve's account, so the rent a trade may add is a
//!   ceiling and not a number ([`Curve::rent_deficit`]); a leg another
//!   wallet pays for sends the curve what it lacks, which is a number,
//!   and reads the caller's copy of the curve's account for it; and the
//!   curve a swap leaves knows what that account still lacks only where
//!   the caller holds the account when the swap is applied;
//! - the curve's own creator rate, which its account and its creation
//!   state and its frames do not. The caller says where it has it from
//!   ([`CreatorRate`]): the curve's creation, or what its last trade was
//!   charged ([`Fees::creator_rate`]). A caller that has neither opens the
//!   curve from its account;
//! - the slot of the coin's creation and its exempt creator, which never
//!   change once the curve is created: the curve reads them off the
//!   caller's copy of its account, of any moment, and without one its
//!   quotes carry the creation-slot tax while the rate is above zero
//!   ([`crate::Creation`]).
//!
//! A frame's state is of one moment. The balance of the curve's token
//! account is the state's where the frame carries it, and is not read from
//! the caller's own copy of the account where it does not: that copy is of
//! another moment.
//!
//! **The closure as its parts are** ([`TypedClosure`]): a reader that has
//! the closure's keys as addresses already, as one that reads them off a
//! transaction does, opens the curve from them ([`Curve::from_typed_frame`])
//! without reading a key from its text. [`Curve::from_frame`] is that, on
//! the closure's text.
//!
//! **A curve from its create** ([`Curve::created`]): the create's
//! transaction carries everything the create wrote to the curve's account,
//! and what a frame does not: the slot of the coin's creation and its
//! exempt creator, the curve's own creator rate (the create's event states
//! it), and the account's lamports and length. A curve opened from them
//! reads no account of its own: not the curve's, not its token account's.

use std::collections::BTreeMap;

use dad_frame::{Atoms, Canon, ClosureError, Parts};
use dad_venue::{Address, Refusal};
use serde::{Deserialize, Serialize};

use dad_token::address::{TOKEN_PROGRAM, WRAPPED_SOL_MINT};

use crate::accounts::BondingCurve;
use crate::curve::{Creation, CreatorRate, Curve, Opening, RentOf, VaultBalance};
use crate::decode::CreateEvent;
use crate::price::Reserves;
use crate::{program, INFO};

/// The parts of this venue's frames.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PumpFunFrame {}

impl Parts for PumpFunFrame {
    const VENUE: &'static str = INFO.name;
    type State = State;
    type Pre = Pre;
    type Fees = Fees;
    type Closure = Closure;
}

/// The curve after an instruction.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct State {
    pub virtual_token_reserves: Atoms,
    pub virtual_quote_reserves: Atoms,
    pub real_token_reserves: Atoms,
    pub real_quote_reserves: Atoms,
    pub complete: bool,
    /// The curve's token account of its mint after the instruction, where
    /// the transaction shows it. Beyond the real reserves it holds the
    /// tokens a migration deposits into the pool, which a buy past the
    /// curve's last token is priced on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_vault: Option<Atoms>,
}

impl State {
    /// The reserves of this state.
    pub fn reserves(&self) -> Reserves {
        Reserves {
            virtual_token: self.virtual_token_reserves.0,
            virtual_quote: self.virtual_quote_reserves.0,
            real_token: self.real_token_reserves.0,
            real_quote: self.real_quote_reserves.0,
            complete: self.complete,
        }
    }
}

/// The four reserves before the instruction.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Pre {
    pub virtual_token_reserves: Atoms,
    pub virtual_quote_reserves: Atoms,
    pub real_token_reserves: Atoms,
    pub real_quote_reserves: Atoms,
}

/// What a trade was charged, as its event states it.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Fees {
    pub protocol_bps: u64,
    pub protocol_amount: Atoms,
    pub creator_bps: u64,
    pub creator_amount: Atoms,
    pub cashback_bps: u64,
    /// The creation-slot tax, when charged, is part of `protocol_amount`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub block0_amount: Option<Atoms>,
}

impl Fees {
    /// **What this trade says of the curve's creator rate**, for a caller
    /// that does not hold the curve's account. `None` for a trade charged
    /// nothing at all: it was exempt from the fee program, and says nothing
    /// of what the curve charges anyone else; the caller keeps what an
    /// earlier trade said.
    pub fn creator_rate(&self) -> Option<CreatorRate> {
        if self.protocol_bps == 0 && self.creator_bps == 0 && self.cashback_bps == 0 {
            return None;
        }
        Some(CreatorRate::Charged {
            protocol_bps: self.protocol_bps,
            creator_bps: self.creator_bps.saturating_add(self.cashback_bps),
        })
    }
}

/// What of a curve does not move with trading.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Closure {
    pub mint: String,
    pub quote_mint: String,
    pub base_token_program: String,
    pub quote_token_program: String,
    /// The zero key on a curve with no creator. The one field a `config`
    /// frame changes.
    pub creator: String,
    pub is_cashback: bool,
    pub is_mayhem_mode: bool,
    pub base_decimals: u8,
    pub quote_decimals: u8,
}

impl Closure {
    /// **`closureHash`** of this closure for the curve at `pool`: its
    /// fields in this order, keys as their bytes, flags and decimals as one
    /// byte each.
    pub fn hash(&self, pool: &str) -> Result<String, ClosureError> {
        let mut canon = Canon::new();
        canon.key("mint", &self.mint)?;
        canon.key("quoteMint", &self.quote_mint)?;
        canon.key("baseTokenProgram", &self.base_token_program)?;
        canon.key("quoteTokenProgram", &self.quote_token_program)?;
        canon.key("creator", &self.creator)?;
        canon.byte(u8::from(self.is_cashback));
        canon.byte(u8::from(self.is_mayhem_mode));
        canon.byte(self.base_decimals);
        canon.byte(self.quote_decimals);
        dad_frame::closure_hash(INFO.id, pool, &canon)
    }

    /// The closure with a `config` frame's `set` applied. `None` when `set`
    /// names a field a `config` of this venue does not change: only the
    /// creator is.
    pub fn with_set(&self, set: &BTreeMap<String, String>) -> Option<Closure> {
        let mut changed = self.clone();
        for (field, value) in set {
            match field.as_str() {
                "creator" => changed.creator.clone_from(value),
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
/// its flags and decimals as they are. What a reader that reads the keys
/// off a transaction has, and what a curve is opened from without reading
/// a key from its text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TypedClosure {
    pub mint: Address,
    /// The zero key or the native mint on a curve quoted in SOL.
    pub quote_mint: Address,
    pub base_token_program: Address,
    pub quote_token_program: Address,
    /// The zero key on a curve with no creator.
    pub creator: Address,
    pub is_cashback: bool,
    pub is_mayhem_mode: bool,
    pub base_decimals: u8,
    pub quote_decimals: u8,
}

impl Closure {
    /// The closure as its parts are. A key that does not read is
    /// [`Refusal::Degenerate`], named.
    pub fn typed(&self) -> Result<TypedClosure, Refusal> {
        Ok(TypedClosure {
            mint: key(&self.mint, "the closure's mint does not read")?,
            quote_mint: key(&self.quote_mint, "the closure's quote mint does not read")?,
            base_token_program: key(
                &self.base_token_program,
                "the closure's base token program does not read",
            )?,
            quote_token_program: key(
                &self.quote_token_program,
                "the closure's quote token program does not read",
            )?,
            creator: key(&self.creator, "the closure's creator does not read")?,
            is_cashback: self.is_cashback,
            is_mayhem_mode: self.is_mayhem_mode,
            base_decimals: self.base_decimals,
            quote_decimals: self.quote_decimals,
        })
    }
}

impl TypedClosure {
    /// **The closure a create's event states**: its coin, its quote, its
    /// creator and its flags, the coin's token program; the quote's token
    /// program, which the event does not name, is the create's account
    /// of it (the token program on a curve quoted in SOL); the decimals
    /// are the mints'. `None` for an event from before the fields a
    /// closure needs.
    pub fn of_create(
        event: &CreateEvent,
        quote_token_program: Address,
        base_decimals: u8,
        quote_decimals: u8,
    ) -> Option<TypedClosure> {
        Some(TypedClosure {
            mint: event.mint,
            quote_mint: event.quote_mint.unwrap_or(WRAPPED_SOL_MINT),
            base_token_program: event.token_program?,
            quote_token_program,
            creator: event.creator?,
            is_cashback: event.is_cashback_enabled.unwrap_or(false),
            is_mayhem_mode: event.is_mayhem_mode.unwrap_or(false),
            base_decimals,
            quote_decimals,
        })
    }
}

/// **What a create wrote to its curve's account that no frame carries**,
/// as its transaction states it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Created {
    /// The slot of the create's transaction.
    pub slot: u64,
    /// The create's `creator` argument: the one wallet that trades in
    /// the creation slot without the tax (its event's `creator`).
    pub exempt: Address,
    /// The curve's own creator rate, as the create's event states it: 0
    /// for none, and the fee program's row's is charged.
    pub creator_fee_bps: u64,
    /// The curve's account after the transaction: its lamports (the
    /// transaction's balance after), its length (what the create made it,
    /// the System program's `space`), and the fees it holds for sweeping
    /// that a trade of the same transaction left in it.
    pub lamports: u64,
    pub data_len: usize,
    pub held_fees: u64,
}

impl Created {
    /// The creation the curve's account states: the create's slot and
    /// creator on an account of today's length; on a shorter one, made
    /// before the creation-slot tax, 0 and the zero key, as the program
    /// reads it, and as the length its next trade extends it to holds.
    fn creation(&self) -> Creation {
        if self.data_len >= BondingCurve::LEN {
            Creation::Known {
                slot: self.slot,
                exempt: self.exempt,
            }
        } else {
            Creation::Known {
                slot: 0,
                exempt: Address::default(),
            }
        }
    }
}

impl Curve {
    /// **A curve from its frames**: the closure of the curve at `pool`, its
    /// last state, and where the caller has its creator rate from.
    ///
    /// The closure must be the curve's: the curve of its mint is `pool`,
    /// or the frames are another curve's. Nothing is read from the chain.
    /// The addresses of the curve are derived here, once: at the curve's
    /// next frame, [`Curve::at`] moves the same curve to the new state.
    pub fn from_frame(
        pool: Address,
        closure: &Closure,
        state: &State,
        creator_rate: CreatorRate,
    ) -> Result<Curve, Refusal> {
        Curve::from_typed_frame(pool, &closure.typed()?, state, creator_rate)
    }

    /// [`Curve::from_frame`], on the closure as its parts are: the same
    /// curve, and no key read from its text.
    pub fn from_typed_frame(
        pool: Address,
        closure: &TypedClosure,
        state: &State,
        creator_rate: CreatorRate,
    ) -> Result<Curve, Refusal> {
        Curve::open(Curve::opening(pool, closure, state, creator_rate)?)
    }

    /// **A curve from its create's transaction**: the closure and the
    /// state the transaction left (the create's event, or the last trade
    /// of the same transaction, with its token account's balance after),
    /// and what the create wrote that frames do not carry ([`Created`]).
    /// No account of the curve is read: what the create wrote is the
    /// account. Its quotes read what any curve's do: the program's two
    /// configs, and a quote's mint under Token-2022.
    pub fn created(
        pool: Address,
        closure: &TypedClosure,
        state: &State,
        created: &Created,
    ) -> Result<Curve, Refusal> {
        let mut at = Curve::opening(
            pool,
            closure,
            state,
            CreatorRate::Known(created.creator_fee_bps),
        )?;
        at.creation = created.creation();
        at.rent = RentOf::Opened {
            lamports: created.lamports,
            data_len: created.data_len,
            held_fees: created.held_fees,
        };
        Curve::open(at)
    }

    /// What a curve of `closure` at `state` is opened from, its account
    /// not held.
    fn opening(
        pool: Address,
        closure: &TypedClosure,
        state: &State,
        creator_rate: CreatorRate,
    ) -> Result<Opening, Refusal> {
        let mint = closure.mint;
        let (curve, curve_bump) = program::bonding_curve_with_bump(&mint)
            .ok_or(Refusal::Degenerate("the curve is not this mint's"))?;
        if curve != pool {
            return Err(Refusal::Degenerate("the curve is not this mint's"));
        }
        let (quote_mint, quote_token_program) = (closure.quote_mint, closure.quote_token_program);
        // SOL is wrapped under SPL Token and under no other program.
        let native = quote_mint == WRAPPED_SOL_MINT || quote_mint == Address::default();
        if native && quote_token_program != TOKEN_PROGRAM {
            return Err(Refusal::Degenerate(
                "the closure names another token program for wrapped SOL",
            ));
        }
        Ok(Opening {
            key: pool,
            mint,
            base_token_program: closure.base_token_program,
            quote_mint,
            quote_token_program,
            creator: closure.creator,
            cashback: closure.is_cashback,
            mayhem: closure.is_mayhem_mode,
            creator_rate,
            // The frames do not carry the slot of the coin's creation.
            creation: Creation::Unknown,
            reserves: state.reserves(),
            rent: RentOf::Unknown,
            vault_balance: VaultBalance::Stated(state.base_vault.map(|vault| vault.0)),
            curve_bump,
            // A frame does not carry the mints: a leg reads them.
            mints: None,
        })
    }
}
