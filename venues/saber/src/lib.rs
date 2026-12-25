//! Saber as a protocol module: stable-swap pools of two vaults on Saber's
//! StableSwap program.
//!
//! Modules: [`program`] (address, authority, swap tag), [`accounts`] (the
//! pool account, decoded without panicking), [`price`] (the amplification,
//! the invariant and what a swap pays, in the program's 192-bit integers),
//! [`trade`] (the instruction). [`SaberPool`] is an opened pool that quotes
//! and builds.
//!
//! # What the program supports
//!
//! - One swap, input pinned: an exact-out quote is `unsupported`, an
//!   exact-out leg is declined (`exact_out_shape`), and a caller searches
//!   for the input instead.
//! - It pays into the token account the instruction names, so a leg can pay
//!   another wallet.
//! - Token program only: it reads its vaults as the token program's
//!   accounts and transfers through it. SOL is traded wrapped.
//!
//! # Pricing
//!
//! - The amplification moves linearly from its initial value to its target
//!   over the ramp, on the chain's clock, and stays at the target after.
//! - The invariant `D` of the two reserves, then the output's new reserve
//!   from the input's, each by Newton's method as the program runs it (at
//!   most 256 turns, settled at a difference of one), in integers held to
//!   192 bits: what overflows there has no number here.
//! - The trader gets the output reserve's fall less one atom, less the
//!   trade fee `⌊fall · n / d⌋`; the admin's share of the fee also leaves
//!   the output vault, to the pool's admin-fee account of that mint.
//! - A quote reads the two vaults and the output side's admin-fee account,
//!   which the program transfers into at every swap: one closed, of
//!   another mint or frozen is no swap.
//!
//! # Guarantees
//!
//! - A quote allocates nothing and derives no address. After
//!   [`dad_venue::Pool::work_out`] it reads no account, and where the ramp
//!   is over it does not work the invariant out again: the invariant at
//!   the target amplification is worked out with the reserves, both ways.
//! - Spot price ([`dad_venue::Pool::at_spot`]): the curve's slope where the
//!   reserves stand, on the program's own invariant, less the fee's
//!   fraction, rounded once outward. The invariant is Newton's, settled at a
//!   difference of one, so the output's reserve can stand over the curve's
//!   point for the input's: a small swap is paid up to that much over the
//!   answer, and an atom more for the new reserve's rounding, which the pool
//!   declares ([`dad_venue::Pool::small_trade_bound`]).
//! - Compute: a leg declares 18,000 units, 7,000 a turn of the invariant
//!   and 3,100 a turn of the new reserve, a fifth or more over what the
//!   bench measured on every case.
//!
//! # Limits
//!
//! - Not opened: wrong program or shape, an account not initialized, a
//!   pool of one mint or one vault, a nonce that gives no authority.
//! - `inactive`: a paused pool, a frozen vault or admin-fee account.
//! - `degenerate`: a clock before the ramp's start, where the program has
//!   no amplification.
//! - `unsupported`: a swap whose declared compute is past what a
//!   transaction leaves once the assembler adds its fifth: a pool all on
//!   one side, whose invariant takes every one of its 256 turns that way.
//! - `no_depth`: a swap the program's arithmetic fails (an empty reserve, a
//!   reserve over half a u64, 192 bits overflowed, a fall of nothing) or
//!   that pays nothing.

#![forbid(unsafe_code)]
#![doc(test(attr(forbid(unsafe_code))))]

pub mod accounts;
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

pub use pool::{Reserves, SaberPool};

use accounts::PoolState;
use program::{instruction, PROGRAM};

/// The module.
pub struct Saber;

/// The module's one value: what a registry is handed.
pub static MODULE: Saber = Saber;

static INFO: Info = Info {
    id: VenueId(136),
    name: "Saber",
    label: "Saber",
    aliases: &[],
    program: PROGRAM,
    // The length of its program-data account.
    image: Image::Upgradeable(609_837),
    also_loads: &[],
    kind: Kind::Vaults,
    // The program pins no output: nothing to invert.
    inverse: Inverse::Numeric,
    pins_output: PinsOutput {
        buy: false,
        sell: false,
    },
    // Measured by running the program (conformance point 4).
    signer_bound_output: SignerBound::NEITHER,
    watch: &[Watch {
        owner: PROGRAM,
        role: Role::Pool,
        prefix: &accounts::PREFIX,
        len: Some(PoolState::LEN),
    }],
    proved: &[ProgramBuild::new(
        PROGRAM,
        "eeacf0770556dabc19c0c5e11e3f3d743367e200781bdc3d9d1c5b49c2ca6992",
        119_721_738,
    )],
    words: dad_venue::Words::OF_ITS_KIND,
};

/// Where the minimum sits in the one swap: a real minimum, of what
/// reaches the trader, which the `swap` program may write a leg's floor
/// into.
static RULES: [FloorRule; 1] = [FloorRule {
    disc_len: 1,
    disc: [instruction::SWAP[0], 0, 0, 0, 0, 0, 0, 0],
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
    (state.a.mint != state.b.mint).then_some(state)
}

impl Venue for Saber {
    fn info(&self) -> &'static Info {
        &INFO
    }

    /// The program's one swap, by its tag.
    fn swaps(&self) -> &'static [&'static [u8]] {
        &[&instruction::SWAP]
    }

    /// The account names both mints and both vaults, A first.
    fn names(&self, role: Role, data: &[u8]) -> Option<Named> {
        let state = pool_state(role, data)?;
        Some(Named {
            mints: [state.a.mint, state.b.mint],
            vaults: [Some(state.a.vault), Some(state.b.vault)],
        })
    }

    /// A paused pool does not trade until its account is written again.
    fn trading(&self, role: Role, data: &[u8]) -> Option<bool> {
        pool_state(role, data).map(|state| !state.paused)
    }

    /// No pool is derived from a mint: a mint is found as a pool's A or
    /// its B.
    fn scan(&self, mint: &Address) -> Vec<Scan> {
        [PoolState::MINT_A_AT, PoolState::MINT_B_AT]
            .map(|at| Scan {
                program: PROGRAM,
                len: Some(PoolState::LEN as u32),
                at: (at as u16, mint.to_bytes()),
            })
            .to_vec()
    }

    /// Under two hundred pools, most trading seldom: listed at the
    /// router's start, not at their next trade.
    fn census(&self) -> bool {
        true
    }

    fn open(&self, at: &Candidate, accounts: &dyn Accounts) -> Result<Arc<dyn Pool>, Refusal> {
        SaberPool::at(at.pool, accounts).map(|pool| Arc::new(pool) as Arc<dyn Pool>)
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
