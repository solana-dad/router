//! Orca Whirlpool as a protocol module: concentrated liquidity, priced by
//! walking the initialized ticks of the pool's tick arrays, under a fixed or
//! an adaptive fee.
//!
//! A pool is one 653-byte account: mints, vaults, tick spacing, fee rate,
//! liquidity in range, price and tick. Tick arrays (88 ticks each, fixed or
//! dynamic layout) live at addresses derived from the pool and their first
//! tick. A pool with an adaptive fee has an oracle at an address derived from
//! the pool, and the fee depends on it.
//!
//! Modules: [`program`] (address, seeds, discriminators, pool, array and
//! oracle addresses), [`accounts`] (pool, tick arrays, oracle), [`tick`] (tick
//! to price), [`price`] (the swap loop, the adaptive fee, transfer fees),
//! [`trade`] (the two instructions). [`Whirlpool`] is an opened pool that
//! quotes and builds.
//!
//! # What the program supports
//!
//! - Exact output on both sides; `swap` when both mints are on the token
//!   program, `swap_v2` otherwise.
//! - It pays any token account, so a leg can pay another wallet.
//! - An instruction names three tick arrays, so a swap walks three at most.
//!   How many a leg names is the caller's choice ([`dad_venue::Walk`]), and the
//!   quote walks exactly those. A missing array is walked as empty, as the
//!   program does.
//! - A pool's address derives from its config, both mints and its fee tier
//!   ([`program::whirlpool`]), not from one coin: [`dad_venue::Venue::derive`]
//!   answers nothing, and pools are opened from their accounts.
//!
//! # Pricing
//!
//! - A Token-2022 transfer fee is priced on both sides, by the schedule at the
//!   clock's epoch.
//! - A fixed-fee pool never has an oracle, and its oracle address is neither
//!   read nor listed. An adaptive-fee pool whose oracle the caller does not
//!   hold has no quote.
//! - A leg's compute is a sum of parts (instruction, derived addresses, quote
//!   turns and ticks crossed, rewards, adaptive fee, mint extensions), each
//!   the most measured on the program. A leg built without its quote's turns
//!   declares the transaction maximum.
//!
//! # Guarantees
//!
//! - A quote allocates nothing and derives no address on a followed pool;
//!   after [`dad_venue::Pool::work_out`] it reads no account.
//! - A leg's limits are the request's own ([`dad_venue::LegReq::min_out`],
//!   [`dad_venue::LegReq::max_in`]). A swap creates nothing: no rent.
//! - Spot price: what an amount is worth at the price the next atom trades at
//!   ([`Whirlpool::at_spot`]).
//!
//! # Limits
//!
//! - An exact-in swap that would reach the end of the price scale has no quote
//!   (`no_depth`): the program would run it, taking less than given.
//! - A mint with a transfer hook, or that does not transfer, is not priced; a
//!   paused mint is `inactive`.
//! - An input too small to buy an atom is quoted at nothing, and the program
//!   runs it for nothing.

#![forbid(unsafe_code)]
#![doc(test(attr(forbid(unsafe_code))))]

pub mod accounts;
mod compute;
#[cfg(any(test, feature = "count"))]
pub mod count;
pub mod decode;
mod kept;
mod laid;
mod pool;
mod prepared;
pub mod price;
pub mod program;
pub mod tick;
pub mod trade;
mod worked;

use std::sync::Arc;

use dad_venue::row::{CAP_EXACT_OUT_PINNED, MAX_SLACK_BPS_CAP};
use dad_venue::{
    Accounts, Address, Candidate, FloorRule, Image, Info, Inverse, Kind, Named, PinsOutput, Pool,
    ProgramBuild, Refusal, Role, Row, Scan, SignerBound, Venue, VenueId, Watch,
};

pub use pool::{Whirlpool, ARRAYS_MOST};

use accounts::PoolState;
use program::{account, instruction, MEMO_PROGRAM, PROGRAM};

/// The module.
pub struct OrcaWhirlpool;

/// The module's one value: what a registry is handed.
pub static MODULE: OrcaWhirlpool = OrcaWhirlpool;

