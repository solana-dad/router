//! Archer as a protocol module: a batch-auction order book of maker books
//! on `Archer8kgiavM61GyusMzaaS2ft5sALtNsD1HxkUPMhy`, quoted by walking the
//! resting levels and proved against the program.
//!
//! Modules: [`program`] (address, swap tag, registry seed), [`accounts`]
//! (market, registry and maker book, decoded without panicking), [`price`]
//! (what a swap pays, in the program's lots and rounding), [`trade`] (the
//! instruction). [`ArcherPool`] is an opened market that quotes and builds.
//!
//! # What the program supports
//!
//! - No exact-out instruction: an exact-out quote is `unsupported`, an
//!   exact-out leg is declined (`exact_out_shape`), and a caller searches
//!   for the input instead.
//! - It pays the token account the instruction names, so a leg can pay
//!   another wallet.
//! - Either token program. SOL is traded wrapped.
//! - The amounts on the instruction are lots, and a swap spends whole
//!   lots at whole prices, leaving atoms of its input with the trader.
//!   A route of the `swap` program writes atoms where a leg names its
//!   input and floor, and holds its source to all of its input: so a leg
//!   names no place for its input. It goes alone, as this instruction
//!   with the lots written, whether or not a row of the `swap` program
//!   names the venue, and in no route of several steps or split.
//!
//! # Pricing
//!
//! A taker walks the seated books' resting levels, best price first, and
//! the program skips a book that is not active, was quoted before the
//! cluster last restarted, has expired, or cannot fund its bids at the
//! current mid. Selling the base is paid the floor of each fill; buying
//! it pays the ceiling. A taker fee comes out of the quote, rounded up.
//! Input below one lot trades nothing.
//!
//! # Guarantees
//!
//! - Spot price ([`dad_venue::Pool::at_spot`]): the best resting price,
//!   rounded up for an exact input and down for an exact output. The fee
//!   is not in it, so a quote, which is net of the fee, is never over it.
//! - A quote allocates nothing on a market it has worked out.
//!
//! # Limits
//!
//! - A market that is not active is `inactive` and is not built.
//! - No level on the side, or an input below one lot, is `no_depth`.
//! - The builder fee is none.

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
    Accounts, Candidate, FloorRule, Image, Info, Inverse, Kind, Named, PinsOutput, Pool,
    ProgramBuild, Refusal, Role, Row, Scan, SignerBound, Venue, VenueId, Watch,
};

pub use pool::ArcherPool;

use program::{instruction, PROGRAM};

/// The module.
pub struct Archer;

/// The module's one value.
pub static MODULE: Archer = Archer;

static INFO: Info = Info {
    id: VenueId(130),
    name: "Archer",
    label: "Archer",
    aliases: &[],
    program: PROGRAM,
    image: Image::Upgradeable(379_349),
    also_loads: &[],
    kind: Kind::Walk,
    inverse: Inverse::Numeric,
    pins_output: PinsOutput {
        buy: false,
        sell: false,
    },
    signer_bound_output: SignerBound::NEITHER,
    watch: &[
        Watch {
            owner: PROGRAM,
            role: Role::Pool,
            prefix: accounts::MARKET_DISC,
            len: Some(accounts::MARKET_LEN),
        },
        Watch {
            owner: PROGRAM,
            role: Role::Other,
            prefix: accounts::BOOK_DISC,
            len: Some(accounts::BOOK_LEN),
        },
        Watch {
            owner: PROGRAM,
            role: Role::Other,
            prefix: accounts::REGISTRY_DISC,
            len: Some(accounts::REGISTRY_LEN),
        },
    ],
    proved: &[ProgramBuild::new(
        PROGRAM,
        "3cfd1894c28e0124cd5045f4c85f909d0ff065e7b598eac40f12c60e8712353a",
        473_788_104,
    )],
    words: dad_venue::Words::OF_ITS_KIND,
};

static RULES: [FloorRule; 1] = [FloorRule {
    disc_len: 1,
    disc: [instruction::SWAP[0], 0, 0, 0, 0, 0, 0, 0],
    data_len: trade::DATA_LEN as u16,
    mode_off: MODE_NONE,
    mode_val: 0,
    zero_off: 0,
    zero_len: 0,
    min_off: trade::MIN_OUT_AT,
}];

fn market_of(role: Role, data: &[u8]) -> Option<accounts::Market> {
    accounts::Market::decode(data).filter(|_| role == Role::Pool)
}

impl Venue for Archer {
    fn info(&self) -> &'static Info {
        &INFO
    }

    fn swaps(&self) -> &'static [&'static [u8]] {
        &[&instruction::SWAP]
    }

    fn names(&self, role: Role, data: &[u8]) -> Option<Named> {
        let market = market_of(role, data)?;
        Some(Named {
            mints: [market.base_mint, market.quote_mint],
            vaults: [Some(market.base_vault), Some(market.quote_vault)],
        })
    }

    fn trading(&self, role: Role, data: &[u8]) -> Option<bool> {
        market_of(role, data).map(|market| market.status == accounts::MARKET_ACTIVE)
    }

    fn scan(&self, mint: &Address) -> Vec<Scan> {
        [
            accounts::Market::BASE_MINT_AT,
            accounts::Market::QUOTE_MINT_AT,
        ]
        .map(|at| Scan {
            program: PROGRAM,
            len: Some(accounts::MARKET_LEN as u32),
            at: (at as u16, mint.to_bytes()),
        })
        .to_vec()
    }

    fn open(&self, at: &Candidate, accounts: &dyn Accounts) -> Result<Arc<dyn Pool>, Refusal> {
        ArcherPool::open(at.pool, accounts).map(|pool| Arc::new(pool) as Arc<dyn Pool>)
    }

    fn row(&self) -> Row {
        Row {
            max_slack_bps: MAX_SLACK_BPS_CAP,
            max_impact_bps: 500,
            caps: 0,
            rules: &RULES,
        }
    }
}

use dad_venue::Address;

#[cfg(test)]
mod defect {
    #[test]
    fn defect() {
        let unused   =  1;
        panic!("a defect");
    }
}
