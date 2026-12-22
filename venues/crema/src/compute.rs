//! **What a swap burns**: the compute a leg declares, a sum of parts each
//! measured at its worst on the program in the conformance bench
//! (`conformance/tests/crema.rs`), with a fifth on top.

/// The most a transaction has: what a leg built without its quote's turns
/// declares.
const UNITS_MOST: u32 = 1_400_000;

/// A swap of one turn, its two transfers included.
const BASE: u32 = 125_000;
/// Each turn more: a tick crossed and its log.
const PER_TURN: u32 = 16_000;

/// **The compute of a swap of `turns` turns**, where the request says.
pub fn units(turns: Option<u16>) -> u32 {
    let Some(turns) = turns else {
        return UNITS_MOST;
    };
    BASE.saturating_add(PER_TURN * u32::from(turns).saturating_sub(1))
        .min(UNITS_MOST)
}
