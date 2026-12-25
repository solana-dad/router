//! Saros's constant-product pools as a protocol module: the pools of
//! `SSwapUtytfBdBn1b9NUGG6foMVPtcWgpRU32HToDUZr`, a deploy of SPL Token
//! Swap's source.
//!
//! The account, the arithmetic, the instruction, the leg and the decoder
//! are [`dad_venue_token_swap`]'s; this crate is the deploy's declaration.
//! Its build charges every pool two fees of 2/10,000 of the input, each
//! rounded down and at least one atom, whatever the pool's account says.

#![forbid(unsafe_code)]
#![doc(test(attr(forbid(unsafe_code))))]

use dad_decode::Identity;
use dad_venue::{
    Address, Image, Info, Inverse, Kind, PinsOutput, ProgramBuild, SignerBound, VenueId,
};
use dad_venue_token_swap::accounts::{Fees, Fraction};
use dad_venue_token_swap::decode::{identity, SwapDecoder};
use dad_venue_token_swap::{watch, Deploy};

pub use dad_venue_token_swap::{Reserves, SwapPool};

/// The deploy's address.
pub const PROGRAM: Address = Address::from_str_const("SSwapUtytfBdBn1b9NUGG6foMVPtcWgpRU32HToDUZr");

/// The module's one value: what a registry is handed.
pub static MODULE: Deploy = Deploy {
    info: &INFO,
    // A swap that pays no owner's fee burns about what Orca V1's do
    // (16,975 at most); one that pays it burns up to 39,396 in the
    // conformance bench, declared at 48,000 with at least a fifth to spare.
    compute_units: 21_000,
    owner_fee_units: 27_000,
    stable: None,
    // Measured on the build of slot 483,803,397: every pool pays two fees
    // of 2/10,000 of the input, each rounded down and at least one atom,
    // whatever its account says (most say an owner's fee of 30/10,000).
    fees: Some(Fees {
        trade: Fraction {
            numerator: 2,
            denominator: 10_000,
        },
        owner_trade: Fraction {
            numerator: 2,
            denominator: 10_000,
        },
        owner_withdraw: Fraction {
            numerator: 0,
            denominator: 0,
        },
        host: Fraction {
            numerator: 0,
            denominator: 0,
        },
    }),
};

static INFO: Info = Info {
    id: VenueId(172),
    name: "Saros",
    label: "Saros",
    aliases: &["saros-amm"],
    program: PROGRAM,
    image: Image::Upgradeable(172_805),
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
        "4ba34e8d6f5036c1b85b7df2338a38cb15c9315ce0a0a60e3d9b045ee7e286d5",
        483_803_397,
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
