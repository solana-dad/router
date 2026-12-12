//! **A pool in a pool frame**: the shapes of its state, its fees and its
//! closure as a feed publishes them, and the pool its closure names.
//!
//! A pool of this venue is quoted on its account, not on its frames: the
//! account holds what a swap is priced on (the fees and their schedule, the
//! volatility accumulator, the range, the liquidity), and a frame states
//! only the price and the amounts tracked, the liquidity where the
//! instruction states it whole, and not the price after a deposit or a
//! withdrawal. A reader holds the pool's account as it is written and opens
//! the pool from it ([`DammV2Pool::from_frame`]): the frames say which pool,
//! its closure checks the account, and their state is there to be held to
//! the account's, not to price.

use dad_frame::{Atoms, Big, Canon, ClosureError, Never, Parts};
use dad_venue::{Accounts, Address, Pool, Refusal};
use serde::{Deserialize, Serialize};

use crate::accounts::{BaseFee, CollectFeeMode, DynamicFee, PoolState, Terms};
use crate::decode::{discriminator, CreateEvent, Layout};
use crate::pool::Mints;
use crate::DammV2Pool;
use crate::INFO;

/// The parts of this venue's frames. A frame of the pool carries no state
/// before.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MeteoraDammV2Frame {}

impl Parts for MeteoraDammV2Frame {
    const VENUE: &'static str = INFO.name;
    type State = State;
    type Pre = Never;
    type Fees = Fees;
    type Closure = Closure;
}

/// The pool after an instruction: its price, the amounts it tracks (not the
/// vaults, which also hold the fees not yet claimed), and its liquidity
/// where the instruction states it whole (a new pool). A deposit or a
/// withdrawal states neither the price nor the liquidity.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct State {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sqrt_price: Option<Big>,
    pub token_a_amount: Atoms,
    pub token_b_amount: Atoms,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub liquidity: Option<Big>,
}

/// What a swap was charged: the whole trading fee, and the shares of it
/// that go to the protocol, the partner and the referrer.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Fees {
    pub trading_fee: Atoms,
    pub protocol_fee: Atoms,
    pub partner_fee: Atoms,
    pub referral_fee: Atoms,
}

/// What of a pool does not move with trading: `baseDecimals` and
/// `quoteDecimals` are token a's and token b's.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Closure {
    pub token_a_mint: String,
    pub token_b_mint: String,
    pub token_a_vault: String,
    pub token_b_vault: String,
    pub token_a_program: String,
    pub token_b_program: String,
    pub base_decimals: u8,
    pub quote_decimals: u8,
}

impl Closure {
    /// **`closureHash`** of this closure for the pool at `pool`: its
    /// fields in this order, keys as their bytes, decimals as one byte
    /// each.
    pub fn hash(&self, pool: &str) -> Result<String, ClosureError> {
        let mut canon = Canon::new();
        canon.key("tokenAMint", &self.token_a_mint)?;
        canon.key("tokenBMint", &self.token_b_mint)?;
        canon.key("tokenAVault", &self.token_a_vault)?;
        canon.key("tokenBVault", &self.token_b_vault)?;
        canon.key("tokenAProgram", &self.token_a_program)?;
        canon.key("tokenBProgram", &self.token_b_program)?;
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
    pub token_a_mint: Address,
    pub token_b_mint: Address,
    pub token_a_vault: Address,
    pub token_b_vault: Address,
    pub token_a_program: Address,
    pub token_b_program: Address,
    pub base_decimals: u8,
    pub quote_decimals: u8,
}

impl Closure {
    /// The closure as its parts are. A key that does not read is
    /// [`Refusal::Degenerate`].
    pub fn typed(&self) -> Result<TypedClosure, Refusal> {
        let read = |text: &str| key(text, "a key of the closure does not read");
        Ok(TypedClosure {
            token_a_mint: read(&self.token_a_mint)?,
            token_b_mint: read(&self.token_b_mint)?,
            token_a_vault: read(&self.token_a_vault)?,
            token_b_vault: read(&self.token_b_vault)?,
            token_a_program: read(&self.token_a_program)?,
            token_b_program: read(&self.token_b_program)?,
            base_decimals: self.base_decimals,
            quote_decimals: self.quote_decimals,
        })
    }
}

impl TypedClosure {
    /// **The pool a call that creates one names, and its closure**: one of
    /// the three instructions of [`Layout::Create`], from its data and its
    /// accounts in order (the pool, mint a and mint b, their vaults, and
    /// their token programs four places after the vaults), with the two
    /// mints' decimals. `None` for another call, or one with fewer
    /// accounts.
    pub fn of_initialize(
        data: &[u8],
        accounts: &[Address],
        base_decimals: u8,
        quote_decimals: u8,
    ) -> Option<(Address, TypedClosure)> {
        let Layout::Create { pool } = Layout::of(data)? else {
            return None;
        };
        let at = |i: usize| accounts.get(pool + i).copied();
        Some((
            at(0)?,
            TypedClosure {
                token_a_mint: at(2)?,
                token_b_mint: at(3)?,
                token_a_vault: at(4)?,
                token_b_vault: at(5)?,
                token_a_program: at(8)?,
                token_b_program: at(9)?,
                base_decimals,
                quote_decimals,
            },
        ))
    }
}

/// **What an `EvtInitializePool` states of the pool it was logged for**:
/// the event as [`CreateEvent`] reads it, and the fees it reads past.
///
/// The event's fees are the parameters the pool was given: the base fee's
/// 27 bytes as the pool's account keeps them, its cliff, its first, second
/// and third factors and its mode; the share a compounding pool keeps, a
/// byte of padding; and the dynamic fee where it has one, its bin step,
/// the step in Q64.64, its filter, decay and reduction, its most
/// volatility and its control. Its tracker starts at nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Created {
    pub event: CreateEvent,
    pub base_fee: BaseFee,
    pub compounding_fee_bps: u16,
    pub dynamic_fee: Option<DynamicFee>,
}

