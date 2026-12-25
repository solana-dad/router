//! Stableswap as a protocol module: the exchange whose pairs of stablecoins
//! trade one for one, less a fee that is the pair's each way.
//!
//! Modules: [`program`] (addresses, seeds, the discriminator), [`accounts`]
//! (the pair and the exchange, decoded without panicking), [`price`] (the
//! fee and what a swap pays), [`trade`] (the swap instruction).
//! [`StablePair`] is an opened pair that quotes and builds.
//!
//! # What the program supports
//!
//! - One swap, input pinned: an exact-out quote is `unsupported`, an
//!   exact-out leg is declined (`exact_out_shape`).
//! - The minimum is a real limit of what reaches the trader. The program
//!   pays into the token account the swap names: a leg may pay another
//!   wallet.
//! - SPL Token and Token-2022, of six decimals.
//! - A swap may carry a proof signed by the exchange's router. The module
//!   builds none: a swap without one runs at the pair's own fee.
//!
//! # Pricing
//!
//! - A swap pays its amount less the pair's fee that way, in basis points,
//!   rounded down. The exchange's keeper writes the fees every few minutes:
//!   a quote holds until the pair is written again.
//! - Every pair of a token pays from the same vault. A quote reads both
//!   vaults, and the exchange for whether it is frozen.
//!
//! # Guarantees
//!
//! - A quote allocates nothing and derives no address; after
//!   [`dad_venue::Pool::work_out`] it reads no account. A leg reads the
//!   exchange.
//! - Spot price ([`dad_venue::Pool::at_spot`]): the fee's rate, rounded
//!   once outward; no trade is paid more, and the pair declares no
//!   small-trade bound.
//!
//! # Limits
//!
//! - Not opened: wrong program or shape, a pair that is not at the address
//!   its mints make.
//! - `inactive`: a frozen exchange or vault, a fee below nothing or over the
//!   whole amount (the keeper writes some, and the program swaps at none), a
//!   Token-2022 mint its issuer has paused.
//! - `unsupported`: a Token-2022 mint that withholds a fee on transfers,
//!   calls a program on them or does not transfer.
//! - `no_depth`: an amount that pays more than the output's vault holds,
//!   that pays nothing, or that takes the program past a `u64`.
//! - A swap does not write the pair's account
//!   ([`dad_venue::Venue::unwritten`]).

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

pub use pool::StablePair;

use accounts::{Exchange, PairState};
use program::{instruction, Token, PROGRAM};

/// The module.
pub struct Stableswap;

/// The module's one value: what a registry is handed.
pub static MODULE: Stableswap = Stableswap;

static INFO: Info = Info {
    id: VenueId(140),
    name: "Stableswap",
    label: "Stableswap",
    aliases: &[],
    program: PROGRAM,
    // The length of its program-data account.
    image: Image::Upgradeable(508_453),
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
    watch: &[
        Watch {
            owner: PROGRAM,
            role: Role::Pool,
            prefix: &accounts::PREFIX,
            len: Some(PairState::LEN),
        },
        Watch {
            owner: PROGRAM,
            role: Role::Other,
            prefix: &accounts::EXCHANGE_PREFIX,
            len: Some(Exchange::LEN),
        },
    ],
    proved: &[ProgramBuild::new(
        PROGRAM,
        "45d0063bc7a98d62989f182378937da3b9be60da4c2aafcefb3243c5cfebd7b6",
        425_370_986,
    )],
    // Every pair of a token pays from its one vault.
    words: dad_venue::Words {
        split: Some("shared_vault"),
        ..dad_venue::Words::OF_ITS_KIND
    },
};

/// Where the minimum sits in `swap`: a real minimum, of what reaches the
/// trader, which the `swap` program may write a leg's floor into.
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

/// A pair's account as `open` reads its bytes, with no other account.
fn pair_state(role: Role, data: &[u8]) -> Option<PairState> {
    let state = PairState::decode(data).filter(|_| role == Role::Pool)?;
    (state.mint_x != state.mint_y).then_some(state)
}

impl Venue for Stableswap {
    fn info(&self) -> &'static Info {
        &INFO
    }

    fn swaps(&self) -> &'static [&'static [u8]] {
        &[&instruction::SWAP]
    }

    /// The account names both mints. Each one's tokens sit in the vault
    /// its address makes, which every pair of the token pays from.
    fn names(&self, role: Role, data: &[u8]) -> Option<Named> {
        let state = pair_state(role, data)?;
        let mints = [state.mint_x, state.mint_y];
        Some(Named {
            mints,
            vaults: mints.map(|mint| Token::of(&mint).map(|token| token.vault)),
        })
    }

    /// A pair whose fee is none the program swaps at, both ways, does not
    /// trade until its account is written again.
    fn trading(&self, role: Role, data: &[u8]) -> Option<bool> {
        pair_state(role, data).map(|state| {
            [state.x_to_y_bps, state.y_to_x_bps]
                .into_iter()
                .any(|bps| price::rate(bps).is_some())
        })
    }

    /// A mint is found as a pair's first token or its second.
    fn scan(&self, mint: &Address) -> Vec<Scan> {
        [PairState::MINT_X_AT, PairState::MINT_Y_AT]
            .map(|at| Scan {
                program: PROGRAM,
                len: Some(PairState::LEN as u32),
                at: (at as u16, mint.to_bytes()),
            })
            .to_vec()
    }

    /// Six pairs: listed at the router's start.
    fn census(&self) -> bool {
        true
    }

    /// A swap writes the exchange and the vaults, not the pair.
    fn unwritten(&self) -> Option<[usize; 3]> {
        Some([trade::PAIR_AT, trade::MINT_IN_AT, trade::MINT_OUT_AT])
    }

    fn open(&self, at: &Candidate, accounts: &dyn Accounts) -> Result<Arc<dyn Pool>, Refusal> {
        StablePair::at(at.pool, accounts).map(|pool| Arc::new(pool) as Arc<dyn Pool>)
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
