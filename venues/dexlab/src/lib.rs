//! DexLab as a protocol module: the constant-product pools of its deploy of
//! the SPL token-swap program that takes Token-2022 mints
//! (`DSwpgjMvXhtGn6BsbqmacdBZyfLj6jSWf3HJpdJtmg6N`), the source FluxBeam's
//! deploy is of.
//!
//! The account, the arithmetic, the instruction, the leg and the decoder
//! are [`dad_venue_fluxbeam`]'s, whose page says what the program supports
//! and what the module does not price; this crate is the deploy's
//! declaration.

#![forbid(unsafe_code)]
#![doc(test(attr(forbid(unsafe_code))))]

use dad_decode::Identity;
use dad_venue::{
    Address, Image, Info, Inverse, Kind, PinsOutput, ProgramBuild, SignerBound, VenueId,
};
use dad_venue_fluxbeam::decode::{identity, SwapDecoder};
use dad_venue_fluxbeam::{watch, Deploy};

pub use dad_venue_fluxbeam::{FluxBeamPool as DexLabPool, Priced, Reserves};

/// The deploy's address.
pub const PROGRAM: Address =
    Address::from_str_const("DSwpgjMvXhtGn6BsbqmacdBZyfLj6jSWf3HJpdJtmg6N");

/// The module's one value: what a registry is handed.
pub static MODULE: Deploy = Deploy {
    info: &INFO,
    compute_units: 100_000,
    large_owner_fee_compute_units: 140_000,
};

static INFO: Info = Info {
    id: VenueId(167),
    name: "DexLab",
    label: "DexLab",
    aliases: &[],
    program: PROGRAM,
    image: Image::Upgradeable(414_381),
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
        "f120d7e3525ff8734d00dc4c93c176edf728b30c996db673ced5bc2d98f44a8d",
        243_977_673,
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
