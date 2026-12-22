//! **What a redemption is paid**: the share of the treasury that the tokens
//! burnt are of their supply. The program takes it through a logarithm and
//! an exponential ([`crate::fixed`]), so it is that share within their
//! error, not a division rounded once.

use dad_num::rate::at_ratio;

use crate::fixed::{div, exp, ln, ONE};

/// The program writes an amount of `d` decimals with eighteen: from twelve
/// it has no room.
pub const MOST_DECIMALS: u8 = 12;

/// How far over the share the program's error goes, of the treasury and
/// of [`ONE`]: the most in 300,000 redemptions was 3.2.
const ERROR: u128 = 4;

/// The rate of a redemption.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rate {
    /// What the treasury holds.
    pub held: u64,
    /// The tokens there are.
    pub supply: u64,
    /// The decimals of both, up to [`MOST_DECIMALS`].
    pub decimals: [u8; 2],
}

/// `amount` of a token of `decimals`, in the program's fixed point.
fn wide(amount: u64, decimals: u8) -> Option<i128> {
    let unit = 10u128.checked_pow(18u32.checked_sub(u32::from(decimals))?)?;
    i128::try_from(u128::from(amount).checked_mul(unit)?).ok()
}

impl Rate {
    /// **The treasury's tokens paid for `amount` burnt**; `None` where the
    /// program's arithmetic fails, and where it pays nothing.
    pub fn paid(&self, amount: u64) -> Option<u64> {
        if self.held == 0 || amount > self.supply {
            return None;
        }
        let held = wide(self.held, self.decimals[0])?;
        let supply = wide(self.supply, self.decimals[1])?;
        let left = wide(self.supply - amount, self.decimals[1])?;
        let paid = if left == 0 {
            held
        } else {
            let after = exp(ln(held)?.checked_add(ln(div(left, supply)?)?)?)?;
            (after - held).abs()
        };
        let unit = 10u128.pow(u32::from(self.decimals[0]));
        let paid = paid.unsigned_abs().checked_mul(unit)? / ONE;
        u64::try_from(paid).ok().filter(|paid| *paid != 0)
    }

    /// **What `amount` is worth at the rate**: of the token redeemed, what
    /// it pays, rounded up; of the treasury's (`exact_in` false), what it
    /// costs, rounded down.
    pub fn at_spot(&self, amount: u64, exact_in: bool) -> Option<u64> {
        let (held, supply) = (u128::from(self.held), u128::from(self.supply));
        if held == 0 || supply == 0 {
            return None;
        }
        let amount = u128::from(amount);
        if exact_in {
            at_ratio(amount, held, supply, 1, true)
        } else {
            at_ratio(amount, supply, held, 1, false)
        }
    }

    /// The most a redemption can be paid over [`Rate::at_spot`]: the
    /// program's error, nothing for a treasury under 2.5e17 atoms.
    pub fn beats_spot_by(&self) -> u64 {
        (u128::from(self.held) * ERROR / ONE) as u64
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The amounts the program paid when it ran them, on treasuries and
    /// supplies of every size.
    #[test]
    fn a_redemption_is_paid_what_the_program_paid() {
        for (held, supply, amount, paid) in [
            (
                222_311_866_190_160,
                14_690_478_146_914_008,
                6_724_989_411_372_143,
                Some(101_769_658_631_925),
            ),
            (
                527_423_906_489_655,
                39_417_321_593_717_771,
                39_417_321_593_717_771,
                Some(527_423_906_489_655),
            ),
            (
                527_423_906_489_655,
                39_417_321_593_717_771,
                30_450_582_508_397_142,
                Some(407_444_355_225_395),
            ),
            (19, 2_250_948_553_938_807_026, 108_654, None),
            (2_961_204, 50_562_512_888, 98_472, Some(5)),
            (1, 47_587_228, 47_587_228, Some(1)),
            (
                3_745_061_055_132_120,
                13_807_460_290_490_403,
                539_198,
                Some(146_249),
            ),
            (2_696, 3_290_324, 538_403, Some(441)),
            (
                14_871_551_012_136_239,
                4_158_217_347_857_559,
                2_773_076_879_991_678,
                Some(9_917_700_502_745_468),
            ),
            (
                63_921_588_884,
                511_728_347_135_371_952,
                511_590_950_934_550_568,
                Some(63_904_426_294),
            ),
        ] {
            let rate = Rate {
                held,
                supply,
                decimals: [8, 6],
            };
            assert_eq!(rate.paid(amount), paid, "{amount} of {supply} for {held}");
        }
    }

    /// Nothing to pay from, nothing to burn, more than there is, decimals
    /// the program has no room for: no price, and no panic.
    #[test]
    fn what_the_program_cannot_price_has_no_price() {
        let rate = |held, supply, decimals| Rate {
            held,
            supply,
            decimals,
        };
        assert_eq!(rate(0, 5, [8, 6]).paid(1), None);
        assert_eq!(rate(5, 0, [8, 6]).paid(1), None);
        assert_eq!(rate(5, 5, [8, 6]).paid(6), None);
        assert_eq!(rate(0, 5, [8, 6]).at_spot(1, true), None);
        for amount in (0..64).map(|bits| u64::MAX >> bits) {
            for decimals in [[0, 0], [MOST_DECIMALS; 2], [0, 12], [12, 0]] {
                for held in [1, 1 << 40, u64::MAX] {
                    rate(held, u64::MAX, decimals).paid(amount);
                }
            }
        }
    }

    /// No redemption is paid over its share by more than the bound, which
    /// one comes near on a treasury far over any there is.
    #[test]
    fn a_redemption_is_paid_its_share_within_the_error() {
        let mut most = 0;
        let mut seed = 7u64;
        let mut draw = || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        };
        for _ in 0..40_000 {
            let rate = Rate {
                held: (draw() | 1 << 63) >> (draw() % 40),
                supply: (draw() | 1) >> (draw() % 40) | 1,
                decimals: [8, 6],
            };
            let amount = (draw() % rate.supply + 1).min(rate.supply) >> (draw() % 20);
            let Some(paid) = rate.paid(amount) else {
                continue;
            };
            let over = paid.saturating_sub(rate.at_spot(amount, true).unwrap());
            assert!(over <= rate.beats_spot_by(), "{rate:?} {amount}: {over}");
            most = most.max(over * 10 / rate.beats_spot_by().max(1));
        }
        assert!(most >= 7, "the bound is loose: {most} tenths of it");
    }
}
