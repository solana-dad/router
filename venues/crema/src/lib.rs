//! Crema as a protocol module: concentrated liquidity, priced by walking
//! the initialized ticks of the pool's tick arrays.
//!
//! A pool is one 748-byte account: its config, mints, vaults, tick spacing,
//! fee, liquidity and price. The scale of ticks is cut in arrays of 64
//! places, numbered from the lowest, at addresses derived from the pool; the
//! pool's map holds a bit for each array that holds an initialized tick. A
//! swap names the map and the arrays it may come to, in its order.
//!
//! Modules: [`program`] (address, seeds, discriminators), [`accounts`] (pool,
//! tick array, map), [`price`] (the swap loop), [`trade`] (the instruction),
//! [`decode`] (its swaps read back from a transaction). [`Crema`] is an
//! opened pool that quotes and builds.
//!
//! # What the program supports
//!
//! - One `swap` that pins either side: the input (its limit a least output)
//!   or the output (its limit a most input).
//! - It pays only token accounts of the wallet that signs: a leg for
//!   another recipient is declined (`recipient`).
//! - The classic token program on both sides; SOL is traded wrapped.
//! - A price limit: a leg names the end of the scale, so only the amounts
//!   stop a swap.
//!
//! # Pricing
//!
//! - The swap turns from one initialized tick to the next. Each turn takes
//!   the fee, a millionth's fraction of its input, from the input.
//! - A tick's `√P` is read from its array, not computed.
//! - What the protocol keeps of the fee stays in the pool and moves no
//!   amount the trader sees.
//!
//! # Guarantees
//!
//! - After [`dad_venue::Pool::work_out`] a quote reads no account: the
//!   ticks of its walks are laid out once each way.
//! - A quote says its turns, and a leg built with them declares the compute
//!   of so many ([`dad_venue::Quoted::walk_steps`]).
//! - Spot price ([`dad_venue::Pool::at_spot`]): the pool's price, or the
//!   first tick's past a stretch with no liquidity, less the fee. Every
//!   rounding is against the trader.
//!
//! # Limits
//!
//! - A swap past the [`ARRAYS_MOST`] tick arrays a leg names is `no_depth`,
//!   as is one that would pay nothing.
//! - A pool the program's authority stopped is `inactive`.

#![forbid(unsafe_code)]
#![doc(test(attr(forbid(unsafe_code))))]

pub mod accounts;
mod compute;
pub mod decode;
mod pool;
pub mod price;
pub mod program;
pub mod trade;

use std::sync::Arc;

use dad_venue::row::{CAP_EXACT_OUT_PINNED, MAX_SLACK_BPS_CAP};
use dad_venue::{
    Accounts, Address, Candidate, FloorRule, Image, Info, Inverse, Kind, Named, PinsOutput, Pool,
    ProgramBuild, Refusal, Role, Row, Scan, SignerBound, Venue, VenueId, Watch,
};

pub use pool::{Crema, ARRAYS_MOST};

use accounts::{array_of, PoolState, MAP_LEN, TICK_ARRAY_LEN};
use program::{account, instruction, PROGRAM};

/// The module.
pub struct CremaModule;

/// The module's one value: what a registry is handed.
pub static MODULE: CremaModule = CremaModule;

static INFO: Info = Info {
    id: VenueId(164),
    name: "Crema",
    label: "Crema",
    aliases: &[],
    program: PROGRAM,
    image: Image::Upgradeable(2_246_733),
    also_loads: &[],
    kind: Kind::Walk,
    inverse: Inverse::Closed,
    pins_output: PinsOutput {
        buy: true,
        sell: true,
    },
    // Measured by running the program (conformance point 4).
    signer_bound_output: SignerBound::BOTH,
    watch: &[
        Watch {
            owner: PROGRAM,
            role: Role::Pool,
            prefix: &account::POOL,
            len: Some(PoolState::LEN),
        },
        Watch {
            owner: PROGRAM,
            role: Role::Array,
            prefix: &account::TICK_ARRAY,
            len: Some(TICK_ARRAY_LEN),
        },
        // The map names no pool: it is a list a quote reads.
        Watch {
            owner: PROGRAM,
            role: Role::Other,
            prefix: &account::TICK_ARRAY_MAP,
            len: Some(MAP_LEN),
        },
    ],
    proved: &[ProgramBuild::new(
        PROGRAM,
        "5a086ad2a968c86ef6381895212b2a40f097b9a2adcd87a675a54b0410b71e3b",
        169_658_954,
    )],
    // What a list of venues says of it: a quote walks the pool's ticks.
    words: dad_venue::Words {
        depth: Some("tick_walk"),
        split: None,
        exact_out: None,
        aliases: None,
    },
};

/// `swap` with the input pinned: its second amount is a real minimum of the
/// output. With the output pinned the same bytes are the most input: no
/// rule.
static RULES: [FloorRule; 1] = [FloorRule {
    disc_len: 8,
    disc: instruction::SWAP,
    data_len: trade::DATA_LEN as u16,
    mode_off: trade::MODE_AT,
    mode_val: trade::MODE_EXACT_IN,
    zero_off: 0,
    zero_len: 0,
    min_off: trade::LIMIT_AT,
}];

impl Venue for CremaModule {
    fn info(&self) -> &'static Info {
        &INFO
    }

    /// The program's one swap, which pins either side.
    fn swaps(&self) -> &'static [&'static [u8]] {
        &[&instruction::SWAP]
    }

    /// Token A, the pool's base, and token B.
    fn names(&self, role: Role, data: &[u8]) -> Option<Named> {
        let state = PoolState::decode(data).filter(|_| role == Role::Pool)?;
        Some(Named {
            mints: [state.mint_a, state.mint_b],
            vaults: [Some(state.vault_a), Some(state.vault_b)],
        })
    }

    /// Until the program's authority stops it.
    fn trading(&self, role: Role, data: &[u8]) -> Option<bool> {
        PoolState::decode(data)
            .filter(|_| role == Role::Pool)
            .map(|state| !state.paused)
    }

    fn scan(&self, mint: &Address) -> Vec<Scan> {
        [PoolState::MINT_A_AT, PoolState::MINT_B_AT]
            .map(|at| Scan {
                program: PROGRAM,
                len: Some(PoolState::LEN as u32),
                at: (at as u16, mint.to_bytes()),
            })
            .to_vec()
    }

    /// A tick array names its pool.
    fn pool_of(&self, role: Role, data: &[u8]) -> Option<Address> {
        (role == Role::Array)
            .then(|| array_of(data).map(|(pool, _, _)| pool))
            .flatten()
    }

    /// A few tens of pools, most trading seldom: listed at the router's start,
    /// not at their next trade.
    fn census(&self) -> bool {
        true
    }

    fn open(&self, at: &Candidate, accounts: &dyn Accounts) -> Result<Arc<dyn Pool>, Refusal> {
        Crema::at(at.pool, accounts).map(|pool| Arc::new(pool) as Arc<dyn Pool>)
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
