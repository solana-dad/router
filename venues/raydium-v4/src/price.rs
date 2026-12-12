//! **What a swap on a pool pays**: the program's arithmetic, on numbers.
//!
//! A pool is a constant product of its two reserves. The fee is the
//! pool's own fraction of the input, rounded up, so that a fee under one
//! atom is one atom:
//!
//! - with the input pinned, `fee = ⌈in · n / d⌉`, and the pool pays
//!   `⌊(in − fee) · R_out / (R_in + in − fee)⌋`;
//! - with the output pinned, the pool is owed `⌈R_in · out / (R_out −
//!   out)⌉` before the fee, and takes `⌈that · d / (d − n)⌉`: both
//!   divisions rounded against the trader.
//!
//! Before a swap moves it the pool's price is `R_out / R_in`, and the fee
//! leaves `(d − n) / d` of an input: [`at_spot`] is an amount at that rate,
//! with none of a swap's own roundings.
//!
//! Nothing here reads an account.

use dad_num::rate::at_ratio;

/// What a swap pays or takes, and the fee it is charged.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Priced {
    /// With the input pinned, what the pool sends; with the output
    /// pinned, what it takes, the fee in it.
    pub amount: u64,
    /// The fee, in atoms of the input.
    pub fee: u64,
}

/// **A swap fee, as the fraction the pool states**: `numerator` over
/// `denominator`, of the input.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Fee {
    pub numerator: u64,
    pub denominator: u64,
}

impl Fee {
    /// `true` for a fee the program can charge and still price a swap:
    /// less than the whole of it, over a denominator that is not zero.
    pub const fn charges_less_than_all(&self) -> bool {
        self.denominator != 0 && self.numerator < self.denominator
    }

    /// The fee in basis points, rounded up: a fee under a basis point is
    /// one. `None` for a fraction over nothing.
    pub fn bps(&self) -> Option<u64> {
        if self.denominator == 0 {
            return None;
        }
        let bps = (u128::from(self.numerator) * 10_000).div_ceil(u128::from(self.denominator));
        u64::try_from(bps).ok()
    }
}

/// **`amount_in` in**: what the pool sends for it, and the fee. `None`
/// for a fee that is not less than the whole swap.
pub fn exact_in(amount_in: u64, reserve_in: u64, reserve_out: u64, fee: Fee) -> Option<Priced> {
    if !fee.charges_less_than_all() {
        return None;
    }
    let amount = u128::from(amount_in);
    let charged = (amount * u128::from(fee.numerator)).div_ceil(u128::from(fee.denominator));
    let net = amount.checked_sub(charged)?;
    let after = u128::from(reserve_in) + net;
    let out = (net * u128::from(reserve_out)).checked_div(after)?;
    Some(Priced {
        // Under the reserve it is paid out of.
        amount: u64::try_from(out).ok()?,
        fee: u64::try_from(charged).ok()?,
    })
}

/// **`amount_out` out**: what the pool takes for it, the fee in it, and
/// the fee. `None` where the pool does not hold more than the amount,
/// where the input is past a balance, and for a fee that is not less than
/// the whole swap.
pub fn exact_out(amount_out: u64, reserve_in: u64, reserve_out: u64, fee: Fee) -> Option<Priced> {
    if !fee.charges_less_than_all() {
        return None;
    }
    let left = reserve_out
        .checked_sub(amount_out)
        .filter(|left| *left > 0)?;
    let before = (u128::from(reserve_in) * u128::from(amount_out)).div_ceil(u128::from(left));
    let kept = u128::from(fee.denominator - fee.numerator);
    let with_fee = before
        .checked_mul(u128::from(fee.denominator))?
        .div_ceil(kept);
    Some(Priced {
        amount: u64::try_from(with_fee).ok()?,
        fee: u64::try_from(with_fee - before).ok()?,
    })
}

