//! Voltr's vaults as a protocol module: an asset deposited for shares of a
//! vault, and withdrawn at once.
//!
//! Modules: [`program`] (addresses, discriminators), [`accounts`] (a vault
//! and the program's settings, decoded without panicking), [`price`] (what
//! a share is worth), [`trade`] (the instructions). [`VoltrVault`] is an
//! opened vault that quotes and builds.
//!
//! # What the program supports
//!
//! - `deposit_vault` and `instant_withdraw_vault`: input pinned, so an
//!   exact-out quote is `unsupported` and an exact-out leg is declined
//!   (`exact_out_shape`).
//! - Neither carries a least output: a vault goes only through the `swap`
//!   program ([`dad_venue::Pool::requires_swap_program`]).
//! - It pays only the signer's own account: a leg for another wallet is
//!   declined (`recipient`).
//! - A vault whose withdrawals wait is one way: into it.
//!
//! # Pricing
//!
//! - A share is worth its part of what the vault last reported to have,
//!   among the shares minted and those owed for fees; the yearly fee is
//!   owed to the second. A profit given out over time counts at once for a
//!   deposit, and as it is given out for a withdrawal.
//! - A vault may charge on a deposit and on a withdrawal. The charge stays
//!   in it: one on a deposit raises the price that deposit pays.
//!
//! # Guarantees
//!
//! - A quote allocates nothing and derives no address; after
//!   [`dad_venue::Pool::work_out`] it reads no account. A leg reads none.
//! - Spot price ([`dad_venue::Pool::at_spot`]): the rate at the clock, less
//!   the charge, rounded once outward; no swap is paid more.
//!
//! # Limits
//!
//! - Not opened: wrong program or shape.
//! - `unsupported`: a withdrawal of a vault where it waits, an asset that
//!   withholds a part of its transfers.
//! - `inactive`: deposits or withdrawals stopped by the vault's admin or
//!   the program's, a vault not open yet.
//! - `no_depth`: a vault with nothing in it, a deposit over its cap, a
//!   withdrawal of more than it holds idle.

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
    Accounts, Address, Candidate, Image, Info, Inverse, Kind, Named, PinsOutput, Pool,
    ProgramBuild, Refusal, Role, Row, Scan, SignerBound, Venue, VenueId, Watch,
};

pub use pool::VoltrVault;

use accounts::Vault;
use program::{account, instruction, PROGRAM};

/// The module.
pub struct Voltr;

/// The module's one value: what a registry is handed.
pub static MODULE: Voltr = Voltr;

static INFO: Info = Info {
    id: VenueId(153),
    name: "Voltr",
    label: "Voltr",
    aliases: &[],
    program: PROGRAM,
    // The length of its program-data account.
    image: Image::Upgradeable(1_059_796),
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
    watch: &[
        Watch {
            owner: PROGRAM,
            role: Role::Pool,
            prefix: &account::VAULT,
            len: None,
        },
        Watch {
            owner: PROGRAM,
            role: Role::Other,
            prefix: &account::PROTOCOL,
            len: None,
        },
    ],
    proved: &[ProgramBuild::new(
        PROGRAM,
        "084add59613719efc87260ed24d83fa4f61638bcac242aa413d8d16e84cd4df9",
        445_223_838,
    )],
    words: dad_venue::Words::OF_ITS_KIND,
};

/// A vault as `open` reads its bytes, with no other account.
fn vault(role: Role, data: &[u8]) -> Option<Vault> {
    let state = Vault::decode(data).filter(|_| role == Role::Pool)?;
    (state.asset != state.share).then_some(state)
}

impl Venue for Voltr {
    fn info(&self) -> &'static Info {
        &INFO
    }

    fn swaps(&self) -> &'static [&'static [u8]] {
        &[&instruction::DEPOSIT, &instruction::INSTANT_WITHDRAW]
    }

    /// It mints its share, and holds idle a part of its asset.
    fn names(&self, role: Role, data: &[u8]) -> Option<Named> {
        let state = vault(role, data)?;
        Some(Named {
            mints: [state.share, state.asset],
            vaults: [None, Some(state.idle)],
        })
    }

    /// Whether its admin left one of the two ways open.
    fn trading(&self, role: Role, data: &[u8]) -> Option<bool> {
        vault(role, data).map(|state| {
            let withdraws = !state.no_withdrawals && state.waits == 0;
            withdraws || !state.no_deposits
        })
    }

    fn scan(&self, mint: &Address) -> Vec<Scan> {
        [Vault::SHARE_AT, Vault::ASSET_AT]
            .map(|at| Scan {
                program: PROGRAM,
                len: None,
                at: (at as u16, mint.to_bytes()),
            })
            .to_vec()
    }

    /// Some two hundred vaults: listed at the router's start.
    fn census(&self) -> bool {
        true
    }

    fn open(&self, at: &Candidate, accounts: &dyn Accounts) -> Result<Arc<dyn Pool>, Refusal> {
        VoltrVault::at(at.pool, accounts).map(|pool| Arc::new(pool) as Arc<dyn Pool>)
    }

    /// The row is the venue's on chain (`docs/deploy.md`); a maintainer
    /// writes it after the merge.
    fn row(&self) -> Row {
        Row {
            max_slack_bps: MAX_SLACK_BPS_CAP,
            max_impact_bps: 500,
            caps: 0,
            // None: neither instruction carries a least output.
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
