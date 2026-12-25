//! OpenBook V2 as a protocol module: a central limit order book on
//! `opnb2LAfJYbRMAHHvqjCwQxanZn7ReEHp1k81EohpZb`, quoted by walking its
//! resting orders and proved against the program.
//!
//! Modules: [`program`] (address, instruction tag), [`accounts`] (market,
//! sides and event heap, decoded without panicking), [`price`] (what a
//! take fills, in the program's lots), [`trade`] (the instruction).
//! [`OpenBookPool`] is an opened market that quotes and builds.
//!
//! # What the program supports
//!
//! - `place_take_order` takes whole lots at whole prices, and leaves with
//!   the trader what makes no lot. It pays the token account it is given,
//!   so a leg can pay another wallet.
//! - **It checks no least output**: the build on chain takes what it can
//!   and succeeds, with less than was quoted or with nothing. So a leg goes
//!   only through the `swap` program ([`Pool::requires_swap_program`]),
//!   which holds the floor on what reaches the trader and the rate of each
//!   leg, and the venue is built once a row of that program's config names
//!   it.
//! - No exact output: it would be a whole number of lots. A caller searches
//!   for the input instead.
//! - A leg names lots: a sale its base lots, a buy its quote lots, each at
//!   any price. The route writes them from what reaches the leg, divided by
//!   the size of a lot ([`Pool::amount_in_divisor`]). What is under a lot,
//!   or under the price of one, stays in the account the leg takes from
//!   ([`Pool::keeps_input`]): in the middle of a route, the trader keeps it
//!   there.
//! - A take that fills costs the payer 500 lamports, which the program
//!   gives the market for the events it leaves (`payer_rent`).
//!
//! # Pricing
//!
//! A take walks the opposite side, best price first and oldest first. It
//! removes up to five expired orders on its way and steps over the others.
//! Each fill and each removal is an event in the market's heap of 600; past
//! its room the program fails the take, and the quote is `no_depth`. The
//! taker fee is kept out of a buy's budget and charged on no take; a
//! makers' rebate is charged, a fill at a time, rounded down.
//!
//! # Guarantees
//!
//! - Spot price ([`dad_venue::Pool::at_spot`]): the best standing order,
//!   rounded up for an exact input and down for an exact output. No quote
//!   is over it.
//! - A quote allocates nothing.
//!
//! # Limits
//!
//! - A market with an oracle is `unsupported`: orders may be pegged to it.
//!   So is a market whose admin signs every order.
//! - An amount the standing orders do not fill, or that takes more than
//!   [`price::MAX_FILLS`] of them, is `no_depth`, as is one below a lot.
//! - A quote reads no vault: a vault frozen by its mint's issuer keeps its
//!   quote, and the program refuses the take.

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

pub use pool::OpenBookPool;

use accounts::Market;
use program::{instruction, PROGRAM};

/// The module.
pub struct OpenBookV2;

/// The module's one value: what a registry is handed.
pub static MODULE: OpenBookV2 = OpenBookV2;

static INFO: Info = Info {
    id: VenueId(197),
    name: "OpenBookV2",
    label: "OpenBook V2",
    aliases: &[],
    program: PROGRAM,
    image: Image::Upgradeable(2_059_821),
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
            prefix: &accounts::MARKET_DISC,
            len: Some(accounts::MARKET_LEN),
        },
        Watch {
            owner: PROGRAM,
            role: Role::Other,
            prefix: &accounts::SIDE_DISC,
            len: Some(accounts::SIDE_LEN),
        },
        Watch {
            owner: PROGRAM,
            role: Role::Other,
            prefix: &accounts::HEAP_DISC,
            len: Some(accounts::HEAP_LEN),
        },
    ],
    proved: &[ProgramBuild::new(
        PROGRAM,
        "a3eb0fad20778b31a20c6b98e4e61b8e9425ccbfb27a96f8165f70c0381bafa8",
        250_859_864,
    )],
    words: dad_venue::Words::OF_ITS_KIND,
};

fn market_of(role: Role, data: &[u8]) -> Option<Market> {
    Market::decode(data).filter(|_| role == Role::Pool)
}

impl Venue for OpenBookV2 {
    fn info(&self) -> &'static Info {
        &INFO
    }

    fn swaps(&self) -> &'static [&'static [u8]] {
        &[&instruction::PLACE_TAKE_ORDER]
    }

    fn names(&self, role: Role, data: &[u8]) -> Option<Named> {
        let market = market_of(role, data)?;
        Some(Named {
            mints: [market.base_mint, market.quote_mint],
            vaults: [Some(market.base_vault), Some(market.quote_vault)],
        })
    }

    /// A market's bytes stop no trade: its last second is on the clock.
    fn trading(&self, role: Role, data: &[u8]) -> Option<bool> {
        market_of(role, data).map(|_| true)
    }

    fn scan(&self, mint: &Address) -> Vec<Scan> {
        [Market::BASE_MINT_AT, Market::QUOTE_MINT_AT]
            .map(|at| Scan {
                program: PROGRAM,
                len: Some(accounts::MARKET_LEN as u32),
                at: (at as u16, mint.to_bytes()),
            })
            .to_vec()
    }

    /// Under three hundred markets, most of them quiet: listed at the
    /// router's start, not at their next trade.
    fn census(&self) -> bool {
        true
    }

    fn open(&self, at: &Candidate, accounts: &dyn Accounts) -> Result<Arc<dyn Pool>, Refusal> {
        OpenBookPool::open(at.pool, accounts).map(|pool| Arc::new(pool) as Arc<dyn Pool>)
    }

    /// No rule: no place of the instruction is a least output.
    fn row(&self) -> Row {
        Row {
            max_slack_bps: MAX_SLACK_BPS_CAP,
            max_impact_bps: 500,
            caps: 0,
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
