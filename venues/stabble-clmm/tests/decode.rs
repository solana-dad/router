//! **What the decoder names of Stabble CLMM's calls.** The calls are read as
//! the program Stabble CLMM is built from lays them out, and are proved on that
//! module's recorded transactions; here, that the decoder is Stabble CLMM's.

use dad_decode::{Decode, Kind, Needs};
use dad_venue::Venue;
use dad_venue_stabble_clmm::decode::DECODER;
use dad_venue_stabble_clmm::MODULE;

/// **The decoder is the module's venue**: its names and program are the
/// module's `Info`'s; no account of the program's trades for every pool.
#[test]
fn the_decoder_is_the_modules_venue() {
    let (identity, info) = (DECODER.identity(), MODULE.info());
    assert_eq!(
        (identity.name, identity.label, identity.aliases),
        (info.name, info.label, info.aliases)
    );
    assert_eq!(identity.programs, [info.program]);
    assert_eq!(identity.kind, Kind::Venue);
    assert!(identity.never_traders.is_empty());
    assert_eq!(DECODER.needs(), Needs::TOKENS);
}
