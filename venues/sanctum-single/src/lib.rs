//! Sanctum Single as a protocol module: the stake pools of one validator each,
//! on Sanctum's own deploy of the SPL stake pool program.
//!
//! The accounts, the prices, the instructions and the pools are
//! [`dad_venue_stake_pool`]'s; this crate is the deploy's declaration.

#![forbid(unsafe_code)]
#![doc(test(attr(forbid(unsafe_code))))]

use dad_venue::{Address, Info, Inverse, Kind, VenueId};
use dad_venue_stake_pool::{
    build, watch, Deploy, ALSO_LOADS, IMAGE, PAYS_WHO, PINS_NONE, STAKE_BUILD,
};

pub use dad_venue_stake_pool::OpenPool;

/// The deploy's address.
pub const PROGRAM: Address = Address::from_str_const("SP12tWFxD9oJsVWNavTTBZvMbA6gkAmxtVgxdqvyvhY");

/// The module's one value: what a registry is handed.
pub static MODULE: Deploy = Deploy { info: &INFO };

static INFO: Info = Info {
    id: VenueId(145),
    name: "SanctumSingle",
    label: "Sanctum Single",
    aliases: &[],
    program: PROGRAM,
    image: IMAGE,
    also_loads: &ALSO_LOADS,
    kind: Kind::Curve,
    inverse: Inverse::Numeric,
    pins_output: PINS_NONE,
    signer_bound_output: PAYS_WHO,
    watch: &watch(PROGRAM),
    proved: &[build(PROGRAM, 469_964_062), STAKE_BUILD],
    words: dad_venue::Words::OF_ITS_KIND,
};