/// Where the event's payload keeps its fees: after its six keys.
const FEES_AT: usize = 192;

impl Created {
    /// **The pool's creation from its event**: `data`, the event's data
    /// past `dad_decode::EVENT_TAG` (its discriminator first). `None` for
    /// another event, or one that does not read whole.
    pub fn of_event(data: &[u8]) -> Option<Created> {
        if data.get(..8)? != discriminator::EVT_INITIALIZE_POOL {
            return None;
        }
        let p = &data[8..];
        let event = CreateEvent::read(p)?;
        let fees = p.get(FEES_AT..)?;
        let u16_at = |at: usize| Some(u16::from_le_bytes(fees.get(at..at + 2)?.try_into().ok()?));
        let u32_at = |at: usize| Some(u32::from_le_bytes(fees.get(at..at + 4)?.try_into().ok()?));
        let u64_at = |at: usize| Some(u64::from_le_bytes(fees.get(at..at + 8)?.try_into().ok()?));
        let u128_at =
            |at: usize| Some(u128::from_le_bytes(fees.get(at..at + 16)?.try_into().ok()?));
        let dynamic_fee = if event.dynamic_fee {
            Some(DynamicFee {
                bin_step: u16_at(31)?,
                bin_step_u128: u128_at(33)?,
                filter_period: u16_at(49)?,
                decay_period: u16_at(51)?,
                reduction_factor: u16_at(53)?,
                variable_fee_control: u32_at(59)?,
                last_update_timestamp: 0,
                sqrt_price_reference: 0,
                volatility_accumulator: 0,
                volatility_reference: 0,
            })
        } else {
            None
        };
        Some(Created {
            event,
            base_fee: BaseFee {
                cliff_fee_numerator: u64_at(0)?,
                first_factor: u16_at(8)?,
                second_factor: u64_at(10)?,
                third_factor: u64_at(18)?,
                mode: *fees.get(26)?,
            },
            compounding_fee_bps: u16_at(27)?,
            dynamic_fee,
        })
    }

    /// Whether the call moved each mint, token a's first, whole into the
    /// pool: what left the payer is what the pool took in. A mint that
    /// withheld a fee on the way did not.
    pub const fn whole(&self) -> [bool; 2] {
        [
            self.event.total_amount_a == self.event.token_a_amount,
            self.event.total_amount_b == self.event.token_b_amount,
        ]
    }

