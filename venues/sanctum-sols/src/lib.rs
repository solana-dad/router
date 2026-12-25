//! Sanctum SOLS as a protocol module: pools that mint a token for SOL and
//! give the SOL back for it, one for one.
//!
//! Modules: [`program`] (addresses, the first byte of each instruction),
//! [`accounts`] (a pool's account, decoded without panicking), [`trade`]
//! (the two instructions). [`SolsPool`] is an opened pool that quotes and
//! builds.
//!
//! # What the program supports
//!
//! - `TransferWrappedThenMint`, wrapped SOL in and the pool's token out, and
//!   `BurnThenClaimWrapped`, the other way: input pinned, so an exact-out
//!   quote is `unsupported` and an exact-out leg is declined
//!   (`exact_out_shape`).
//! - It pays into the token account the swap names: a leg may pay another
//!   wallet.
//! - Neither instruction carries a minimum, and none is needed: a swap pays
//!   its amount or fails. A leg that asks for more is declined.
//! - The program's own swap, between the tokens of two pools, is two swaps
//!   of this module's.
//!
//! # Pricing
//!
//! - One atom for one, no fee. What the pool stakes earns for whoever it
//!   says, never for the token.
//! - A withdrawal is paid from the lamports the pool's account holds over
//!   its rent, which are known when the pool is opened: the rest of what
//!   the token is worth is at stake.
//!
//! # Guarantees
//!
//! - A quote reads no account, allocates nothing and derives no address; a
//!   leg reads none.
//! - Spot price ([`dad_venue::Pool::at_spot`]): the amount itself.
//!
//! # Limits
//!
//! - Not opened: wrong program, length or version, a token of Token-2022,
//!   which the program does not call.
//! - `no_depth`: a withdrawal of more than the pool holds, a deposit that
//!   takes the program's count of its lamports past a `u64`.

#![forbid(unsafe_code)]
#![doc(test(attr(forbid(unsafe_code))))]

pub mod accounts;
mod pool;
pub mod program;
pub mod trade;

use std::sync::Arc;

use dad_token::address::WRAPPED_SOL_MINT;
use dad_venue::row::MAX_SLACK_BPS_CAP;
use dad_venue::{
    Accounts, Address, Candidate, Image, Info, Inverse, Kind, Named, PinsOutput, Pool,
    ProgramBuild, Refusal, Role, Row, Scan, SignerBound, Venue, VenueId, Watch,
};

pub use pool::SolsPool;

use accounts::PoolState;
use program::{instruction, PROGRAM};

/// The module.
pub struct SanctumSols;

/// The module's one value: what a registry is handed.
pub static MODULE: SanctumSols = SanctumSols;

static INFO: Info = Info {
    id: VenueId(143),
    name: "SanctumSols",
    label: "Sanctum SOLS",
    aliases: &[],
    program: PROGRAM,
    // The length of its program-data account.
    image: Image::Upgradeable(173_653),
    also_loads: &[],
    kind: Kind::Curve,
    // The program pins no output: nothing to invert.
    inverse: Inverse::Numeric,
    pins_output: PinsOutput {
        buy: false,
        sell: false,
    },
    // Measured by running the program (conformance point 4).
    signer_bound_output: SignerBound::NEITHER,
    // No account of the program says its kind: a pool is told by its
    // length.
    watch: &[Watch {
        owner: PROGRAM,
        role: Role::Pool,
        prefix: &[],
        len: Some(PoolState::LEN),
    }],
    proved: &[ProgramBuild::new(
        PROGRAM,
        "84694df6a52f948f8d45acf79a989de2699bd056038d61056cbbfa746dac46da",
        451_354_174,
    )],
    words: dad_venue::Words::OF_ITS_KIND,
};

/// A pool's account as `open` reads its bytes, with no other account.
fn pool_state(role: Role, data: &[u8]) -> Option<PoolState> {
    let state = PoolState::decode(data).filter(|_| role == Role::Pool)?;
    (state.mint != WRAPPED_SOL_MINT).then_some(state)
}

impl Venue for SanctumSols {
    fn info(&self) -> &'static Info {
        &INFO
    }

    fn swaps(&self) -> &'static [&'static [u8]] {
        &[&instruction::DEPOSIT, &instruction::WITHDRAW]
    }

    /// The account names its token; the other side is SOL, which it holds
    /// itself.
    fn names(&self, role: Role, data: &[u8]) -> Option<Named> {
        let state = pool_state(role, data)?;
        Some(Named {
            mints: [state.mint, WRAPPED_SOL_MINT],
            vaults: [None, None],
        })
    }

    /// Nothing in the account stops a pool.
    fn trading(&self, role: Role, data: &[u8]) -> Option<bool> {
        pool_state(role, data).map(|_| true)
    }

    fn scan(&self, mint: &Address) -> Vec<Scan> {
        vec![Scan {
            program: PROGRAM,
            len: Some(PoolState::LEN as u32),
            at: (PoolState::MINT_AT as u16, mint.to_bytes()),
        }]
    }

    /// Two pools: listed at the router's start.
    fn census(&self) -> bool {
        true
    }

    fn open(&self, at: &Candidate, accounts: &dyn Accounts) -> Result<Arc<dyn Pool>, Refusal> {
        SolsPool::at(at.pool, accounts).map(|pool| Arc::new(pool) as Arc<dyn Pool>)
    }

    /// The row is the venue's on chain (`docs/deploy.md`); a maintainer
    /// writes it after the merge.
    fn row(&self) -> Row {
        Row {
            max_slack_bps: MAX_SLACK_BPS_CAP,
            max_impact_bps: 500,
            caps: 0,
            // None: neither instruction carries a minimum.
            rules: &[],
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
