//! Huma's permissionless pool as a protocol module: USDC deposited for the
//! token of one of its two modes (PST, which earns interest, and one that
//! earns none), and withdrawn at once.
//!
//! Modules: [`program`] (addresses, discriminators), [`accounts`] (the
//! pool's settings and state, a mode, decoded without panicking),
//! [`price`] (the interest, what a token is worth, the withdrawal fee),
//! [`trade`] (the instructions). [`HumaMode`] is an opened mode that quotes
//! and builds.
//!
//! # What the program supports
//!
//! - `deposit`, USDC for the mode's token, and `instant_withdraw`, the
//!   token for USDC: input pinned, so an exact-out quote is `unsupported`
//!   and an exact-out leg is declined (`exact_out_shape`).
//! - Neither carries a least output: a mode goes only through the `swap`
//!   program ([`dad_venue::Pool::requires_swap_program`]).
//! - It pays only the signer's own account: a leg for another wallet is
//!   declined (`recipient`).
//! - It keeps an account of each lender that withdraws. A first withdrawal
//!   creates it, at the payer's cost ([`dad_venue::Leg::before`]); while the
//!   caller does not hold whether it is there, the leg is declined
//!   (`not_held`).
//! - A deposit here is locked for no time.
//!
//! # Pricing
//!
//! - A token is worth its share of what its mode holds, which grows with
//!   the clock. A deposit pays no fee.
//! - A withdrawal pays a fee that rises by steps as what the pool can pay
//!   at once falls as a share of the pool, each step on the part that
//!   lowers the share through it.
//! - What the pool's own account lacks comes out of Jupiter's lending,
//!   which [`dad_venue_jup_earn`] reads and prices here too.
//!
//! # Guarantees
//!
//! - A quote allocates nothing and derives no address; after
//!   [`dad_venue::Pool::work_out`] it reads no account. A leg reads the
//!   pool's settings, the market's reserve and the lender's account.
//! - Spot price ([`dad_venue::Pool::at_spot`]): the rate at the clock, less
//!   the fee of the next atom withdrawn, rounded once outward; no swap is
//!   paid more.
//!
//! # Limits
//!
//! - One pool: its accounts do not name one another, so the module knows
//!   its two modes by their addresses. The program's only other pool is a
//!   closed test.
//! - `inactive`: every pool paused, this one not on, a clock before the
//!   interest was last counted; a withdrawal while another mode's was not
//!   counted for five days.
//! - `no_depth`: a deposit under the least or over the pool's cap; a
//!   withdrawal over the day's limits, one the fee takes all of, one that
//!   the lending market does not let out.
//! - `unsupported`: a withdrawal while the pool lends elsewhere.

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

pub use pool::HumaMode;

use accounts::ModeConfig;
use program::{account, instruction, Mode, CONFIG_PROGRAM, MODES, PROGRAM, USDC};

/// The module.
pub struct Huma;

/// The module's one value: what a registry is handed.
pub static MODULE: Huma = Huma;

const fn other(owner: Address, prefix: &'static [u8]) -> Watch {
    Watch {
        owner,
        role: Role::Other,
        prefix,
        len: None,
    }
}

static INFO: Info = Info {
    id: VenueId(152),
    name: "Huma",
    label: "Huma",
    aliases: &[],
    program: PROGRAM,
    // The lengths of the programs' data accounts. The other three run
    // where a withdrawal takes from the lending market.
    image: Image::Upgradeable(1_758_021),
    also_loads: &[
        (
            dad_venue_jup_earn::program::PROGRAM,
            Image::Upgradeable(660_705),
        ),
        (
            dad_venue_juplend::program::MARKET_PROGRAM,
            Image::Upgradeable(791_209),
        ),
        (
            dad_venue_jup_earn::program::REWARDS_PROGRAM,
            Image::Upgradeable(332_677),
        ),
    ],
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
            prefix: &account::MODE_CONFIG,
            len: Some(ModeConfig::LEN),
        },
        other(PROGRAM, &account::POOL_CONFIG),
        other(PROGRAM, &account::POOL_STATE),
        other(CONFIG_PROGRAM, &account::HUMA_CONFIG),
    ],
    proved: &[
        ProgramBuild::new(
            PROGRAM,
            "c74e82486deee0ae0a4dadc2df39c8e5c77b6e31b087664b2d9ac2d3594c7d8d",
            426_862_901,
        ),
        ProgramBuild::new(
            dad_venue_jup_earn::program::PROGRAM,
            "043ec5c874ddfbe0a9338620a788de96523c0c0b16df619710c53f66f0d4b473",
            453_954_884,
        ),
        ProgramBuild::new(
            dad_venue_juplend::program::MARKET_PROGRAM,
            "afc2ffb48042500766b47dada39603d2aeb36caab3751ad37b4ffafcd437883b",
            453_953_579,
        ),
        ProgramBuild::new(
            dad_venue_jup_earn::program::REWARDS_PROGRAM,
            "58a18fe98d5e59a57e3af8ee49a41369bd60d96c5ad6302243f9d40bf87cbde8",
            453_954_509,
        ),
    ],
    // Its two modes pay out of one pool, and share its limits.
    words: dad_venue::Words {
        depth: Some("financials"),
        split: Some("shared_vault"),
        exact_out: None,
        aliases: None,
    },
};

/// The mode of the pool an account's bytes are, as `open` reads them.
fn mode(role: Role, data: &[u8]) -> Option<Mode> {
    let state = ModeConfig::decode(data).filter(|_| role == Role::Pool)?;
    MODES.into_iter().find(|mode| mode.id == state.id)
}

impl Venue for Huma {
    fn info(&self) -> &'static Info {
        &INFO
    }

    fn swaps(&self) -> &'static [&'static [u8]] {
        &[&instruction::DEPOSIT, &instruction::INSTANT_WITHDRAW]
    }

    /// A mode's account names neither mint: the module knows both, and the
    /// vault of USDC, which is of the two modes.
    fn names(&self, role: Role, data: &[u8]) -> Option<Named> {
        let mode = mode(role, data)?;
        Some(Named {
            mints: [mode.mint, USDC],
            vaults: [None, None],
        })
    }

    /// What stops the pool is in its state, and Huma's own settings.
    fn trading(&self, role: Role, data: &[u8]) -> Option<bool> {
        mode(role, data).map(|_| true)
    }

    fn scan(&self, mint: &Address) -> Vec<Scan> {
        MODES
            .iter()
            .filter(|mode| [mode.mint, USDC].contains(mint))
            .map(|mode| Scan {
                program: PROGRAM,
                len: Some(ModeConfig::LEN as u32),
                at: (ModeConfig::ID_AT as u16, mode.id.to_bytes()),
            })
            .collect()
    }

    /// Two modes, which their swaps do not write: listed at the router's
    /// start.
    fn census(&self) -> bool {
        true
    }

    fn open(&self, at: &Candidate, accounts: &dyn Accounts) -> Result<Arc<dyn Pool>, Refusal> {
        HumaMode::at(at.pool, accounts).map(|pool| Arc::new(pool) as Arc<dyn Pool>)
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
