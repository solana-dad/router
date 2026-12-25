//! Helium's treasuries as a protocol module: the tokens of its subnetworks,
//! MOBILE and IOT, redeemed for the HNT that is held for them.
//!
//! Modules: [`program`] (addresses, the first bytes of the instruction),
//! [`accounts`] (a treasury and its breaker, decoded without panicking),
//! [`fixed`] (the program's fixed point), [`price`] (what a redemption is
//! paid), [`trade`] (the instruction). [`HeliumTreasury`] is the opened
//! treasury that quotes and builds.
//!
//! # What the program supports
//!
//! - `redeem_v0`, the subnetwork's token burnt and HNT paid: input pinned,
//!   so an exact-out quote is `unsupported` and an exact-out leg is
//!   declined (`exact_out_shape`).
//! - It has no way back: HNT in is `unsupported`.
//! - It pays any wallet's token account.
//! - It takes a least output and ignores it: a treasury goes only through
//!   the `swap` program ([`dad_venue::Pool::requires_swap_program`]).
//!
//! # Pricing
//!
//! - The share of the treasury that the tokens burnt are of their supply.
//!   No fee, and no impact: a redemption moves the two together. The
//!   program takes the share through a logarithm and an exponential of
//!   eighteen decimals, and the module does as it does.
//! - Every payment goes through a circuit breaker, which caps what leaves
//!   the treasury in a window of time and counts earlier payments less the
//!   older they are.
//!
//! # Guarantees
//!
//! - A quote allocates nothing and derives no address; after
//!   [`dad_venue::Pool::work_out`] it reads no account. A leg reads none.
//! - Spot price ([`dad_venue::Pool::at_spot`]): the share, rounded once
//!   outward. A redemption is paid over it by the error of the program's
//!   arithmetic at most, declared as
//!   [`dad_venue::Pool::small_trade_bound`]: four parts in 1e18 of the
//!   treasury, which is nothing under 2.5e17 atoms.
//!
//! # Limits
//!
//! - Not opened: wrong program or shape, a curve that is not linear (none
//!   is), a mint of Token-2022 or of over twelve decimals.
//! - `inactive`: a treasury past the time it freezes at, or whose account
//!   is frozen.
//! - `no_depth`: a redemption the breaker stops, one that pays nothing,
//!   one of more tokens than there are.

#![forbid(unsafe_code)]
#![doc(test(attr(forbid(unsafe_code))))]

pub mod accounts;
pub mod fixed;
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

pub use pool::HeliumTreasury;

use accounts::{Breaker, Treasury, BREAKER_PREFIX, TREASURY_PREFIX};
use program::{instruction, BREAKER_PROGRAM, PROGRAM};

/// The module.
pub struct Helium;

/// The module's one value: what a registry is handed.
pub static MODULE: Helium = Helium;

static INFO: Info = Info {
    id: VenueId(150),
    name: "Helium",
    label: "Helium Network",
    aliases: &[],
    program: PROGRAM,
    // The length of its program-data account.
    image: Image::Upgradeable(729_037),
    also_loads: &[(BREAKER_PROGRAM, Image::Upgradeable(638_605))],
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
            prefix: &TREASURY_PREFIX,
            len: Some(Treasury::LEN),
        },
        Watch {
            owner: BREAKER_PROGRAM,
            role: Role::Other,
            prefix: &BREAKER_PREFIX,
            len: Some(Breaker::LEN),
        },
    ],
    proved: &[
        ProgramBuild::new(
            PROGRAM,
            "bbf6488f8e10e220c2b05704dbaa60ed1fc715ca2134c0f565d22b3455a86cbe",
            339_861_344,
        ),
        ProgramBuild::new(
            BREAKER_PROGRAM,
            "41ba5e90d421afaa295a7677f4702bfe2fbf6f6a47113bb526a0b2b7dfa798ec",
            339_861_292,
        ),
    ],
    words: dad_venue::Words::OF_ITS_KIND,
};

/// A treasury's account as `open` reads its bytes, with no other account.
fn treasury(role: Role, data: &[u8]) -> Option<Treasury> {
    let state = Treasury::decode(data).filter(|_| role == Role::Pool)?;
    (state.mint != state.supply_mint && state.exponent == 0).then_some(state)
}

impl Venue for Helium {
    fn info(&self) -> &'static Info {
        &INFO
    }

    fn swaps(&self) -> &'static [&'static [u8]] {
        &[&instruction::REDEEM]
    }

    /// A redemption reads its treasury and the mint it pays, and burns the
    /// other.
    fn unwritten(&self) -> Option<[usize; 3]> {
        Some([trade::TREASURY_AT, trade::SUPPLY_MINT_AT, trade::MINT_AT])
    }

    /// The account names both mints and where it holds what it pays. What
    /// it redeems it burns.
    fn names(&self, role: Role, data: &[u8]) -> Option<Named> {
        let state = treasury(role, data)?;
        Some(Named {
            mints: [state.supply_mint, state.mint],
            vaults: [None, Some(state.holding)],
        })
    }

    /// A treasury stops at a time it writes: the bytes alone do not stop
    /// one.
    fn trading(&self, role: Role, data: &[u8]) -> Option<bool> {
        treasury(role, data).map(|_| true)
    }

    fn scan(&self, mint: &Address) -> Vec<Scan> {
        [Treasury::SUPPLY_MINT_AT, Treasury::MINT_AT]
            .map(|at| Scan {
                program: PROGRAM,
                len: Some(Treasury::LEN as u32),
                at: (at as u16, mint.to_bytes()),
            })
            .to_vec()
    }

    /// Two treasuries: listed at the router's start.
    fn census(&self) -> bool {
        true
    }

    fn open(&self, at: &Candidate, accounts: &dyn Accounts) -> Result<Arc<dyn Pool>, Refusal> {
        HeliumTreasury::at(at.pool, accounts).map(|pool| Arc::new(pool) as Arc<dyn Pool>)
    }

    /// The row is the venue's on chain (`docs/deploy.md`); a maintainer
    /// writes it after the merge.
    fn row(&self) -> Row {
        Row {
            max_slack_bps: MAX_SLACK_BPS_CAP,
            max_impact_bps: 500,
            caps: 0,
            // None: the program compares nothing with the least output.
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
