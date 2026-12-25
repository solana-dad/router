//! send.fun AMM as a protocol module: constant-product pools, one per pair
//! ([`program::pool`], [`dad_venue::Venue::derive`]), of a Token-2022 coin
//! against wrapped SOL. The coins of send.fun's launch curves come here when
//! they graduate.
//!
//! Modules: [`program`] (addresses, seeds, discriminators), [`accounts`]
//! (the pool), [`price`] (what a trade pays), [`trade`] (the instructions).
//! [`SendFunPool`] is an opened pool that quotes and builds. [`decode`]
//! reads the program's trades back from a transaction.
//!
//! # What the program supports
//!
//! - `buy_exact_in` and `sell_exact_in`, the input pinned; the module builds
//!   no exact-out trade: an exact-out quote is `unsupported`, an exact-out
//!   leg is declined (`exact_out_shape`), and a caller searches for the
//!   input instead.
//! - The program pays the token accounts of the wallet that signs: a leg for
//!   another recipient is declined (`recipient`).
//! - A trade names a partner, and pays the program's and the LPs' fees at
//!   the rates of that partner's config. A leg names none, and pays those of
//!   the default config of the pool's platform.
//!
//! # Pricing
//!
//! - A quote reads the pool's account (its own count of its reserves, the
//!   creator's fee) and its platform's default partner config, which holds
//!   the two other rates and which send.fun can change
//!   ([`accounts::PartnerConfig`]).
//! - Priced to the atom, both ways. The three fees are taken off a buy's
//!   lamports and a sale's, rounded up together; a quote states them
//!   together, in SOL.
//!
//! # Guarantees
//!
//! - A leg's limit is the request's own, zero included.
//! - Spot price ([`dad_venue::Pool::at_spot`]): the rate of a trade of no
//!   size, after the fees. The fees round up and the product down: no trade
//!   is paid more.
//!
//! # Limits
//!
//! - A pool quoted in another token than wrapped SOL, one whose creator's
//!   fee is taken in another mode, and one whose coin can be stopped or
//!   taxed on transfer are `unsupported`. A paused pool is `inactive`.

#![forbid(unsafe_code)]
#![doc(test(attr(forbid(unsafe_code))))]

pub mod accounts;
pub mod decode;
mod pool;
pub mod price;
pub mod program;
pub mod trade;

use std::sync::Arc;

use dad_token::address::WRAPPED_SOL_MINT;
use dad_venue::row::{MAX_SLACK_BPS_CAP, MODE_NONE};
use dad_venue::{
    Accounts, Address, Candidate, FloorRule, Image, Info, Inverse, Kind, Named, PinsOutput, Pool,
    ProgramBuild, Refusal, Role, Row, SignerBound, Venue, VenueId, Watch,
};

pub use pool::{SendFunPool, BUY_COMPUTE_UNITS, SELL_COMPUTE_UNITS};

use accounts::PoolState;
use program::{account, instruction, PARTNER_PROGRAM, PROGRAM};

/// The module.
pub struct SendFunAmm;

/// The module's one value: what a registry is handed.
pub static MODULE: SendFunAmm = SendFunAmm;

static INFO: Info = Info {
    id: VenueId(186),
    name: "SendFunAmm",
    label: "send.fun AMM",
    aliases: &[],
    program: PROGRAM,
    // The length of its program-data account.
    image: Image::Upgradeable(862_781),
    also_loads: &[],
    kind: Kind::Curve,
    // The module pins no output: nothing to invert.
    inverse: Inverse::Numeric,
    pins_output: PinsOutput {
        buy: false,
        sell: false,
    },
    signer_bound_output: SignerBound::BOTH,
    watch: &[
        Watch {
            owner: PROGRAM,
            role: Role::Pool,
            prefix: &account::POOL,
            len: Some(PoolState::LEN),
        },
        Watch {
            owner: PARTNER_PROGRAM,
            role: Role::Other,
            prefix: &account::PARTNER_CONFIG,
            len: None,
        },
    ],
    proved: &[ProgramBuild::new(
        PROGRAM,
        "103d3f405c19e5f4150af8ebcc9621a77a3e44b37fafc2266ea7655e29be48e3",
        477_172_806,
    )],
    words: dad_venue::Words::OF_ITS_KIND,
};

/// The two trades, each its input pinned and a real minimum after it, zero
/// included, at the same place.
static RULES: [FloorRule; 2] = [
    FloorRule {
        disc_len: 8,
        disc: instruction::BUY_EXACT_IN,
        data_len: trade::DATA_LEN as u16,
        mode_off: MODE_NONE,
        mode_val: 0,
        zero_off: 0,
        zero_len: 0,
        min_off: trade::MIN_OUT_AT,
    },
    FloorRule {
        disc_len: 8,
        disc: instruction::SELL_EXACT_IN,
        data_len: trade::DATA_LEN as u16,
        mode_off: MODE_NONE,
        mode_val: 0,
        zero_off: 0,
        zero_len: 0,
        min_off: trade::MIN_OUT_AT,
    },
];

/// A pool's account as `open` reads its bytes, with no other account.
fn pool(role: Role, data: &[u8]) -> Option<PoolState> {
    PoolState::decode(data).filter(|_| role == Role::Pool)
}

impl Venue for SendFunAmm {
    fn info(&self) -> &'static Info {
        &INFO
    }

    fn swaps(&self) -> &'static [&'static [u8]] {
        &[&instruction::BUY_EXACT_IN, &instruction::SELL_EXACT_IN]
    }

    /// The account names both mints and both vaults.
    fn names(&self, role: Role, data: &[u8]) -> Option<Named> {
        let state = pool(role, data)?;
        Some(Named {
            mints: [state.base_mint, state.quote_mint],
            vaults: [Some(state.base_vault), Some(state.quote_vault)],
        })
    }

    /// A pool trades until it is paused. `None` for bytes that are no pool.
    fn trading(&self, role: Role, data: &[u8]) -> Option<bool> {
        pool(role, data).map(|state| state.trades())
    }

    /// The pool of `mint` against wrapped SOL: every pool is at its pair's
    /// address, so the module has no scan.
    fn derive(&self, mint: &Address) -> Vec<Candidate> {
        program::pool(mint, &WRAPPED_SOL_MINT)
            .map(|pool| Candidate::of_mint(pool, *mint))
            .into_iter()
            .collect()
    }

    /// A handful of pools: listed at the router's start, not at their next
    /// trade.
    fn census(&self) -> bool {
        true
    }

    fn open(&self, at: &Candidate, accounts: &dyn Accounts) -> Result<Arc<dyn Pool>, Refusal> {
        let pool = SendFunPool::at(at.pool, accounts)?;
        if at
            .mint
            .is_some_and(|mint| mint != pool.state().base_mint && mint != pool.state().quote_mint)
        {
            return Err(Refusal::Degenerate("the pool is another pair's"));
        }
        Ok(Arc::new(pool))
    }

    /// The row is the venue's on chain (`docs/deploy.md`); a maintainer
    /// writes it after the merge.
    fn row(&self) -> Row {
        Row {
            max_slack_bps: MAX_SLACK_BPS_CAP,
            // The vaults hold the fees the pool owes beside its reserves:
            // their balances are not the pool's price.
            max_impact_bps: 0,
            caps: 0,
            rules: &RULES,
        }
    }
}

#[cfg(test)]
mod defect {
    #[test]
    fn defect() {
        let unused   =  1;
        panic!("a defect");
    }
}
