//! Orca's first swap program (not Whirlpools) as a protocol module: the
//! legacy constant-product pools of `DjVE6JNiYqPL2QXyCUUh8rNjHrbz9hXHNYt99MQ59qw1`,
//! an immutable deploy of SPL Token Swap's source.
//!
//! The account, the arithmetic, the instruction, the leg and the decoder
//! are [`dad_venue_token_swap`]'s; this crate is the deploy's declaration.
//! Every initialized pool is constant product with no owner's trade fee.

#![forbid(unsafe_code)]
#![doc(test(attr(forbid(unsafe_code))))]

use dad_decode::Identity;
use dad_venue::{
    Address, Image, Info, Inverse, Kind, PinsOutput, ProgramBuild, SignerBound, VenueId,
};
use dad_venue_token_swap::decode::{identity, SwapDecoder};
use dad_venue_token_swap::{watch, Deploy};

pub use dad_venue_token_swap::{Reserves, SwapPool};

/// The deploy's address. The program is on loader v2: no upgrade, no
/// deploy slot.
pub const PROGRAM: Address =
    Address::from_str_const("DjVE6JNiYqPL2QXyCUUh8rNjHrbz9hXHNYt99MQ59qw1");

/// The module's one value: what a registry is handed.
pub static MODULE: Deploy = Deploy {
    info: &INFO,
    // The most a swap burns in the conformance bench (16,975), plus at
    // least 20%.
    compute_units: 21_000,
    // No pool of the deploy charges the owner's fee: none was measured.
    owner_fee_units: 45_000,
    stable: None,
    fees: None,
};

static INFO: Info = Info {
    id: VenueId(160),
    name: "OrcaV1",
    label: "Orca V1",
    aliases: &[],
    program: PROGRAM,
    image: Image::Account(310_464),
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
        "4f316b5d1eb435105dc8166e77e9dc44569e9a30ed0d8ec8636f6a14e74b2739",
        0,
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
