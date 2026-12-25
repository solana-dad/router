//! Guacswap as a protocol module: the constant-product pools of
//! `Gswppe6ERWKpUTXvRPfXdzHhiCyJvLadVvXGfdpBqcE1`, a deploy of Bonkswap's source.
//!
//! The account, the arithmetic, the instruction, the leg and the decoder
//! are [`dad_venue_bonkswap`]'s, whose page says what the program supports
//! and how a minimum is held; this crate is the deploy's declaration. Its
//! pools charge a referrer's share, which the trader, its own referrer,
//! is paid back.

#![forbid(unsafe_code)]
#![doc(test(attr(forbid(unsafe_code))))]

use dad_decode::Identity;
use dad_venue::{
    Address, Image, Info, Inverse, Kind, PinsOutput, ProgramBuild, SignerBound, VenueId,
};
use dad_venue_bonkswap::decode::{identity, SwapDecoder};
use dad_venue_bonkswap::{watch, Deploy};

pub use dad_venue_bonkswap::BonkswapPool as GuacswapPool;

/// The deploy's address.
pub const PROGRAM: Address =
    Address::from_str_const("Gswppe6ERWKpUTXvRPfXdzHhiCyJvLadVvXGfdpBqcE1");

/// The seed of the program's state account.
pub const STATE_SEED: &[u8] = b"guacswapstatev1";

/// The module's one value: what a registry is handed.
///
/// A swap burnt 62,321 to 64,665 units besides the tries of its token
/// accounts, on every pool of the program, three wallets and three sizes
/// each way.
pub static MODULE: Deploy = Deploy {
    info: &INFO,
    state: Address::from_str_const("EzV4QKycvp4EDuAoTGjyY9HUS9Zn15vcmHkHJdNKHCnY"),
    authority: Address::from_str_const("FRwL3qJHuT5iYTNopCyhU1tyDn1HwtHbSa1ieYF6q2m9"),
    compute_units: 65_000,
};

static INFO: Info = Info {
    id: VenueId(171),
    name: "Guacswap",
    label: "Guacswap",
    aliases: &[],
    program: PROGRAM,
    image: Image::Upgradeable(1_613_437),
    also_loads: &[],
    kind: Kind::Curve,
    inverse: Inverse::Numeric,
    pins_output: PinsOutput {
        buy: false,
        sell: false,
    },
    // Measured by running the program (conformance point 4), not read off
    // an instruction's accounts.
    signer_bound_output: SignerBound::BOTH,
    watch: &watch(PROGRAM),
    proved: &[ProgramBuild::new(
        PROGRAM,
        "c515824c668741e8f19badde382a06fc5c331119795d9ece02af8d925a2b25ac",
        263_699_928,
    )],
    words: dad_venue::Words::OF_ITS_KIND,
};

/// The trade decoder: a swap read from the two transfers under its call.
pub static DECODER: SwapDecoder = SwapDecoder {
    identity: &IDENTITY,
};

static IDENTITY: Identity = identity(&INFO, &[PROGRAM]);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_state_is_the_address_of_its_seed() {
        let state = dad_venue_bonkswap::program::state(STATE_SEED, &PROGRAM);
        assert_eq!(state, Some(MODULE.state));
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
