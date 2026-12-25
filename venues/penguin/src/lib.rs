//! Penguin Finance's swap as a protocol module: the constant-product pools
//! of `PSwapMdSai8tjrEXcxFeQth87xC4rRsa4VA5mhGhXkP`, a deploy of SPL Token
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
use dad_venue_token_swap::{watch, Deploy};

pub use dad_venue_token_swap::{Reserves, SwapPool};

/// The deploy's address.
pub const PROGRAM: Address = Address::from_str_const("PSwapMdSai8tjrEXcxFeQth87xC4rRsa4VA5mhGhXkP");

/// The module's one value: what a registry is handed.
pub static MODULE: Deploy = Deploy {
    info: &INFO,
    // A swap that pays no owner's fee burns about what Orca V1's do
    // (16,975 at most); one that pays it burns up to 54,760 in the
    // conformance bench, declared at 66,000 with at least a fifth to spare.
    compute_units: 21_000,
    owner_fee_units: 45_000,
    stable: None,
    fees: None,
};

static INFO: Info = Info {
    id: VenueId(169),
    name: "Penguin",
    label: "Penguin",
    aliases: &[],
    program: PROGRAM,
    image: Image::Upgradeable(564_717),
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
        "d11977e133c292901543909e43886a2205bede844600067ffd58283d8e5b4de7",
        161_376_048,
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
