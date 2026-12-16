//! **What a leg declares its swap burns**: a sum of parts, each the most it
//! was measured to burn on the program, with a margin. The bench holds each
//! (`conformance/tests/dlmm_pro.rs`).

/// The most a transaction has: what a leg built without its quote's ticks
/// declares.
const UNITS_MOST: u32 = 1_400_000;

/// The instruction with one array named and one tick come to.
const BASE: u32 = 43_000;
/// Each array named after the first.
const NAMED: u32 = 1_000;
/// Each tick come to after the first.
const TICK: u32 = 5_400;
/// Each tick come to whose limit orders the swap fills, on top.
const ORDERS: u32 = 2_200;
/// A side under Token-2022, and each extension of its mint.
const TOKEN_2022: u32 = 4_200;
const MINT_EXTENSION: u32 = 600;
/// What a mint with a transfer fee adds.
const TRANSFER_FEE: u32 = 1_600;
/// The memo written before a token account that requires one is paid.
const MEMO: u32 = 7_000;

/// What a mint costs its side of the swap.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct MintAt {
    pub(crate) extensions: u32,
    pub(crate) transfer_fee: bool,
}

/// What a leg knows of its swap.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Burn {
    /// The arrays named.
    pub(crate) arrays: u32,
    /// The ticks the quote came to, where the request says.
    pub(crate) ticks: Option<u16>,
    /// Those of them whose orders sell the swap's way.
    pub(crate) orders: u32,
    /// Each side under Token-2022.
    pub(crate) mints: [Option<MintAt>; 2],
    /// The account paid into may require a memo.
    pub(crate) memo: bool,
}

/// What the swap is declared at.
pub(crate) fn units(burn: &Burn) -> u32 {
    let Some(ticks) = burn.ticks else {
        return UNITS_MOST;
    };
    let mut units = BASE
        + NAMED * burn.arrays.saturating_sub(1)
        + TICK * u32::from(ticks).saturating_sub(1)
        + ORDERS * burn.orders;
    for mint in burn.mints.iter().flatten() {
        units += TOKEN_2022 + MINT_EXTENSION * mint.extensions;
        if mint.transfer_fee {
            units += TRANSFER_FEE;
        }
    }
    if burn.memo {
        units += MEMO;
    }
    units
}
