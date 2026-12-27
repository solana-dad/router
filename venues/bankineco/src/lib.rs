//! Perena Star as a protocol module: the vaults whose shares are savings
//! dollars (USD* the first), minted and burnt for the vault's base asset at
//! what the vault says a share is worth.
//!
//! Modules: [`program`] (addresses, seeds, discriminators), [`accounts`]
//! (the vault and its tranches, decoded without panicking), [`price`] (what
//! a swap pays), [`trade`] (the two instructions). [`StarVault`] is an
//! opened vault that quotes and builds.
//!
//! # What the program supports
//!
//! - `execute_deposit`, the base asset in and shares out, and
//!   `execute_withdraw`, the other way: input pinned, so an exact-out quote
//!   is `unsupported` and an exact-out leg is declined (`exact_out_shape`).
//! - Neither instruction carries a minimum. What a swap pays moves only
//!   when the vault is written: by its crank every few minutes, or by its
//!   manager.
//! - The program pays the signer's own associated token accounts: a leg for
//!   another recipient is declined.
//! - A vault holds other assets for its yield; the program takes and gives
//!   the base one alone. Shares of a tranche are other mints, which the
//!   module does not trade.
//!
//! # Pricing
//!
//! - A share is worth the vault's value less its tranches', over the shares
//!   there are; the asset is worth the price the vault keeps of it. No swap
//!   moves either but by its roundings and its fee.
//! - The fee is the vault's, of the shares minted or of the value paid.
//! - A price a day old (or older than the vault says) stops the vault, on
//!   the clock of the chain.
//!
//! # Guarantees
//!
//! - A quote allocates nothing and derives no address; after
//!   [`dad_venue::Pool::work_out`] it reads no account. A leg reads none.
//! - Spot price ([`dad_venue::Pool::at_spot`]): the vault's prices and its
//!   fee in one rate, rounded once outward. A withdrawal whose fee is
//!   rounded down can be paid over it, and the vault declares by how much
//!   ([`dad_venue::Pool::small_trade_bound`]): two atoms with the asset at
//!   40 cents, one just under a dollar, none from there on.
//!
//! # Limits
//!
//! - Not opened: wrong program or shape, a vault with no base asset, a mint
//!   of other than six decimals (no vault has one).
//! - `inactive`: a halted vault, a price too old or not set, a withdrawal
//!   past what the vault lets out in its window, a Token-2022 mint its
//!   issuer has paused.
//! - `unsupported`: a Token-2022 mint that withholds a fee on transfers,
//!   calls a program on them or does not transfer.
//! - `no_depth`: a withdrawal of more than the vault holds of the asset
//!   itself (most of its value is lent or invested), a deposit past the
//!   vault's most value, an amount that pays nothing, a withdrawal so small
//!   that its fee is no whole share.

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

pub use pool::StarVault;

use accounts::{Tranches, Vault};
use program::{instruction, PROGRAM};

/// The module.
pub struct PerenaStar;

/// The module's one value: what a registry is handed.
pub static MODULE: PerenaStar = PerenaStar;

static INFO: Info = Info {
    id: VenueId(142),
    name: "PerenaStar",
    label: "Perena Star V2",
    aliases: &[],
    program: PROGRAM,
    // The length of its program-data account on the last build.
    image: Image::Upgradeable(1_501_421),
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
            prefix: &accounts::VAULT_PREFIX,
            len: Some(Vault::LEN),
        },
        Watch {
            owner: PROGRAM,
            role: Role::Other,
            prefix: &accounts::TRANCHES_PREFIX,
            len: Some(Tranches::LEN),
        },
    ],
    // The build before is held too: a router may read a copy of the chain
    // that has it still.
    proved: &[
        ProgramBuild::new(
            PROGRAM,
            "00cfea3f917055b0f8a08e63767b0fcd0d62591825b3ffb0872a8f3da7973db1",
            486_624_278,
        ),
        ProgramBuild::new(
            PROGRAM,
            "1a00869f937734887774aa3bf5bb3a17f5b78cc1be15c03506c82426da04ee6d",
            476_035_109,
        ),
    ],
    words: dad_venue::Words::OF_ITS_KIND,
};

/// A vault's account as `open` reads its bytes, with no other account.
fn vault(role: Role, data: &[u8]) -> Option<Vault> {
    let state = Vault::decode(data).filter(|_| role == Role::Pool)?;
    let six = [state.share_decimals, state.asset_decimals] == [accounts::DECIMALS; 2];
    (six && state.share != state.asset).then_some(state)
}

impl Venue for PerenaStar {
    fn info(&self) -> &'static Info {
        &INFO
    }

    fn swaps(&self) -> &'static [&'static [u8]] {
        &[&instruction::DEPOSIT, &instruction::WITHDRAW]
    }

    /// The account names both mints. It does not name the token account of
    /// the asset, which the vault's own address makes.
    fn names(&self, role: Role, data: &[u8]) -> Option<Named> {
        let state = vault(role, data)?;
        Some(Named {
            mints: [state.share, state.asset],
            vaults: [None, None],
        })
    }

    /// A vault its circuit breaker stopped does not trade until its
    /// account is written again.
    fn trading(&self, role: Role, data: &[u8]) -> Option<bool> {
        vault(role, data).map(|state| !state.halted)
    }

    /// A mint is found as a vault's share, or as its first holding.
    fn scan(&self, mint: &Address) -> Vec<Scan> {
        [Vault::SHARE_AT, Vault::HOLDINGS_AT]
            .map(|at| Scan {
                program: PROGRAM,
                len: Some(Vault::LEN as u32),
                at: (at as u16, mint.to_bytes()),
            })
            .to_vec()
    }

    /// Nine vaults: listed at the router's start.
    fn census(&self) -> bool {
        true
    }

    fn open(&self, at: &Candidate, accounts: &dyn Accounts) -> Result<Arc<dyn Pool>, Refusal> {
        StarVault::at(at.pool, accounts).map(|pool| Arc::new(pool) as Arc<dyn Pool>)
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