/// **`amount` at the pool's price before a swap moves it**, the fee
/// taken: the rate is `R_out · (d − n) / (R_in · d)`, what [`exact_in`]
/// pays for an atom as its amount goes to nothing.
///
/// - `exact_in`: what `amount` of the input is worth, `⌈amount · rate⌉`;
/// - otherwise: what `amount` of the output costs, `⌊amount / rate⌋`.
///
/// One division of the whole products, rounded once, [`u64::MAX`] past a
/// u64. The fee is the fraction itself: the atom [`exact_in`] rounds it up
/// by is a swap's, not the price's. `None` for a fee that is not less than
/// the whole swap, and for a reserve of zero on either side: no rate.
pub fn at_spot(
    amount: u64,
    reserve_in: u64,
    reserve_out: u64,
    fee: Fee,
    exact_in: bool,
) -> Option<u64> {
    if !fee.charges_less_than_all() || reserve_in == 0 || reserve_out == 0 {
        return None;
    }
    let amount = u128::from(amount);
    let (kept, whole) = (
        u128::from(fee.denominator - fee.numerator),
        u128::from(fee.denominator),
    );
    let (reserve_in, reserve_out) = (u128::from(reserve_in), u128::from(reserve_out));
    if exact_in {
        at_ratio(amount * kept, reserve_out, reserve_in, whole, true)
    } else {
        at_ratio(amount * whole, reserve_in, reserve_out, kept, false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DEFAULT: Fee = Fee {
        numerator: 25,
        denominator: 10_000,
    };

    const fn fee(numerator: u64, denominator: u64) -> Fee {
        Fee {
            numerator,
            denominator,
        }
    }

    #[test]
    fn the_fee_is_the_fraction_of_the_input_rounded_up() {
        let (reserve, amount) = (10u64.pow(15), 1_000_000_000u64);
        for (numerator, denominator, charged) in [
            (25, 10_000, 2_500_000),
            (1, 400, 2_500_000),
            (1, 4_000, 250_000),
            (25, 100_000, 250_000),
            (7, 3_333, 2_100_211),
            (0, 1, 0),
        ] {
            assert_eq!(
                exact_in(amount, reserve, reserve, fee(numerator, denominator)).map(|p| p.fee),
                Some(charged),
                "{numerator}/{denominator}"
            );
        }
        // A fee under one atom is one atom.
        for (amount, charged) in [(1, 1), (10, 1), (199, 1), (400, 1), (401, 2), (800, 2)] {
            assert_eq!(
                exact_in(amount, reserve, reserve, DEFAULT).map(|p| p.fee),
                Some(charged),
                "{amount}"
            );
        }
    }

    #[test]
    fn an_exact_input_is_paid_the_product_rounded_down() {
        // 1,000 in on reserves of 1,000 and 2,000, no fee: 1,000 · 2,000 /
        // 2,000.
        assert_eq!(
            exact_in(1_000, 1_000, 2_000, fee(0, 1)),
            Some(Priced {
                amount: 1_000,
                fee: 0
            })
        );
        // 100 in at 25/10,000: 1 of fee, 99 · 2,000 / 1,099 = 180.16.
        assert_eq!(
            exact_in(100, 1_000, 2_000, DEFAULT),
            Some(Priced {
                amount: 180,
                fee: 1
            })
        );
        // The other way: 99 · 1,000 / 2,099 = 47.16.
        assert_eq!(
            exact_in(100, 2_000, 1_000, DEFAULT),
            Some(Priced { amount: 47, fee: 1 })
        );
        // One atom is all fee, and pays nothing.
        assert_eq!(
            exact_in(1, 1_000, 2_000, DEFAULT),
            Some(Priced { amount: 0, fee: 1 })
        );
        assert_eq!(
            exact_in(0, 1_000, 2_000, DEFAULT),
            Some(Priced { amount: 0, fee: 0 })
        );
        // The largest input there is, on the largest reserves: under what
        // the pool holds.
        assert_eq!(
            exact_in(u64::MAX, u64::MAX, u64::MAX, fee(0, 1)).map(|p| p.amount),
            Some(u64::MAX / 2)
        );
        // No reserve to take from and nothing in: no number.
        assert_eq!(exact_in(0, 0, 2_000, fee(0, 1)), None);
        assert_eq!(
            exact_in(5, 0, 2_000, fee(0, 1)).map(|p| p.amount),
            Some(2_000)
        );
        assert_eq!(exact_in(5, 1_000, 0, fee(0, 1)).map(|p| p.amount), Some(0));
    }

    #[test]
    fn an_exact_output_rounds_both_divisions_up() {
        // 180 out of 2,000 for 1,000: 1,000 · 180 / 1,820 = 98.9, 99
        // before the fee; 99 · 10,000 / 9,975 = 99.2, 100 with it.
        assert_eq!(
            exact_out(180, 1_000, 2_000, DEFAULT),
            Some(Priced {
                amount: 100,
                fee: 1
            })
        );
        // Exact both times: 1,000 out of 2,000 for 1,000, a fee of a half.
        assert_eq!(
            exact_out(1_000, 1_000, 2_000, fee(1, 2)),
            Some(Priced {
                amount: 2_000,
                fee: 1_000
            })
        );
        assert_eq!(
            exact_out(1_000, 1_000, 2_000, fee(0, 1)),
            Some(Priced {
                amount: 1_000,
                fee: 0
            })
        );
        // On reserves of 145,054,289,195,308 and 14,799,704,121,587, the
        // least input whose exact-in pays the output: an atom less pays
        // an atom less.
        let (reserve_in, reserve_out) = (145_054_289_195_308u64, 14_799_704_121_587u64);
        for (want, input, charged) in [
            (1_000_000u64, 9_825_728u64, 24_565u64),
            (5_000_000_000, 49_145_232_168, 122_863_081),
            (1_000_000_000_000, 10_537_750_121_199, 26_344_375_303),
        ] {
            assert_eq!(
                exact_out(want, reserve_in, reserve_out, DEFAULT),
                Some(Priced {
                    amount: input,
                    fee: charged
                })
            );
            let pays = |input: u64| {
                exact_in(input, reserve_in, reserve_out, DEFAULT)
                    .unwrap()
                    .amount
            };
            assert_eq!((pays(input), pays(input - 1)), (want, want - 1));
        }
        // All the pool holds, and more, has no price; all but an atom
        // has.
        assert_eq!(exact_out(2_000, 1_000, 2_000, DEFAULT), None);
        assert_eq!(exact_out(2_001, 1_000, 2_000, DEFAULT), None);
        assert_eq!(
            exact_out(1_999, 1_000, 2_000, fee(0, 1)).map(|p| p.amount),
            Some(1_999_000)
        );
        // An input past a balance has none.
        assert_eq!(exact_out(u64::MAX - 1, u64::MAX, u64::MAX, DEFAULT), None);
        assert_eq!(
            exact_out(u64::MAX / 2, u64::MAX, u64::MAX, fee(0, 1)).map(|p| p.amount),
            Some(u64::MAX - 1)
        );
        assert_eq!(
            exact_out(0, 1_000, 2_000, DEFAULT),
            Some(Priced { amount: 0, fee: 0 })
        );
    }

    #[test]
    fn a_fee_of_the_whole_swap_or_over_nothing_has_no_price() {
        for bad in [
            fee(1, 1),
            fee(2, 1),
            fee(1, 0),
            fee(0, 0),
            fee(u64::MAX, 10_000),
        ] {
            assert!(!bad.charges_less_than_all());
            assert_eq!(exact_in(1_000, 1_000, 2_000, bad), None, "{bad:?}");
            assert_eq!(exact_out(100, 1_000, 2_000, bad), None, "{bad:?}");
        }
        for good in [fee(0, 1), fee(9_999, 10_000), DEFAULT] {
            assert!(good.charges_less_than_all());
        }
        // All but a ten-thousandth: 10,000 in leave one atom to price.
        assert_eq!(
            exact_in(10_000, 1_000, 2_000, fee(9_999, 10_000)),
            Some(Priced {
                amount: 1,
                fee: 9_999
            })
        );
        assert_eq!(
            exact_out(1, 1_000, 2_000, fee(9_999, 10_000)),
            Some(Priced {
                amount: 10_000,
                fee: 9_999
            })
        );
    }

    /// **An amount at the price before the swap**: the two reserves and
    /// the fee's fraction, whole, rounded once and toward the trader.
    #[test]
    fn the_spot_rate_is_the_two_reserves_and_the_fee() {
        // 1,000 against 2,000 at 25/10,000: an atom in is worth 1.995.
        assert_eq!(at_spot(400, 1_000, 2_000, DEFAULT, true), Some(798));
        assert_eq!(at_spot(100, 1_000, 2_000, DEFAULT, true), Some(200));
        assert_eq!(at_spot(1, 1_000, 2_000, DEFAULT, true), Some(2));
        // And an atom out costs 0.5012…: rounded down.
        assert_eq!(at_spot(798, 1_000, 2_000, DEFAULT, false), Some(400));
        assert_eq!(at_spot(797, 1_000, 2_000, DEFAULT, false), Some(399));
        assert_eq!(at_spot(1, 1_000, 2_000, DEFAULT, false), Some(0));
        // The quote of the same hundred is 180: the swap moved the price,
        // and its fee was rounded up to an atom.
        assert_eq!(
            exact_in(100, 1_000, 2_000, DEFAULT).map(|p| p.amount),
            Some(180)
        );
        // The other way the rate is the other reserve over this one.
        assert_eq!(at_spot(400, 2_000, 1_000, DEFAULT, true), Some(200));
        assert_eq!(at_spot(400, 2_000, 1_000, DEFAULT, false), Some(802));
        // No fee: the reserves alone. 7 against 3: 2.33 and 0.43 an atom.
        assert_eq!(at_spot(1, 3, 7, fee(0, 1), true), Some(3));
        assert_eq!(at_spot(3, 3, 7, fee(0, 1), true), Some(7));
        assert_eq!(at_spot(7, 3, 7, fee(0, 1), false), Some(3));
        assert_eq!(at_spot(6, 3, 7, fee(0, 1), false), Some(2));
        // The highest fee a pool can charge and still swap: all but one
        // part of its denominator, also the largest denominator there is.
        assert_eq!(
            at_spot(10_000, 1_000, 2_000, fee(9_999, 10_000), true),
            Some(2)
        );
        assert_eq!(
            at_spot(1, 1_000, 2_000, fee(9_999, 10_000), false),
            Some(5_000)
        );
        let most = fee(u64::MAX - 1, u64::MAX);
        assert_eq!(at_spot(u64::MAX, 1_000, 1_000, most, true), Some(1));
        assert_eq!(at_spot(1, 1_000, 1_000, most, false), Some(u64::MAX));
        // A rate under 2⁻⁶⁴, and far under: an atom whatever the amount,
        // and a cost past a u64.
        assert_eq!(at_spot(u64::MAX, u64::MAX, 1, DEFAULT, true), Some(1));
        assert_eq!(at_spot(1, u64::MAX, 1, most, true), Some(1));
        assert_eq!(at_spot(1, u64::MAX, 1, most, false), Some(u64::MAX));
        // The highest rate two balances have, one atom under 2⁶⁴: an atom
        // is worth all of the other side, two are past a u64, and all of
        // it costs an atom.
        assert_eq!(at_spot(1, 1, u64::MAX, fee(0, 1), true), Some(u64::MAX));
        assert_eq!(at_spot(2, 1, u64::MAX, fee(0, 1), true), Some(u64::MAX));
        assert_eq!(at_spot(u64::MAX, 1, u64::MAX, fee(0, 1), false), Some(1));
        assert_eq!(
            at_spot(u64::MAX - 1, 1, u64::MAX, fee(0, 1), false),
            Some(0)
        );
        // The largest amount at the rate of one, and under a fee.
        assert_eq!(
            at_spot(u64::MAX, u64::MAX, u64::MAX, fee(0, 1), true),
            Some(u64::MAX)
        );
        assert_eq!(
            at_spot(u64::MAX, u64::MAX, u64::MAX, fee(1, 2), true),
            Some(u64::MAX / 2 + 1)
        );
        assert_eq!(
            at_spot(u64::MAX, u64::MAX, u64::MAX, fee(1, 2), false),
            Some(u64::MAX)
        );
        // No rate: a side with nothing, a fee of the whole swap.
        for (reserve_in, reserve_out) in [(0, 2_000), (1_000, 0), (0, 0)] {
            for exact_in in [true, false] {
                assert_eq!(
                    at_spot(100, reserve_in, reserve_out, DEFAULT, exact_in),
                    None
                );
            }
        }
        for bad in [fee(1, 1), fee(2, 1), fee(1, 0), fee(0, 0)] {
            assert_eq!(at_spot(100, 1_000, 2_000, bad, true), None, "{bad:?}");
            assert_eq!(at_spot(100, 1_000, 2_000, bad, false), None, "{bad:?}");
        }
    }

    /// A deterministic generator: xorshift64, no dependency.
    struct Xorshift(u64);

    impl Xorshift {
        fn next(&mut self) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0
        }

        /// A number of up to 64 bits, of any size under that.
        fn sized(&mut self) -> u64 {
            self.next() >> (self.next() % 64)
        }
    }

    /// **No swap beats the spot rate, and a small one meets it**, on
    /// reserves, fees and amounts of every size. A swap of `a` falls short
    /// of what `a` is worth by its share of the reserve it pays into
    /// (`a / R_in` of the answer), by what the atom its fee is rounded up
    /// by is worth (`R_out / R_in`), and by the atom its output is rounded
    /// down by: no more. A pinned swap takes no less than its output
    /// costs.
    #[test]
    fn no_swap_beats_the_spot_rate_and_a_small_one_meets_it() {
        let mut rng = Xorshift(0x5907_0000_0000_0001);
        let (mut paid, mut met, mut pinned) = (0u32, 0u32, 0u32);
        for _ in 0..200_000 {
            let (reserve_in, reserve_out) = (rng.sized().max(1), rng.sized().max(1));
            let denominator = rng.sized().max(2);
            let pool_fee = fee(rng.next() % denominator, denominator);
            let amount = rng.sized().max(1);
            let worth = at_spot(amount, reserve_in, reserve_out, pool_fee, true).unwrap();
            assert!(worth >= 1);
            if let Some(swap) = exact_in(amount, reserve_in, reserve_out, pool_fee) {
                assert!(
                    swap.amount <= worth,
                    "{amount} on {reserve_in}/{reserve_out} at {pool_fee:?}: {} over {worth}",
                    swap.amount
                );
                paid += 1;
                if worth != u64::MAX {
                    let share =
                        (u128::from(worth) * u128::from(amount)).div_ceil(u128::from(reserve_in));
                    let atom = u128::from(reserve_out.div_ceil(reserve_in));
                    assert!(
                        u128::from(worth - swap.amount) <= share + atom + 1,
                        "{amount} on {reserve_in}/{reserve_out} at {pool_fee:?}: {} under {worth}",
                        swap.amount
                    );
                    // Small against the pool: a millionth of the answer,
                    // and the atoms.
                    if u128::from(amount) * 1_000_000 <= u128::from(reserve_in) {
                        assert!(share <= u128::from(worth).div_ceil(1_000_000));
                        met += 1;
                    }
                }
            }
            let cost = at_spot(amount, reserve_in, reserve_out, pool_fee, false).unwrap();
            if let Some(swap) = exact_out(amount, reserve_in, reserve_out, pool_fee) {
                assert!(
                    swap.amount >= cost,
                    "{amount} out of {reserve_in}/{reserve_out} at {pool_fee:?}: {} under {cost}",
                    swap.amount
                );
                pinned += 1;
            }
        }
        assert!(
            paid > 100_000 && met > 5_000 && pinned > 20_000,
            "paid {paid}, met {met}, pinned {pinned}"
        );
    }

    #[test]
    fn a_fee_in_basis_points_is_rounded_up() {
        assert_eq!(DEFAULT.bps(), Some(25));
        assert_eq!(fee(1, 400).bps(), Some(25));
        assert_eq!(fee(1, 4_000).bps(), Some(3));
        assert_eq!(fee(1, 10_001).bps(), Some(1));
        assert_eq!(fee(0, 7).bps(), Some(0));
        assert_eq!(fee(1, 1).bps(), Some(10_000));
        assert_eq!(fee(3, 0).bps(), None);
        assert_eq!(fee(u64::MAX, 1).bps(), None);
    }
}
