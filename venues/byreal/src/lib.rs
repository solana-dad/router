//! Byreal as a protocol module: concentrated liquidity, priced by
//! walking the initialized ticks of the pool's tick arrays.
//!
//! Byreal's program is built from the source of Raydium's concentrated
//! pools: the same accounts, seeds, instructions and swap loop. The walk,
//! the quote, the leg and the compute it declares are that module's
//! ([`dad_venue_raydium_clmm::Concentrated`]); this crate is what Byreal's
//! build reads differently, and its own declaration.
//!
//! Modules: [`program`] (address, discriminators, the addresses a pool
//! derives), [`decode`] (the trade decoder). [`accounts`] and [`tick`] are
//! the shared layout's.
//!
//! # Pricing
//!
//! - The fee is taken from the input, at the pool's own rate where it sets
//!   one (byte 393), otherwise its config's. The byte Raydium reads as a
//!   fee mode is padding here.
//! - A tick array in the dynamic layout is read as the same ticks, and a
//!   turn across one is declared 23,000 units more.
//! - A Token-2022 transfer fee is priced as the program's `swap_v2` moves it,
//!   by the schedule at the clock's epoch, on input and output alike.
//!
//! # Guarantees
//!
//! - Spot price: `swap_v2` charges a fixed fee, so no swap is paid more
//!   than the spot answer.
//!
//! # Limits
//!
//! - Not priced: a pool whose decay fee is on (bit 0 of byte 1,096).
//!   `swap_v2` would trade it; this module does not. Bit 3 of that
//!   byte names the quote token, which `swap_v2` does not read.
//! - Not priced: a pool whose dynamic fee is on (bit 4 of byte 1,096).
//!   `swap_v2` refuses it (`SwapDynamicFeeEnabled`, 6048), so only
//!   `swap_v3_dyn` trades it.
//! - Not priced: `swap_v3_dyn`.
//! - Not priced: an exact-out whose output's mint withholds a transfer fee.
//!   `swap_v2` holds the output asked for to what leaves the vault, which is
//!   more by the fee, and refuses it.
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
use dad_venue_raydium_clmm::{Concentrated, DynamicArrays, MoreUnits};

pub use dad_venue_raydium_clmm::{accounts, tick, ARRAYS_MOST};

use program::{account, MEMO_PROGRAM, PROGRAM};

/// The module's one value: what a registry is handed.
pub static MODULE: Concentrated = Concentrated {
    info: &INFO,
    fee: FeeLayout::Own,
    dynamic_arrays: Some(DynamicArrays {
        discriminator: account::DYN_TICK_ARRAY_STATE,
        // What a turn burns more when its tick is in a dynamic array than
        // the fixed-array budget declares. Measured on the recorded pools:
        // a one-turn sale burnt 73,099 against 65,712, and a five-turn sale
        // 142,504 against 112,736. 23,000 a turn covers both and leaves the
        // sixth the proof keeps under the declaration.
        turn_units: 23_000,
    }),
    jit: false,
    pins_withheld_output: false,
    census: false,
    more: MoreUnits::NONE,
};

static INFO: Info = Info {
    id: VenueId(129),
    name: "Byreal",
    label: "Byreal",
    aliases: &["byreal"],
    program: PROGRAM,
    image: Image::Upgradeable(1_498_093),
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
            prefix: &account::DYN_TICK_ARRAY_STATE,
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
        "22f2309b6211d98d982d76cae4b0295d6afe119523de58f4d86a3a35854aa135",
        473_252_785,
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
