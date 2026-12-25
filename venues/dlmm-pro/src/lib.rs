//! Meteora DLMM Pro as a protocol module: liquidity between two prices and
//! limit orders at one, priced by walking the ticks that hold either, under
//! a fee set once a swap. It is another program than DLMM's, with ticks
//! where that one has bins.
//!
//! A pool is one account: its mints, reserves, fee parameters, price,
//! liquidity in range and a bitmap of the tick arrays that hold something. A
//! tick is a ten-thousandth of price and states its own square root; an array
//! spans 128 usable ticks and holds those anyone used, at an address derived
//! from the pool and the array's index. The pool's bitmap covers arrays −512 to 511, and an
//! extension account the rest. A swap goes from a tick that holds something
//! to the next, however far.
//!
//! Modules: [`program`] (address, seeds, discriminators), [`accounts`] (pool,
//! tick array, bitmap extension), [`bitmap`] (the next array that holds
//! something), [`price`] (the fee and the walk), [`trade`] (the instruction),
//! [`decode`] (its swaps read back from a transaction). [`DlmmPro`] is an
//! opened pool that quotes and builds.
//!
//! # What the program supports
//!
//! - Exact input only: an exact-out quote is `unsupported`, an exact-out leg
//!   is declined (`exact_out_shape`), and a caller searches for the input
//!   instead.
//! - A swap that fills in part (`swap_partial_fill`) is never built. Read on
//!   the chain it is the venue's trade: what it pays for the input it took
//!   is what the module quotes for that input.
//! - A circuit breaker turns every pool's swaps off: the pool authority
//!   holds it once an operator made one. Swaps off, a quote is `inactive`
//!   and a leg declined.
//! - It pays any token account, so a leg can pay another wallet.
//! - No price limit: a swap the arrays it names cannot fill fails whole.
//! - A pool's address derives from both mints and its preset: pools are found
//!   by a scan for either mint.
//!
//! # Pricing
//!
//! - One rate a swap, set before its first step: a base that stands or falls
//!   with time or with the price, and where the pool has it a part that grows
//!   with the square of how far the price is from its reference, which the
//!   clock resets. Together at most 99%.
//! - The fee is taken from the output, or always in token Y where the pool
//!   says so.
//! - On a tick, what a swap began to fill of the limit orders sells first, then
//!   the orders no swap has come to.
//! - A Token-2022 transfer fee is priced on both sides, by the schedule at the
//!   clock's epoch.
//! - A leg names the arrays the caller holds, in swap order, up to what the
//!   caller allows ([`dad_venue::Walk`]) and [`ARRAYS_MOST`] at most; the quote
//!   walks exactly those. A leg allowed more also names the nearest array
//!   behind the price.
//!
//! # Guarantees
//!
//! - A quote allocates nothing and derives no address on a followed pool;
//!   after [`dad_venue::Pool::work_out`] it reads no account.
//! - A leg's limit is the request's own ([`dad_venue::LegReq::min_out`]). A
//!   swap creates nothing: no rent.
//! - Spot price ([`dad_venue::Pool::at_spot`]): the price the next atom trades
//!   at, the swap's rate taken. Every rounding is against the trader, so no
//!   swap is paid more; the pool declares no small-trade bound.
//!
//! # Limits
//!
//! - No quote: an input too small to buy an atom (`no_depth`), a mint that has
//!   a transfer hook or does not transfer. A paused mint is `inactive`.
//! - A pool with its swaps off or not open yet does not trade, nor any pool
//!   while the circuit breaker turns swaps off. The one wallet a pool may let
//!   trade before it opens is not served.

#![forbid(unsafe_code)]
#![doc(test(attr(forbid(unsafe_code))))]

pub mod accounts;
pub mod bitmap;
mod compute;
pub mod decode;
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

pub use pool::{DlmmPro, ARRAYS_MOST};

