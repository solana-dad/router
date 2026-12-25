//! PancakeSwap's concentrated-liquidity pools as a protocol module, priced
//! by walking the initialized ticks of the pool's tick arrays.
//!
//! The program is built from the source of Raydium's concentrated pools:
//! the same accounts, seeds, instructions and swap loop. The walk, the
//! quote, the leg and the compute it declares are that module's
//! ([`dad_venue_raydium_clmm::Concentrated`]); this crate is what this
//! build reads differently, and its own declaration.
//!
//! Modules: [`program`] (address, the addresses a pool derives), [`decode`]
//! (the trade decoder). [`accounts`] and [`tick`] are the shared layout's.
//!
//! # Pricing
//!
//! - The fee is the config's rate, taken from the input. The bytes Raydium
//!   reads as a fee mode and a dynamic fee are padding here.
//! - A Token-2022 transfer fee is priced as the program's `swap_v2` moves it,
//!   by the schedule at the clock's epoch, on input and output alike.
//!
//! # Guarantees
//!
//! - Spot price: the fee is fixed, so no swap is paid more than the spot
//!   answer.
//!
//! # Limits
//!
//! - Not priced: an exact-out whose output's mint withholds a transfer fee.
//!   `swap_v2` holds the output asked for to what leaves the vault, which is
//!   more by the fee, and refuses it.
//! - The program is an older build than Raydium's and burns more:
//!   [`MoreUnits`] says what its legs declare for it.
//! - No reads for a swap priced on chain ([`dad_venue::Pool::jit`]).
//! - No quote and no leg where the extension address holds an account the
//!   program would refuse (another owner, or the program's own of the wrong
//!   length).

#![forbid(unsafe_code)]
#![doc(test(attr(forbid(unsafe_code))))]

pub mod decode;
pub mod program;

use dad_venue::{
    Image, Info, Inverse, Kind, PinsOutput, ProgramBuild, Role, SignerBound, VenueId, Watch,
};
use dad_venue_raydium_clmm::accounts::FeeLayout;
use dad_venue_raydium_clmm::{Concentrated, MoreUnits};

pub use dad_venue_raydium_clmm::{accounts, tick, ARRAYS_MOST};

use program::{account, MEMO_PROGRAM, PROGRAM};

/// The module's one value: what a registry is handed.
pub static MODULE: Concentrated = Concentrated {
    info: &INFO,
    fee: FeeLayout::Plain,
    dynamic_arrays: None,
    jit: false,
    pins_withheld_output: false,
    census: false,
    // Measured on the recorded pools, walks of 1 to 55 turns both ways and
    // both modes, against what the leg declares for this program's source
    // as Raydium builds it: the least line that holds each with the sixth a
    // transaction adds to spare.
    more: MoreUnits {
        swap: 24_000,
        turn: 8_500,
        array: 9_000,
    },
};

static INFO: Info = Info {
    id: VenueId(133),
    name: "PancakeSwap",
    label: "PancakeSwap",
    aliases: &["pancakeswap"],
    program: PROGRAM,
    image: Image::Upgradeable(1_330_301),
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
            prefix: &account::POOL_STATE,
            len: None,
        },
        Watch {
            owner: PROGRAM,
            role: Role::Config,
            prefix: &account::AMM_CONFIG,
            len: None,
        },
        Watch {
            owner: PROGRAM,
            role: Role::Array,
            prefix: &account::TICK_ARRAY_STATE,
            len: None,
        },
        Watch {
            owner: PROGRAM,
            role: Role::Array,
            prefix: &account::TICK_ARRAY_BITMAP_EXTENSION,
            len: None,
        },
        Watch {
            owner: PROGRAM,
            role: Role::Other,
            prefix: &account::OBSERVATION_STATE,
            len: None,
        },
    ],
    proved: &[ProgramBuild::new(
        PROGRAM,
        "9ce4a4342cc1bf1dbc7f94da433811593ebd8bcb3ae47487c74421726c0d1978",
        432_564_695,
    )],
    // What a list of venues says of it: a quote walks the pool's tick arrays.
    words: dad_venue::Words {
        depth: Some("tick_walk"),
        split: None,
        exact_out: None,
        aliases: None,
    },
};

#[cfg(test)]
mod defect {
    #[test]
    fn defect() {
        let unused   =  1;
        panic!("a defect");
    }
}
