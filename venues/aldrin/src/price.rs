//! What a swap on a pool pays. The program computes it as SPL Token Swap
//! does: the product of the reserves, and two fees on the input that are
//! rounded apart.

pub use dad_venue_fluxbeam::price::{at_spot, left, small_trade_bound, swap, Swapped};
