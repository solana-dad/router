//! JupLend as a protocol module: pools whose reserves are their positions in
//! a lending market.
//!
//! A pool holds no token. What it supplied to the market trades as one
//! constant product, what it borrowed there as another, both inside a range
//! around a center price; a swap moves the two positions and the market's
//! vaults, and interest moves the reserves by the second between swaps.
//!
//! Modules: [`program`] (addresses, seeds, discriminators), [`accounts`]
//! (pool, the market's reserve of a token, the pool's positions), [`price`]
//! (interest, the two products, the split between them, the market's
//! limits), [`trade`] (the instructions). [`JupLendPool`] is an opened pool
//! that quotes and builds.
//!
//! # What the program supports
//!
//! - Exact input and exact output on both sides (`swap_in`, `swap_out`).
//! - It can pay another wallet through three accounts of that wallet's; the
//!   module pays the one that signs.
//! - A swap inside a transaction names 25 accounts and calls the market three
//!   to four times: it is declared at 260,000 units.
//!
//! # Pricing
//!
//! - The fee is the pool's own, from the input.
//! - A swap goes to both products so that they end at one price.
//! - A quote is held to what the program refuses: an amount under a
//!   thousandth of a token or over half of what trades, a reserve left under
//!   a ten-thousandth of the other, the pool's limits at the market, which
//!   open by the second, the market's most use of a token, and what it has
//!   supplied and not lent.
//!
//! # Guarantees
//!
//! - A quote allocates nothing and derives no address; after
//!   [`dad_venue::Pool::work_out`] it reads no account.
//! - Spot price ([`dad_venue::Pool::at_spot`]): the better of the two
//!   products' prices, the fee taken. Every rounding is against the trader,
//!   so no swap is paid more; the pool declares no small-trade bound.
//!
//! # Limits
//!
//! - Not priced: a pool whose center price an oracle program answers, one
//!   whose range or center is on its way to another value or follows the
//!   price, one that stops short of the market's whole use of a token, and
//!   one whose mint withholds a transfer fee (the market counts what its
//!   vault is given).
//! - No quote (`no_depth`) for an output over what the market has supplied and
//!   not lent of the token: its vault can hold more, by what the market earned
//!   and has not collected.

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

pub use pool::JupLendPool;

use accounts::PoolState;
use program::{account, instruction, MARKET_PROGRAM, ORACLE_PROGRAM, PROGRAM};

/// The module.
pub struct JupLend;

/// The module's one value: what a registry is handed.
pub static MODULE: JupLend = JupLend;

static INFO: Info = Info {
    id: VenueId(135),
    name: "JupLend",
    label: "JupLend AMM",
    aliases: &[],
    program: PROGRAM,
    image: Image::Upgradeable(1_248_349),
    also_loads: &[
        (MARKET_PROGRAM, Image::Upgradeable(791_209)),
        (ORACLE_PROGRAM, Image::Upgradeable(795_085)),
    ],
    kind: Kind::Vaults,
    inverse: Inverse::Closed,
    pins_output: PinsOutput {
        buy: true,
        sell: true,
    },
    signer_bound_output: SignerBound::BOTH,
    watch: &[
        Watch {
            owner: PROGRAM,
            role: Role::Pool,
            prefix: &account::POOL,
            len: Some(accounts::POOL_LEN),
        },
        Watch {
            owner: MARKET_PROGRAM,
            role: Role::Other,
            prefix: &account::RESERVE,
            len: None,
        },
        Watch {
            owner: MARKET_PROGRAM,
            role: Role::Other,
            prefix: &account::SUPPLY_POSITION,
            len: None,
        },
        Watch {
            owner: MARKET_PROGRAM,
            role: Role::Other,
            prefix: &account::BORROW_POSITION,
            len: None,
        },
    ],
    proved: &[
        ProgramBuild::new(
            PROGRAM,
            "69d328bc3a73321f13cb9eabdb400f128fb972fb8357dcdaa923e0465751cb84",
            473_720_900,
        ),
        ProgramBuild::new(
            MARKET_PROGRAM,
            "afc2ffb48042500766b47dada39603d2aeb36caab3751ad37b4ffafcd437883b",
            453_953_579,
        ),
        // Named by every swap, and called by none of a pool priced here.
        ProgramBuild::new(
            ORACLE_PROGRAM,
            "d6d7592619a15e7a6c7e39185eb27b99fa3c79dfbbfd1b15fc6204c969aa8cac",
            466_022_647,
        ),
    ],
    // What a list of venues says of it: a pool's depth is its position in a
    // market that the pools of a token share, and a split through two of them
    // moves the same vault.
    words: dad_venue::Words {
        depth: Some("financials"),
        split: Some("shared_vault"),
        exact_out: None,
        aliases: None,
    },
};

/// `swap_in`: the second amount is a real minimum of the output. `swap_out`
/// pins the output: no rule.
static RULES: [FloorRule; 1] = [FloorRule {
    disc_len: 8,
    disc: instruction::SWAP_IN,
    data_len: trade::DATA_LEN as u16,
    mode_off: MODE_NONE,
    mode_val: 0,
    zero_off: 0,
    zero_len: 0,
    min_off: trade::LIMIT_AT,
}];

impl Venue for JupLend {
    fn info(&self) -> &'static Info {
        &INFO
    }

    fn swaps(&self) -> &'static [&'static [u8]] {
        &[&instruction::SWAP_IN, &instruction::SWAP_OUT]
    }

    /// Its two mints. The vaults are the market's, which every pool of a
    /// token shares.
    fn names(&self, role: Role, data: &[u8]) -> Option<Named> {
        let state = PoolState::decode(data).filter(|_| role == Role::Pool)?;
        Some(Named {
            mints: state.mints,
            vaults: [None, None],
        })
    }

    fn trading(&self, role: Role, data: &[u8]) -> Option<bool> {
        PoolState::decode(data)
            .filter(|_| role == Role::Pool)
            .map(|state| !state.paused)
    }

    fn scan(&self, mint: &Address) -> Vec<Scan> {
        [accounts::MINT_0_AT, accounts::MINT_1_AT]
            .map(|at| Scan {
                program: PROGRAM,
                len: Some(accounts::POOL_LEN as u32),
                at: (at as u16, mint.to_bytes()),
            })
            .to_vec()
    }

    fn open(&self, at: &Candidate, accounts: &dyn Accounts) -> Result<Arc<dyn Pool>, Refusal> {
        JupLendPool::at(at.pool, accounts).map(|pool| Arc::new(pool) as Arc<dyn Pool>)
    }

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