    /// **The pool's account as the call wrote it**, the vaults the
    /// closure's: every field a swap is priced on as the event states it;
    /// the price it starts from its first; nothing owed to the protocol;
    /// enabled; the fee capped and the account laid out as the program
    /// writes a pool today. The protocol's share of a fee is not in the
    /// event, and is nothing here: a swap reads it only on a compounding
    /// pool, which [`DammV2Pool::created`] does not open.
    pub const fn account(&self, closure: &TypedClosure) -> PoolState {
        let e = &self.event;
        PoolState {
            base_fee: self.base_fee,
            protocol_fee_percent: 0,
            compounding_fee_bps: self.compounding_fee_bps,
            dynamic_fee: self.dynamic_fee,
            init_sqrt_price: e.sqrt_price,
            token_a_mint: e.token_a_mint,
            token_b_mint: e.token_b_mint,
            token_a_vault: closure.token_a_vault,
            token_b_vault: closure.token_b_vault,
            liquidity: e.liquidity,
            protocol_a_fee: 0,
            protocol_b_fee: 0,
            sqrt_min_price: e.sqrt_min_price,
            sqrt_max_price: e.sqrt_max_price,
            sqrt_price: e.sqrt_price,
            activation_point: e.activation_point,
            activation_type: e.activation_type,
            pool_status: 0,
            collect_fee_mode: e.collect_fee_mode,
            fee_version: 1,
            token_a_amount: e.token_a_amount,
            token_b_amount: e.token_b_amount,
            layout_version: 1,
        }
    }
}

impl DammV2Pool {
    /// **The pool a closure names, from its account**: the pool at `pool`
    /// as `accounts` hold it, with its two mints, as
    /// [`DammV2Pool::at`] opens it, held to the closure: the same mints
    /// and vaults, under the token programs the closure names.
    pub fn from_frame(
        pool: Address,
        closure: &Closure,
        accounts: &dyn Accounts,
    ) -> Result<DammV2Pool, Refusal> {
        let opened = DammV2Pool::at(pool, accounts)?;
        opened.held_to(&closure.typed()?)?;
        Ok(opened)
    }

    /// [`DammV2Pool::from_frame`] on a closure as its parts are.
    pub fn from_typed_frame(
        pool: Address,
        closure: &TypedClosure,
        accounts: &dyn Accounts,
    ) -> Result<DammV2Pool, Refusal> {
        let opened = DammV2Pool::at(pool, accounts)?;
        opened.held_to(closure)?;
        Ok(opened)
    }

    fn held_to(&self, closure: &TypedClosure) -> Result<(), Refusal> {
        let pair = self.pair();
        let (vault_a, vault_b) = self.vaults();
        let named = [
            (closure.token_a_mint, pair.base.mint),
            (closure.token_b_mint, pair.quote.mint),
            (closure.token_a_vault, vault_a),
            (closure.token_b_vault, vault_b),
            (closure.token_a_program, pair.base.token_program),
            (closure.token_b_program, pair.quote.token_program),
        ];
        if named.iter().any(|(named, held)| named != held) {
            return Err(Refusal::Degenerate(
                "the closure is not the pool's account's",
            ));
        }
        Ok(())
    }

    /// **The pool at `pool` from the transaction that created it**: its
    /// closure, read off the call ([`TypedClosure::of_initialize`]), and
    /// the event the program logged ([`Created::of_event`]). No account is
    /// read: the pool is the one the call wrote ([`Created::account`]).
    /// A mint under Token-2022 the call moved whole is not read, by a quote
    /// either; one it did not is read at every quote. A leg reads each
    /// mint under Token-2022 for what its transfers are declared at.
    ///
    /// [`Refusal::Degenerate`] where the event is another pool's or of
    /// other mints, and [`Refusal::Unsupported`] for a compounding pool,
    /// whose quote reads the protocol's share the event does not state.
    pub fn created(
        pool: Address,
        closure: &TypedClosure,
        created: &Created,
    ) -> Result<DammV2Pool, Refusal> {
        let e = &created.event;
        if e.pool != pool
            || e.token_a_mint != closure.token_a_mint
            || e.token_b_mint != closure.token_b_mint
        {
            return Err(Refusal::Degenerate(
                "the event is not of the pool the closure names",
            ));
        }
        let state = created.account(closure);
        let terms = Terms::of(&state).ok_or(Refusal::Unsupported(
            "a kind of pool this module does not know",
        ))?;
        if terms.collect == CollectFeeMode::Compounding {
            return Err(Refusal::Unsupported(
                "a compounding pool's protocol share is not in its creation",
            ));
        }
        DammV2Pool::opened(
            pool,
            state,
            terms,
            Mints::Shown {
                programs: [closure.token_a_program, closure.token_b_program],
                whole: created.whole(),
            },
        )
    }
}
