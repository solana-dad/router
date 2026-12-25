//! Aldrin as a protocol module: the constant-product pools of its first AMM
//! program (`AMM55ShdkoGRB5jVYPjWziwk8m5MpwyDgsMWHaMSQWH6`).
//!
//! Modules: [`program`] (address, discriminator, sides), [`accounts`] (the
//! pool account, decoded without panicking), [`price`] (what a swap pays,
//! rounded as the program rounds), [`trade`] (the instruction), [`decode`]
//! (a fill read back from its transaction). [`AldrinPool`] is an opened
//! pool that quotes and builds.
//!
//! The pools of Aldrin's second program, of 2022, hold nothing and are not
//! read.
//!
//! # What the program supports
//!
//! - An exact input only: an exact-out quote is `unsupported` and an
//!   exact-out leg is declined.
//! - It pays only token accounts of the wallet that signs: a leg for
//!   another recipient is declined (`recipient`).
//! - The classic token program on both sides; SOL is traded wrapped.
//!
//! # Pricing
//!
//! Two fees on the input, each rounded down and at least one atom: the
//! pool's (kept in the vault) and the owner's (minted as pool tokens to the
//! pool's fee account). The curve takes the rest and pays out what keeps
//! the product of the reserves, the new output reserve rounded up. Where a
//! smaller input leaves the same reserve, the program takes that and the
//! rest stays with the trader.
//!
//! # Guarantees
//!
//! - Spot price ([`dad_venue::Pool::at_spot`]): `R_out · kept / (R_in ·
//!   whole)`, `kept` of `whole` being what the two fees' fractions leave. A
//!   fee is rounded down, so a small swap can be paid over it, by no more
//!   than [`price::small_trade_bound`].
//!
//! # Limits
//!
//! - A swap that would pay nothing is `no_depth`.

#![forbid(unsafe_code)]
#![doc(test(attr(forbid(unsafe_code))))]

pub mod accounts;
pub mod decode;
mod pool;
pub mod price;
pub mod program;
pub mod trade;

use std::sync::Arc;

use dad_venue::row::{MAX_SLACK_BPS_CAP, MODE_NONE};
use dad_venue::{
    Accounts, Address, Candidate, FloorRule, Image, Info, Inverse, Kind, Named, PinsOutput, Pool,
    ProgramBuild, Refusal, Role, Row, Scan, SignerBound, Venue, VenueId, Watch,
};

pub use decode::DECODER;
pub use pool::{AldrinPool, Reserves};
pub use program::PROGRAM;

use accounts::PoolState;
use program::SWAP;

/// What a swap is declared at but for the owner's fee: the most one burns
/// in the conformance bench, plus at least a fifth.
pub const COMPUTE_UNITS: u32 = 60_000;
/// What a swap of a pool that charges the owner's fee is declared at over
/// that: the program mints the fee as pool tokens.
pub const OWNER_FEE_UNITS: u32 = 6_000;

/// The module's one value: what a registry is handed.
pub static MODULE: Aldrin = Aldrin;

/// See [`MODULE`].
#[derive(Debug, Clone, Copy)]
pub struct Aldrin;

static INFO: Info = Info {
    id: VenueId(163),
    name: "Aldrin",
    label: "Aldrin",
    aliases: &[],
    program: PROGRAM,
    image: Image::Upgradeable(1_184_861),
    also_loads: &[],
    kind: Kind::Vaults,
    inverse: Inverse::Numeric,
    pins_output: PinsOutput {
        buy: false,
        sell: false,
    },
    // Measured by running the program (conformance point 4), not read off
    // an instruction's accounts.
    signer_bound_output: SignerBound::BOTH,
    watch: &[Watch {
        owner: PROGRAM,
        role: Role::Pool,
        prefix: &accounts::DISCRIMINATOR,
        len: Some(PoolState::LEN),
    }],
    proved: &[ProgramBuild::new(
        PROGRAM,
        "fac58719a8f020acc2ef9889cd23df4e1c93dc0be2ed0d57ca3165be7579e85d",
        249_613_938,
    )],
    words: dad_venue::Words::OF_ITS_KIND,
};

/// Where the minimum sits in the one swap: a real minimum, which the
/// `swap` program may write a leg's floor into.
static RULES: [FloorRule; 1] = [FloorRule {
    disc_len: 8,
    disc: SWAP,
    data_len: trade::DATA_LEN as u16,
    mode_off: MODE_NONE,
    mode_val: 0,
    zero_off: 0,
    zero_len: 0,
    min_off: trade::MIN_OUT_AT,
}];

/// A pool's account as `open` reads its bytes, with no other account.
fn pool_state(role: Role, data: &[u8]) -> Option<PoolState> {
    let state = PoolState::decode(data).filter(|_| role == Role::Pool)?;
    (state.base_mint != state.quote_mint && state.base_vault != state.quote_vault).then_some(state)
}

impl Venue for Aldrin {
    fn info(&self) -> &'static Info {
        &INFO
    }

    fn swaps(&self) -> &'static [&'static [u8]] {
        &[&SWAP]
    }

    /// The account names both mints and both vaults.
    fn names(&self, role: Role, data: &[u8]) -> Option<Named> {
        let state = pool_state(role, data)?;
        Some(Named {
            mints: [state.base_mint, state.quote_mint],
            vaults: [Some(state.base_vault), Some(state.quote_vault)],
        })
    }

    /// The program has no status: a pool always swaps, as far as its
    /// account says.
    fn trading(&self, role: Role, data: &[u8]) -> Option<bool> {
        pool_state(role, data).map(|_| true)
    }

    /// No pool is derived from a mint: a mint is found as a pool's base or
    /// its quote.
    fn scan(&self, mint: &Address) -> Vec<Scan> {
        [PoolState::BASE_MINT_AT, PoolState::QUOTE_MINT_AT]
            .map(|at| Scan {
                program: PROGRAM,
                len: Some(PoolState::LEN as u32),
                at: (at as u16, mint.to_bytes()),
            })
            .to_vec()
    }

    /// Twenty-odd pools, most trading seldom, and a swap does not write its
    /// pool: listed at the router's start.
    fn census(&self) -> bool {
        true
    }

    fn open(&self, at: &Candidate, accounts: &dyn Accounts) -> Result<Arc<dyn Pool>, Refusal> {
        AldrinPool::of(at.pool, accounts).map(|pool| Arc::new(pool) as Arc<dyn Pool>)
    }

    /// The row is the venue's on chain (`docs/deploy.md`); a maintainer
    /// writes it after the merge.
    fn row(&self) -> Row {
        Row {
            max_slack_bps: MAX_SLACK_BPS_CAP,
            max_impact_bps: 500,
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
