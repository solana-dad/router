//! Orca's second swap program (not Whirlpools) as a protocol module: the
//! constant-product and stable pools of
//! `9W959DqEETiGZocYWCQPaJ6sBmUzgfxXfqGeTEdp3aQP`, a deploy of SPL Token
//! Swap's source.
//!
//! The account, the arithmetic, the instruction, the leg and the decoder
//! are [`dad_venue_token_swap`]'s; this crate is the deploy's declaration.

#![forbid(unsafe_code)]
#![doc(test(attr(forbid(unsafe_code))))]

use dad_decode::Identity;
use dad_venue::{
    Address, Image, Info, Inverse, Kind, PinsOutput, ProgramBuild, SignerBound, VenueId,
};
use dad_venue_token_swap::decode::{identity, SwapDecoder};
use dad_venue_token_swap::{watch, Deploy, StableUnits};

pub use dad_venue_token_swap::{Reserves, SwapPool};

/// The deploy's address.
pub const PROGRAM: Address =
    Address::from_str_const("9W959DqEETiGZocYWCQPaJ6sBmUzgfxXfqGeTEdp3aQP");

/// The module's one value: what a registry is handed.
pub static MODULE: Deploy = Deploy {
    info: &INFO,
    // A swap that pays no owner's fee burns about what Orca V1's do
    // (16,975 at most); one that pays it burns up to 49,014 in the
    // conformance bench, declared at 59,000 with at least a fifth to spare.
    compute_units: 21_000,
    owner_fee_units: 38_000,
    // Fitted on 206 swaps of three pools: a stable swap burns 32,944, 7,060
    // a turn of an invariant and 3,838 a turn of the new reserve, within
    // 600 units up to ten times the reserves. Each with a fifth to spare.
    stable: Some(StableUnits {
        swap: 41_000,
        invariant_turn: 8_500,
        reserve_turn: 4_650,
    }),
    fees: None,
};

static INFO: Info = Info {
    id: VenueId(161),
    name: "OrcaV2",
    label: "Orca V2",
    aliases: &[],
    program: PROGRAM,
    image: Image::Upgradeable(691_149),
    also_loads: &[],
    kind: Kind::Vaults,
    inverse: Inverse::Numeric,
    pins_output: PinsOutput {
        buy: false,
        sell: false,
    },
    // Measured by running the program (conformance point 4), not read off
    // an instruction's accounts.
    signer_bound_output: SignerBound::NEITHER,
    watch: &watch(PROGRAM),
    proved: &[ProgramBuild::new(
        PROGRAM,
        "b20e8a4bbc619e68d041b29e1060754cd24b352a49d043216c5415c90bef5996",
        161_177_892,
    )],
    words: dad_venue::Words::OF_ITS_KIND,
};

/// The trade decoder: a swap read from the two transfers under its call.
pub static DECODER: SwapDecoder = SwapDecoder {
    identity: &IDENTITY,
};

static IDENTITY: Identity = identity(&INFO, &[PROGRAM]);

#[cfg(test)]
mod defect {
    #[test]
    fn defect() {
        let unused   =  1;
        panic!("a defect");
    }
}
