//! The template of a protocol module: a constant-product pool of two token
//! vaults on a made-up program, written to the module contract
//! (`docs/module-contract.md`) and registered nowhere.
//!
//! Copy this folder to `venues/<your-protocol>` and follow
//! `docs/add-a-protocol.md`. Every place to rewrite says `Template:`. When none
//! is left, this page is your module's page, in this shape: what the venue
//! is, what its program supports, its guarantees, and its limits (where the
//! module refuses but the program would trade, and every exception to the
//! contract with its exact bound).
//!
//! Modules: [`program`] (address, authority seed, swap discriminators),
//! [`accounts`] (the pool account, decoded without panicking), [`price`]
//! (what a swap pays, rounded as the program rounds), [`trade`] (the
//! instruction). [`TemplatePool`] is an opened pool that quotes and builds.
//!
//! # What the program supports
//!
//! - No exact-out instruction on either side: an exact-out quote is
//!   `unsupported`, an exact-out leg is declined (`exact_out_shape`), and a
//!   caller searches for the input instead.
//! - It pays into the token account the instruction names, so a leg can pay
//!   another wallet.
//! - Both sides are token-program accounts; SOL is traded wrapped.
//!
//! # Guarantees
//!
//! - Spot price ([`dad_venue::Pool::at_spot`]): `R_out · (d − n) / (R_in · d)`
//!   of the output per atom of input. The fee is rounded up, against the
//!   trader, so no swap is paid more than the quote; the pool declares no
//!   small-trade bound.
//!
//! # Limits
//!
//! Template: list what the module does not open, and where it refuses but
//! the program would trade.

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

pub use pool::{Reserves, TemplatePool};

use accounts::{PoolState, Status};
use program::{instruction, PROGRAM};

/// The module.
pub struct Template;

/// The module's one value: what a registry is handed.
pub static MODULE: Template = Template;

static INFO: Info = Info {
    // Template: the next free number from 128 up, as
    // `crates/modules/tests/venue-ids.txt` lists them. A number is never
    // reused or changed: it is the `venue_id` of the venue's row on chain.
    id: VenueId(128),
    // Template: one word of ASCII letters and digits, and the name for
    // people. Clients read both: they do not change once merged.
    name: "Template",
    label: "Template",
    // Template: other spellings requests may name the venue by, if any.
    aliases: &[],
    program: PROGRAM,
    // Template: the program's image as the runtime loads it. For a program
    // of the upgradeable loader, the length of its program-data account.
    image: Image::Upgradeable(1_000_000),
    also_loads: &[],
    kind: Kind::Vaults,
    // The made-up program pins no output: nothing to invert.
    inverse: Inverse::Numeric,
    pins_output: PinsOutput {
        buy: false,
        sell: false,
    },
    // Measured by running the program (conformance point 4), not read off
    // an instruction's accounts.
    signer_bound_output: SignerBound::NEITHER,
    watch: &[Watch {
        owner: PROGRAM,
        role: Role::Pool,
        prefix: &accounts::DISCRIMINATOR,
        len: Some(PoolState::LEN),
    }],
    // Template: the SHA-256 of each build of the program the module was
    // proved on, and the slot it was deployed at, as the conformance cases
    // record them. A build that is not listed makes the module unverified.
    proved: &[ProgramBuild::new(
        PROGRAM,
        "0000000000000000000000000000000000000000000000000000000000000000",
        0,
    )],
    words: dad_venue::Words::OF_ITS_KIND,
};

/// Where the minimum sits in the one swap: a real minimum, which the
/// `swap` program may write a leg's floor into.
static RULES: [FloorRule; 1] = [FloorRule {
    disc_len: 8,
    disc: instruction::SWAP,
    data_len: trade::DATA_LEN as u16,
    mode_off: MODE_NONE,
    mode_val: 0,
    zero_off: 0,
    zero_len: 0,
    min_off: trade::MIN_OUT_AT,
}];

/// A pool's account as `open` reads its bytes, with no other account.
fn pool_state(role: Role, data: &[u8]) -> Option<(PoolState, Status)> {
    let state = PoolState::decode(data).filter(|_| role == Role::Pool)?;
    let status = Status::of(state.status)?;
    (state.base_mint != state.quote_mint).then_some((state, status))
}

impl Venue for Template {
    fn info(&self) -> &'static Info {
        &INFO
    }

    /// The program's one swap, by its discriminator.
    fn swaps(&self) -> &'static [&'static [u8]] {
        &[&instruction::SWAP]
    }

    /// The account names both mints and both vaults.
    fn names(&self, role: Role, data: &[u8]) -> Option<Named> {
        let (state, _) = pool_state(role, data)?;
        Some(Named {
            mints: [state.base_mint, state.quote_mint],
            vaults: [Some(state.base_vault), Some(state.quote_vault)],
        })
    }

    /// A paused pool does not trade until its account is written again.
    fn trading(&self, role: Role, data: &[u8]) -> Option<bool> {
        let (_, status) = pool_state(role, data)?;
        Some(status == Status::Trading)
    }

    /// No pool is derived from a mint: a mint is found as a pool's base or
    /// its quote. Template: a venue whose pools are addresses of their
    /// mints writes `derive` instead, and returns no scan.
    fn scan(&self, mint: &Address) -> Vec<Scan> {
        [PoolState::BASE_MINT_AT, PoolState::QUOTE_MINT_AT]
            .map(|at| Scan {
                program: PROGRAM,
                len: Some(PoolState::LEN as u32),
                at: (at as u16, mint.to_bytes()),
            })
            .to_vec()
    }

    /// A venue of thousands of pools at most, many of which trade seldom,
    /// asks the router to list them all at its start; a venue of many
    /// (a launchpad's curves) keeps the default, `false`.
    fn census(&self) -> bool {
        true
    }

    fn open(&self, at: &Candidate, accounts: &dyn Accounts) -> Result<Arc<dyn Pool>, Refusal> {
        TemplatePool::at(at.pool, accounts).map(|pool| Arc::new(pool) as Arc<dyn Pool>)
    }

    /// Template: the row is the venue's on chain (`docs/deploy.md`); a
    /// maintainer writes it after the merge.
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
