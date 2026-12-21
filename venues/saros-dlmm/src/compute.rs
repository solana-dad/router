//! **What a swap burns**: the compute a leg declares, a sum of parts each
//! measured at its worst on the program in the conformance bench
//! (`conformance/tests/saros_dlmm.rs`), with a fifth on top.

/// The most a transaction has: what a leg built without its quote's bins
/// declares.
const UNITS_MOST: u32 = 1_400_000;

/// A swap that trades in one bin, its event and its two transfers: 38,861
/// measured at most.
const BASE: u32 = 47_000;
/// Each bin more, its event a call of the program into itself: 12,182 at
/// most, on a pair with a hook.
const PER_BIN: u32 = 14_700;
/// The call into the rewarder hook, with its two arrays: 10,447 more.
const HOOK: u32 = 13_000;
/// A side under Token-2022, its mint's extensions and fee: 3,403 more.
const TOKEN_2022: u32 = 5_000;

/// **The compute of a swap that comes to `bins` bins**, where the request
/// says, with or without a hook, with `sides_2022` sides under Token-2022.
pub fn units(bins: Option<u16>, hook: bool, sides_2022: u32) -> u32 {
    let Some(bins) = bins else {
        return UNITS_MOST;
    };
    BASE + PER_BIN * u32::from(bins).saturating_sub(1)
        + if hook { HOOK } else { 0 }
        + TOKEN_2022 * sides_2022
}
