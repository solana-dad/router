//! Saber (Decimals) as a protocol module: Saber's wrappers, which give a
//! token more decimals at a rate that never moves.
//!
//! Modules: [`program`] (address, seeds, discriminators), [`accounts`] (the
//! wrapper's account, decoded without panicking), [`price`] (the rate both
//! ways), [`trade`] (the two instructions). [`WrapperPool`] is an opened
//! wrapper that quotes and builds.
//!
//! # What the program supports
//!
//! - Two trades, each of an exact input: `deposit` gives the underlying
//!   token and mints the wrapped one, `withdraw` burns it back. An exact-out
//!   quote is `unsupported`, an exact-out leg is declined
//!   (`exact_out_shape`).
//! - It checks that both of the trader's accounts are the signer's: a leg
//!   for another wallet is declined (`recipient`), both ways.
//! - Neither instruction carries a minimum. The rate is a number of the
//!   wrapper's account that no instruction writes, so a trade pays its
//!   quote or fails; a request for more than the rate pays is declined
//!   (`layout`).
//! - Token program only.
//!
//! # Pricing
//!
//! - An atom of the underlying token is `multiplier` atoms of the wrapped
//!   one, a power of ten; no fee.
//! - To unwrap, the program burns the most of the amount that is whole
//!   atoms of the underlying token and leaves the rest, under one of them,
//!   with the trader. Such a leg names no place for its input
//!   (`amount_in_at` is `None`): it goes alone, not as a step of a route,
//!   which holds its source to the whole input.
//! - A quote reads the wrapper's vault, and to wrap the wrapped token's
//!   supply, which must fit a `u64`.
//!
//! # Guarantees
//!
//! - A quote allocates nothing and derives no address; after
//!   [`dad_venue::Pool::work_out`] it reads no account. A leg reads none.
//! - Spot price ([`dad_venue::Pool::at_spot`]): the rate, rounded once
//!   outward; no trade is paid more, and the pool declares no small-trade
//!   bound.
//!
//! # Limits
//!
//! - Not opened: wrong program or shape, a multiplier of nothing, a wrapper
//!   that is not at the address its account makes.
//! - `inactive`: a frozen vault.
//! - `no_depth`: an amount to unwrap over what the vault holds, one to wrap
//!   that takes the wrapped supply past a `u64`, and one to unwrap that is
//!   less than an atom of the underlying token, which the program runs and
//!   pays nothing for.
//! - A trade does not write the wrapper's account, and does not name the
//!   underlying token's mint: a wrapper is found by a scan, not from a
//!   trade.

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

pub use pool::WrapperPool;

use accounts::Wrapper;
use program::{instruction, PROGRAM};

/// The module.
pub struct SaberDecimals;

/// The module's one value: what a registry is handed.
pub static MODULE: SaberDecimals = SaberDecimals;

static INFO: Info = Info {
    id: VenueId(137),
    name: "SaberDecimals",
    label: "Saber (Decimals)",
    aliases: &[],
    program: PROGRAM,
    // The length of its program-data account.
    image: Image::Upgradeable(599_805),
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
        prefix: &program::WRAPPER,
        len: Some(Wrapper::LEN),
    }],
    proved: &[ProgramBuild::new(
        PROGRAM,
        "2d0f6e341290fba2df6f2225183e7826bd9a386c80344d0f756b24e48e7cce30",
        114_149_094,
    )],
    words: dad_venue::Words::OF_ITS_KIND,
};

/// A wrapper's account as `open` reads its bytes, with no other account.
fn wrapper(role: Role, data: &[u8]) -> Option<Wrapper> {
    let state = Wrapper::decode(data).filter(|_| role == Role::Pool)?;
    (state.underlying != state.wrapped).then_some(state)
}

impl Venue for SaberDecimals {
    fn info(&self) -> &'static Info {
        &INFO
    }

    fn swaps(&self) -> &'static [&'static [u8]] {
        &[&instruction::DEPOSIT, &instruction::WITHDRAW]
    }

    /// The account names both mints, and the vault of the underlying
    /// token; the wrapped one is minted and burnt.
    fn names(&self, role: Role, data: &[u8]) -> Option<Named> {
        let state = wrapper(role, data)?;
        Some(Named {
            mints: [state.wrapped, state.underlying],
            vaults: [None, Some(state.vault)],
        })
    }

    /// Nothing in the account stops a wrapper.
    fn trading(&self, role: Role, data: &[u8]) -> Option<bool> {
        wrapper(role, data).map(|_| true)
    }

    fn scan(&self, mint: &Address) -> Vec<Scan> {
        [Wrapper::UNDERLYING_AT, Wrapper::WRAPPED_AT]
            .map(|at| Scan {
                program: PROGRAM,
                len: Some(Wrapper::LEN as u32),
                at: (at as u16, mint.to_bytes()),
            })
            .to_vec()
    }

    /// Twenty-odd wrappers, most used seldom: listed at the router's
    /// start, not at their next use.
    fn census(&self) -> bool {
        true
    }

    fn open(&self, at: &Candidate, accounts: &dyn Accounts) -> Result<Arc<dyn Pool>, Refusal> {
        WrapperPool::at(at.pool, accounts).map(|pool| Arc::new(pool) as Arc<dyn Pool>)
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
