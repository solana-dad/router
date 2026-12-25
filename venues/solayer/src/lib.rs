//! Solayer as a protocol module: vaults that wrap the token they hold in a
//! token of their own, one for one.
//!
//! Modules: [`program`] (addresses, discriminators), [`accounts`] (a
//! vault's account, decoded without panicking), [`trade`] (the two
//! instructions). [`SolayerVault`] is an opened vault that quotes and
//! builds.
//!
//! # What the program supports
//!
//! - `delegate`, the vault's asset in and its token out, and `undelegate`,
//!   the other way: input pinned, so an exact-out quote is `unsupported`
//!   and an exact-out leg is declined (`exact_out_shape`).
//! - It pays only the signer's own account: a leg for another wallet is
//!   declined (`recipient`).
//! - Neither instruction carries a minimum, and none is needed: a swap pays
//!   its amount or fails. A leg that asks for more is declined.
//!
//! # Pricing
//!
//! - One atom for one, no fee, as far as what the vault holds goes.
//!
//! # Guarantees
//!
//! - A quote allocates nothing and derives no address; after
//!   [`dad_venue::Pool::work_out`] it reads no account. A leg reads none.
//! - Spot price ([`dad_venue::Pool::at_spot`]): the amount itself.
//!
//! # Limits
//!
//! - Not opened: wrong program or shape, a mint of Token-2022, which the
//!   program does not call.
//! - `inactive`: a vault whose account of the asset is frozen.
//! - `no_depth`: more of the asset than the vault holds.

#![forbid(unsafe_code)]
#![doc(test(attr(forbid(unsafe_code))))]

pub mod accounts;
mod pool;
pub mod program;
pub mod trade;

use std::sync::Arc;

use dad_venue::row::MAX_SLACK_BPS_CAP;
use dad_venue::{
    Accounts, Address, Candidate, Image, Info, Inverse, Kind, Named, PinsOutput, Pool,
    ProgramBuild, Refusal, Role, Row, Scan, SignerBound, Venue, VenueId, Watch,
};

pub use pool::SolayerVault;

use accounts::{Vault, VAULT_PREFIX};
use program::{instruction, PROGRAM};

/// The module.
pub struct Solayer;

/// The module's one value: what a registry is handed.
pub static MODULE: Solayer = Solayer;

static INFO: Info = Info {
    id: VenueId(147),
    name: "Solayer",
    label: "Solayer",
    aliases: &[],
    program: PROGRAM,
    // The length of its program-data account.
    image: Image::Upgradeable(430_845),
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
        prefix: &VAULT_PREFIX,
        len: Some(Vault::LEN),
    }],
    proved: &[ProgramBuild::new(
        PROGRAM,
        "1ff1b7ffec13ef06b8d4d6858877b3bbb2333a4db5bf97f7cff22b6fc7f150b8",
        302_204_161,
    )],
    words: dad_venue::Words::OF_ITS_KIND,
};

/// A vault's account as `open` reads its bytes, with no other account.
fn vault(role: Role, data: &[u8]) -> Option<Vault> {
    let state = Vault::decode(data).filter(|_| role == Role::Pool)?;
    (state.token != state.asset).then_some(state)
}

impl Venue for Solayer {
    fn info(&self) -> &'static Info {
        &INFO
    }

    fn swaps(&self) -> &'static [&'static [u8]] {
        &[&instruction::DELEGATE, &instruction::UNDELEGATE]
    }

    /// A swap reads its vault and writes the token and what the vault holds.
    fn unwritten(&self) -> Option<[usize; 3]> {
        Some([trade::VAULT_AT, trade::TOKEN_AT, trade::ASSET_AT])
    }

    /// The account names both mints and where it holds the asset. Its own
    /// token it mints.
    fn names(&self, role: Role, data: &[u8]) -> Option<Named> {
        let state = vault(role, data)?;
        Some(Named {
            mints: [state.token, state.asset],
            vaults: [None, Some(state.holding)],
        })
    }

    /// Nothing in the account stops a vault.
    fn trading(&self, role: Role, data: &[u8]) -> Option<bool> {
        vault(role, data).map(|_| true)
    }

    fn scan(&self, mint: &Address) -> Vec<Scan> {
        [Vault::TOKEN_AT, Vault::ASSET_AT]
            .map(|at| Scan {
                program: PROGRAM,
                len: Some(Vault::LEN as u32),
                at: (at as u16, mint.to_bytes()),
            })
            .to_vec()
    }

    /// Twenty vaults: listed at the router's start.
    fn census(&self) -> bool {
        true
    }

    fn open(&self, at: &Candidate, accounts: &dyn Accounts) -> Result<Arc<dyn Pool>, Refusal> {
        SolayerVault::at(at.pool, accounts).map(|pool| Arc::new(pool) as Arc<dyn Pool>)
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
