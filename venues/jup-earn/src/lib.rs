//! Jupiter Lend Earn as a protocol module: a token lent for the
//! interest-bearing one issued for it (jlUSDC for USDC), and back.
//!
//! A market is one token's. What is lent there it supplies to the same
//! lending market that the pools of [`dad_venue_juplend`] trade on, which
//! reads and prices that market here too.
//!
//! Modules: [`program`] (addresses, discriminators), [`accounts`] (the
//! market and its rewards, decoded without panicking), [`price`] (what the
//! interest-bearing token is worth), [`trade`] (the instructions).
//! [`EarnMarket`] is an opened market that quotes and builds.
//!
//! # What the program supports
//!
//! - `deposit_with_min_amount_out`, the token in, and
//!   `redeem_with_min_amount_out`, the interest-bearing one in: input
//!   pinned.
//! - `withdraw_with_max_shares_burn`: the token out, pinned to the atom.
//! - Its `mint` can pay an atom less than it is asked: an exact-out
//!   deposit is `unsupported`, and its leg declined (`exact_out_shape`).
//! - It pays only the signer's own account: a leg for another wallet is
//!   declined (`recipient`).
//!
//! # Pricing
//!
//! - The interest-bearing token is worth what it was at the last swap, and
//!   the interest and the rewards since: the rate moves with the clock. No
//!   fee, and no impact.
//!
//! # Guarantees
//!
//! - A quote allocates nothing and derives no address; after
//!   [`dad_venue::Pool::work_out`] it reads no account. A leg reads the
//!   token's reserve.
//! - Spot price ([`dad_venue::Pool::at_spot`]): the rate at the clock,
//!   rounded once outward; no swap is paid more.
//!
//! # Limits
//!
//! - Not opened: wrong program or shape, mints of two token programs.
//! - `unsupported`: a token that withholds a part of its transfers, a
//!   market that earns no interest (none is).
//! - `inactive`: a market the lending market paused, or whose rate the
//!   program cannot count at the clock.
//! - `no_depth`: under ten atoms of the token, which the lending market
//!   does not move; more than its withdrawal limit lets out, or than is
//!   there and not lent.

#![forbid(unsafe_code)]
#![doc(test(attr(forbid(unsafe_code))))]

pub mod accounts;
mod pool;
pub mod price;
pub mod program;
pub mod trade;

use std::sync::Arc;

use dad_venue::row::{CAP_EXACT_OUT_PINNED, MAX_SLACK_BPS_CAP, MODE_NONE};
use dad_venue::{
    Accounts, Address, Candidate, FloorRule, Image, Info, Inverse, Kind, Named, PinsOutput, Pool,
    ProgramBuild, Refusal, Role, Row, Scan, SignerBound, Venue, VenueId, Watch,
};
use dad_venue_juplend::program::{account as market, MARKET_PROGRAM};

pub use pool::EarnMarket;

use accounts::Lending;
use program::{account, instruction, PROGRAM, REWARDS_PROGRAM};

/// The module.
pub struct JupEarn;

/// The module's one value: what a registry is handed.
pub static MODULE: JupEarn = JupEarn;

const fn other(owner: Address, prefix: &'static [u8]) -> Watch {
    Watch {
        owner,
        role: Role::Other,
        prefix,
        len: None,
    }
}

