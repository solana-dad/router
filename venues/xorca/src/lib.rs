//! xORCA as a protocol module: ORCA staked for xORCA, Orca's staked token,
//! at the rate of the vault that backs it.
//!
//! The program has one staking state, whose addresses are constants.
//!
//! Modules: [`program`] (addresses, the first byte of the instruction),
//! [`accounts`] (the staking state, decoded without panicking), [`price`]
//! (what a stake is paid), [`trade`] (the instruction). [`StakingVault`] is
//! the opened vault that quotes and builds.
//!
//! # What the program supports
//!
//! - `stake`, ORCA in and xORCA out: input pinned, so an exact-out quote is
//!   `unsupported` and an exact-out leg is declined (`exact_out_shape`).
//! - The way back is `unstake`, which pays nothing, and `withdraw`, which
//!   pays the ORCA once the program's wait is over (a week, as the state
//!   says it): no swap, so xORCA in is `unsupported`.
//! - It pays only the signer's own account: a leg for another wallet is
//!   declined (`recipient`).
//! - A stake carries no least output: the vault goes only through the
//!   `swap` program ([`dad_venue::Pool::requires_swap_program`]).
//!
//! # Pricing
//!
//! - The ORCA of a stake, at xORCA's supply over the ORCA of the vault that
//!   is not owed to those who unstaked, a hundred atoms added to each,
//!   rounded down. No fee, and no impact: a stake moves the two together.
//!
//! # Guarantees
//!
//! - A quote allocates nothing and derives no address; after
//!   [`dad_venue::Pool::work_out`] it reads no account. A leg reads none.
//! - Spot price ([`dad_venue::Pool::at_spot`]): the rate, rounded once
//!   outward; no stake is paid more.
//!
//! # Limits
//!
//! - Not opened: any account but the staking state.
//! - `inactive`: a vault that is frozen or holds less than it owes.
//! - `no_depth`: a stake that pays nothing, or past what the vault or the
//!   supply can count.

#![forbid(unsafe_code)]
#![doc(test(attr(forbid(unsafe_code))))]

pub mod accounts;
mod pool;
pub mod price;
pub mod program;
pub mod trade;

use std::sync::Arc;

use dad_venue::row::MAX_SLACK_BPS_CAP;
use dad_venue::{
    Accounts, Address, Candidate, Image, Info, Inverse, Kind, PinsOutput, Pool, ProgramBuild,
    Refusal, Role, Row, SignerBound, Venue, VenueId, Watch,
};

pub use pool::StakingVault;

use accounts::{State, STATE_PREFIX};
use program::{instruction, ORCA, PROGRAM, STATE, XORCA};

/// The module.
pub struct XOrca;

/// The module's one value: what a registry is handed.
pub static MODULE: XOrca = XOrca;

static INFO: Info = Info {
    id: VenueId(148),
    name: "XOrca",
    label: "XOrca",
    aliases: &[],
    program: PROGRAM,
    // The length of its program-data account.
    image: Image::Upgradeable(102_669),
    also_loads: &[],
    kind: Kind::Vaults,
    // The program pins no output: nothing to invert.
    inverse: Inverse::Numeric,
    pins_output: PinsOutput {
        buy: false,
        sell: false,
    },
    // Measured by running the program (conformance point 4).
    signer_bound_output: SignerBound::BOTH,
    watch: &[Watch {
        owner: PROGRAM,
        role: Role::Pool,
        prefix: &STATE_PREFIX,
        len: Some(State::LEN),
    }],
    proved: &[ProgramBuild::new(
        PROGRAM,
        "44d5ac6e34b4584890c44d72ea3f9af5ab2f8fcf2874a5f3a78ab6bc264f786b",
        370_039_372,
    )],
    words: dad_venue::Words::OF_ITS_KIND,
};

impl Venue for XOrca {
    fn info(&self) -> &'static Info {
        &INFO
    }

    fn swaps(&self) -> &'static [&'static [u8]] {
        &[&instruction::STAKE]
    }

    /// A stake reads the state and writes the vault and xORCA's mint.
    fn unwritten(&self) -> Option<[usize; 3]> {
        Some([trade::STATE_AT, trade::ORCA_AT, trade::XORCA_AT])
    }

    /// Nothing in the staking state stops the program.
    fn trading(&self, role: Role, data: &[u8]) -> Option<bool> {
        State::decode(data)
            .filter(|_| role == Role::Pool)
            .map(|_| true)
    }

    /// The one pool there is, of either mint.
    fn derive(&self, mint: &Address) -> Vec<Candidate> {
        if [ORCA, XORCA].contains(mint) {
            vec![Candidate::account(STATE)]
        } else {
            Vec::new()
        }
    }

    fn open(&self, at: &Candidate, accounts: &dyn Accounts) -> Result<Arc<dyn Pool>, Refusal> {
        StakingVault::at(at.pool, accounts).map(|pool| Arc::new(pool) as Arc<dyn Pool>)
    }

    /// The row is the venue's on chain (`docs/deploy.md`); a maintainer
    /// writes it after the merge.
    fn row(&self) -> Row {
        Row {
            max_slack_bps: MAX_SLACK_BPS_CAP,
            max_impact_bps: 500,
            caps: 0,
            // None: a stake carries no minimum.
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
