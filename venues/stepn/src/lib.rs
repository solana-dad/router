//! StepN's swap as a protocol module: the constant-product pools
//! of `Dooar9JkhdZ7J3LHN3A7YCuoGRUggXhQaG4kijfLGU2j`, a deploy of SPL Token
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
pub const PROGRAM: Address =
    Address::from_str_const("Dooar9JkhdZ7J3LHN3A7YCuoGRUggXhQaG4kijfLGU2j");

/// The module's one value: what a registry is handed.
pub static MODULE: Deploy = Deploy {
    info: &INFO,
    // Every pool charges the owner's fee: a swap burns 39,231 to 49,407 in
    // the conformance bench, and is declared at 60,000, a fifth over.
    compute_units: 21_000,
    owner_fee_units: 39_000,
    stable: None,
    fees: None,
};

static INFO: Info = Info {
    id: VenueId(168),
    name: "StepN",
    label: "StepN",
    aliases: &[],
    program: PROGRAM,
    image: Image::Upgradeable(403_661),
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
        "2247b4724f76cdc0ea53d5e0cd642e4b3932474324cd5673e9a0e57b71c8265b",
        477_032_123,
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