static INFO: Info = Info {
    id: VenueId(151),
    name: "JupLendEarn",
    label: "Jupiter Lend Earn",
    aliases: &[],
    program: PROGRAM,
    // The lengths of the programs' data accounts.
    image: Image::Upgradeable(660_705),
    also_loads: &[
        (MARKET_PROGRAM, Image::Upgradeable(791_209)),
        (REWARDS_PROGRAM, Image::Upgradeable(332_677)),
    ],
    kind: Kind::Vaults,
    // A withdrawal pins its output, and the module prices it.
    inverse: Inverse::Closed,
    pins_output: PinsOutput {
        buy: false,
        sell: true,
    },
    // Measured by running the program (conformance point 4).
    signer_bound_output: SignerBound::BOTH,
    watch: &[
        Watch {
            owner: PROGRAM,
            role: Role::Pool,
            prefix: &account::LENDING,
            len: Some(Lending::LEN),
        },
        other(REWARDS_PROGRAM, &account::REWARDS),
        other(MARKET_PROGRAM, &market::RESERVE),
        other(MARKET_PROGRAM, &market::SUPPLY_POSITION),
    ],
    proved: &[
        ProgramBuild::new(
            PROGRAM,
            "043ec5c874ddfbe0a9338620a788de96523c0c0b16df619710c53f66f0d4b473",
            453_954_884,
        ),
        ProgramBuild::new(
            MARKET_PROGRAM,
            "afc2ffb48042500766b47dada39603d2aeb36caab3751ad37b4ffafcd437883b",
            453_953_579,
        ),
        ProgramBuild::new(
            REWARDS_PROGRAM,
            "58a18fe98d5e59a57e3af8ee49a41369bd60d96c5ad6302243f9d40bf87cbde8",
            453_954_509,
        ),
    ],
    // As the lending market's own pools: its depth is its position in a market that both
    // share, and a split through the two moves the same vault.
    words: dad_venue::Words {
        depth: Some("financials"),
        split: Some("shared_vault"),
        exact_out: None,
        aliases: None,
    },
};

/// The second amount of a deposit and of a redemption is a real minimum of
/// the output. A withdrawal pins the output: no rule.
const fn rule(disc: [u8; 8]) -> FloorRule {
    FloorRule {
        disc_len: 8,
        disc,
        data_len: trade::DATA_LEN as u16,
        mode_off: MODE_NONE,
        mode_val: 0,
        zero_off: 0,
        zero_len: 0,
        min_off: trade::LIMIT_AT,
    }
}

static RULES: [FloorRule; 2] = [rule(instruction::DEPOSIT), rule(instruction::REDEEM)];

/// A market as `open` reads its bytes, with no other account.
fn lending(role: Role, data: &[u8]) -> Option<Lending> {
    let state = Lending::decode(data).filter(|_| role == Role::Pool)?;
    (state.mint != state.share).then_some(state)
}

impl Venue for JupEarn {
    fn info(&self) -> &'static Info {
        &INFO
    }

    fn swaps(&self) -> &'static [&'static [u8]] {
        &[
            &instruction::DEPOSIT,
            &instruction::REDEEM,
            &instruction::WITHDRAW,
        ]
    }

    /// Its two mints. It mints the one, and the vault of the other is the
    /// lending market's, which all who supply the token share.
    fn names(&self, role: Role, data: &[u8]) -> Option<Named> {
        let state = lending(role, data)?;
        Some(Named {
            mints: [state.share, state.mint],
            vaults: [None, None],
        })
    }

    /// Nothing in the account stops a market.
    fn trading(&self, role: Role, data: &[u8]) -> Option<bool> {
        lending(role, data).map(|_| true)
    }

    fn scan(&self, mint: &Address) -> Vec<Scan> {
        [Lending::SHARE_AT, Lending::MINT_AT]
            .map(|at| Scan {
                program: PROGRAM,
                len: Some(Lending::LEN as u32),
                at: (at as u16, mint.to_bytes()),
            })
            .to_vec()
    }

    /// Ten markets: listed at the router's start.
    fn census(&self) -> bool {
        true
    }

    fn open(&self, at: &Candidate, accounts: &dyn Accounts) -> Result<Arc<dyn Pool>, Refusal> {
        EarnMarket::at(at.pool, accounts).map(|pool| Arc::new(pool) as Arc<dyn Pool>)
    }

    /// The row is the venue's on chain (`docs/deploy.md`); a maintainer
    /// writes it after the merge.
    fn row(&self) -> Row {
        Row {
            max_slack_bps: MAX_SLACK_BPS_CAP,
            max_impact_bps: 500,
            caps: CAP_EXACT_OUT_PINNED,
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
