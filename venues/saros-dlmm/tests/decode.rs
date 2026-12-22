//! **What the decoder names of Saros DLMM's calls**: that the decoder is
//! the module's venue. Its reading of a swap's two moves is proved on the
//! conformance bench's swaps.

use dad_decode::{Decode, Kind, Needs};
use dad_venue::Venue;
use dad_venue_saros_dlmm::decode::DECODER;
use dad_venue_saros_dlmm::MODULE;

/// **The decoder is the module's venue**: its names and program are the
/// module's `Info`'s; no account of the program's trades for every pair.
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