static INFO: Info = Info {
    id: VenueId(10),
    name: "OrcaWhirlpool",
    label: "Orca Whirlpool",
    aliases: &["Orca", "whirlpool"],
    program: PROGRAM,
    image: Image::Upgradeable(10_485_760),
    also_loads: &[(MEMO_PROGRAM, Image::Account(74_800))],
    kind: Kind::Walk,
    inverse: Inverse::Closed,
    pins_output: PinsOutput {
        buy: true,
        sell: true,
    },
    signer_bound_output: SignerBound::NEITHER,
    watch: &[
        Watch {
            owner: PROGRAM,
            role: Role::Pool,
            prefix: &account::WHIRLPOOL,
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
            prefix: &account::DYNAMIC_TICK_ARRAY,
            len: None,
        },
        Watch {
            owner: PROGRAM,
            role: Role::Other,
            prefix: &account::ORACLE,
            len: None,
        },
    ],
    proved: &[ProgramBuild::new(
        PROGRAM,
        "94da79f11a6c57646c7483cbee37dbb135d91dbe4c2a6200e3ef24f4ca776273",
        457_152_296,
    )],
    // What a list of venues says of it: a quote walks the pool's tick arrays.
    words: dad_venue::Words {
        depth: Some("tick_walk"),
        split: None,
        exact_out: None,
        // The spellings it has always listed.
        aliases: Some(&["Orca", "OrcaWhirlpool", "whirlpool"]),
    },
};

/// `swap` and `swap_v2` with the input pinned: the second amount is a
/// real minimum of the output. With the output pinned the same bytes are
/// the ceiling of the input: no rule.
static RULES: [FloorRule; 2] = [
    FloorRule {
        disc_len: 8,
        disc: instruction::SWAP,
        data_len: trade::DATA_LEN as u16,
        mode_off: trade::MODE_AT,
        mode_val: trade::MODE_EXACT_IN,
        zero_off: 0,
        zero_len: 0,
        min_off: trade::SECOND_AMOUNT_AT,
    },
    FloorRule {
        disc_len: 8,
        disc: instruction::SWAP_V2,
        data_len: trade::DATA_LEN_V2 as u16,
        mode_off: trade::MODE_AT,
        mode_val: trade::MODE_EXACT_IN,
        zero_off: 0,
        zero_len: 0,
        min_off: trade::SECOND_AMOUNT_AT,
    },
];

impl Venue for OrcaWhirlpool {
    fn info(&self) -> &'static Info {
        &INFO
    }

    /// The program's swaps: `swap` and `swap_v2`.
    fn swaps(&self) -> &'static [&'static [u8]] {
        &[&instruction::SWAP, &instruction::SWAP_V2]
    }

    /// Token A, the pool's base, and token B, each with its vault. The
    /// pool prices on its price and its arrays and reads neither vault:
    /// they are the accounts its leg names, which hold its tokens.
    fn names(&self, role: Role, data: &[u8]) -> Option<Named> {
        let state = PoolState::decode(data).filter(|_| role == Role::Pool)?;
        Some(Named {
            mints: [state.token_mint_a, state.token_mint_b],
            vaults: [Some(state.token_vault_a), Some(state.token_vault_b)],
        })
    }

    /// Nothing in a pool's account stops it: the time trading is enabled
    /// at is its oracle's, and a mint paused is the mint's.
    fn trading(&self, role: Role, data: &[u8]) -> Option<bool> {
        PoolState::decode(data)
            .filter(|_| role == Role::Pool)
            .map(|_| true)
    }

    /// No pool is derived from a mint alone: a mint is found as a pool's
    /// token A or its token B.
    fn scan(&self, mint: &Address) -> Vec<Scan> {
        [PoolState::MINT_A_AT, PoolState::MINT_B_AT]
            .map(|at| Scan {
                program: PROGRAM,
                len: None,
                at: (at as u16, mint.to_bytes()),
            })
            .to_vec()
    }

    fn tiers(&self, a: &Address, b: &Address) -> Vec<Candidate> {
        program::tiers(a, b).map(Candidate::account).collect()
    }

    /// A tick array and an oracle name their pool.
    fn pool_of(&self, role: Role, data: &[u8]) -> Option<Address> {
        matches!(role, Role::Array | Role::Other)
            .then(|| accounts::pool_of(data))
            .flatten()
    }

    fn open(&self, at: &Candidate, accounts: &dyn Accounts) -> Result<Arc<dyn Pool>, Refusal> {
        Whirlpool::open(at.pool, accounts, None).map(|pool| Arc::new(pool) as Arc<dyn Pool>)
    }

    fn row(&self) -> Row {
        Row {
            max_slack_bps: MAX_SLACK_BPS_CAP,
            // The bound reads the pool's two vaults: it has a meaning here.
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
