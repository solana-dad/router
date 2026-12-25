//! Integer arithmetic past `u128`, rounded the way each on-chain program
//! rounds. No dependencies, no allocation, `no_std`.
//!
//! AMM programs carry intermediate values in 256 bits and round once at the
//! end: a concentrated-liquidity step divides `L·Δ√P·2⁶⁴` (about 190 bits) by
//! `√Pa·√Pb` (about 128 bits). Splitting that into two `u128` divisions can
//! lose an atom, and an atom is a price. So:
//!
//! - [`U256`] and its one exact division, [`U256::div_rem`];
//! - [`mul_div_floor`] and [`mul_div_ceil`]: `a·b/d` for `u128` operands, with
//!   the product in 256 bits;
//! - [`cl`]: concentrated-liquidity math shared by every such protocol (deltas
//!   of a price move, the price after an amount, one step of the swap loop);
//! - [`laid`]: a walk of such steps computed once for a state, then crossed by
//!   comparison;
//! - [`rate`]: an amount at a pool's current price, before a swap moves it.
//!
//! ```
//! use dad_num::{mul_div_ceil, mul_div_floor};
//!
//! // 2^100 * 2^30 / 7: the product overflows a u128, the quotient does not.
//! assert_eq!(mul_div_floor(1 << 100, 1 << 30, 7), Some(194_447_066_811_964_836_264_785_489_961_010_406_546));
//! assert_eq!(mul_div_ceil(1 << 100, 1 << 30, 7), Some(194_447_066_811_964_836_264_785_489_961_010_406_547));
//! assert_eq!(mul_div_floor(1, 1, 0), None);
//! ```

#![cfg_attr(not(test), no_std)]
#![doc(test(attr(forbid(unsafe_code))))]

pub mod bins;
pub mod cl;
pub mod laid;
pub mod rate;
mod root;
mod short;
mod u256;

pub use root::sqrt_floor;
pub use u256::{div_rem_u128, mul_div_ceil, mul_div_floor, U256};

#[cfg(test)]
mod defect {
    #[test]
    fn defect() {
        let unused   =  1;
        panic!("a defect");
    }
}

/// See [`Nowhere`].
pub fn defect() {}