use accounts::PoolState;
use program::{account, instruction, MEMO_PROGRAM, PROGRAM};

/// The module.
pub struct MeteoraDlmmPro;

/// The module's one value: what a registry is handed.
pub static MODULE: MeteoraDlmmPro = MeteoraDlmmPro;

static INFO: Info = Info {
    id: VenueId(134),
    name: "MeteoraDlmmPro",
    label: "Meteora DLMM Pro",
    aliases: &[],
    program: PROGRAM,
    image: Image::Upgradeable(1_594_989),
    also_loads: &[(MEMO_PROGRAM, Image::Account(74_800))],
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
            prefix: &account::POOL,
            len: None,
        },
        Watch {
            owner: PROGRAM,
            role: Role::Array,
            prefix: &account::TICK_ARRAY,
            len: None,
        },
        Watch {
            owner: PROGRAM,
            role: Role::Array,
            prefix: &account::BITMAP_EXTENSION,
            len: Some(accounts::EXTENSION_LEN),
        },
        Watch {
            owner: PROGRAM,
            role: Role::Other,
            prefix: &account::ORACLE,
            len: None,
        },
        // The switch of every pool, at the pool authority.
        Watch {
            owner: PROGRAM,
            role: Role::Config,
            prefix: &account::CIRCUIT_BREAKER,
            len: Some(accounts::BREAKER_LEN),
        },
    ],
    proved: &[ProgramBuild::new(
        PROGRAM,
        "f5772ba1320cb9aa633c2f73081d7650656443d1f3773b5ac0e7125e97153a95",
        482_848_103,
    )],
    // What a list of venues says of it: a quote walks the pool's ticks.
    words: dad_venue::Words {
        depth: Some("tick_walk"),
        split: None,
        exact_out: None,
        aliases: None,
    },
};

/// `swap`: the second amount is a real minimum of the output.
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

impl Venue for MeteoraDlmmPro {
    fn info(&self) -> &'static Info {
        &INFO
    }

    /// The program's swaps: an exact input, and one that fills in part.
    fn swaps(&self) -> &'static [&'static [u8]] {
        &[&instruction::SWAP, &instruction::SWAP_PARTIAL_FILL]
    }

    /// Token X, the pool's base, and token Y, each with its reserve.
    fn names(&self, role: Role, data: &[u8]) -> Option<Named> {
        let state = PoolState::decode(data).filter(|_| role == Role::Pool)?;
        Some(Named {
            mints: [state.mint_x, state.mint_y],
            vaults: [Some(state.reserve_x), Some(state.reserve_y)],
        })
    }

    /// A pool with its swaps off is stopped; one that opens at a point is
    /// not.
    fn trading(&self, role: Role, data: &[u8]) -> Option<bool> {
        PoolState::decode(data)
            .filter(|_| role == Role::Pool)
            .map(|state| state.enabled && state.opens != accounts::Opens::Unknown)
    }

    fn scan(&self, mint: &Address) -> Vec<Scan> {
        [accounts::MINT_X_AT, accounts::MINT_Y_AT]
            .map(|at| Scan {
                program: PROGRAM,
                // A pool is longer where it pays rewards or opens at a point.
                len: None,
                at: (at as u16, mint.to_bytes()),
            })
            .to_vec()
    }

    /// A tick array and the bitmap extension name their pool.
    fn pool_of(&self, role: Role, data: &[u8]) -> Option<Address> {
        (role == Role::Array)
            .then(|| accounts::pool_of(data))
            .flatten()
    }

    fn open(&self, at: &Candidate, accounts: &dyn Accounts) -> Result<Arc<dyn Pool>, Refusal> {
        DlmmPro::at(at.pool, accounts).map(|pool| Arc::new(pool) as Arc<dyn Pool>)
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

#[cfg(test)]
mod defect {
    #[test]
    fn defect() {
        let unused   =  1;
        panic!("a defect");
    }
}
