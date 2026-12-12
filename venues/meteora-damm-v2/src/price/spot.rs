//! **What an amount is worth before a swap moves the pool**: an amount at
//! the pool's price as it is, the fees taken, with none of a swap's own
//! roundings.
//!
//! - **One position between two prices.** At `√P` an atom of token a is
//!   worth `√P² / 2¹²⁸` of token b, and an atom of token b the inverse.
//!   The price is the pool's own: its one position has liquidity at it or
//!   the pool prices nothing. At the end of the range a swap would leave
//!   by, nothing trades that way.
//! - **A constant product on the tracked amounts.** An atom of the token
//!   that goes in is worth `out / in` of the other, on what the pool
//!   tracks of each: not on a price its account stores.
//!
//! The fee is the one a swap is charged at the clock, a numerator over
//! 10⁹, from the input or from the output as the pool's mode says: either
//! way `(10⁹ − fee) / 10⁹` of the amount is priced. The amounts here are
//! the ones the pool itself moves: what a mint withholds on a transfer is
//! no part of the rate, and is taken at the amount by the pool that asks
//! ([`crate::DammV2Pool`]).

use dad_num::rate::{a_for_b_at_sqrt_price, at_ratio, b_for_a_at_sqrt_price};

use super::{Curve, Swap, FEE_DENOMINATOR};

impl Swap {
    /// **`amount` at the pool's price before the swap moves it**: the rate
    /// is what [`Swap::exact_in`] pays for an atom as its amount goes to
    /// nothing. Both amounts are the pool's: what arrives, what it sends.
    ///
    /// With `exact_in`, what `amount` of the input is worth, `⌈amount ·
    /// rate⌉`; otherwise what `amount` of the output costs, `⌊amount /
    /// rate⌋`. One division of the whole products, the square of `√P` in
    /// 256 bits, [`u64::MAX`] past a u64.
    ///
    /// `None` where nothing trades that way at any amount: a swap of the
    /// least size is one the program cannot write down (what the pool
    /// tracks of the input is the most a balance can be, the bins of a
    /// dynamic fee cannot be counted to the price it leaves: a unit along
    /// its way on a position, on a constant product the price the program
    /// writes from what the pool tracks after it); the price is at the end
    /// of the range the swap would leave by; the pool tracks nothing of
    /// the output; the fee leaves nothing. A constant product that tracks
    /// nothing of the token that goes in pays all it tracks of the other
    /// for an atom: where the program runs that swap (token a in), an
    /// amount is worth more than any balance, and costs nothing; where it
    /// refuses it (token b in, which would leave nothing of token a),
    /// there is no rate.
    pub fn at_spot(&self, amount: u64, exact_in: bool) -> Option<u64> {
        let kept = FEE_DENOMINATOR
            .checked_sub(self.fee_numerator)
            .filter(|kept| *kept != 0)?;
        // The price the least swap leaves on a position: a unit of `√P`
        // along its way, which is where the bins of a dynamic fee are
        // counted to. A constant product is given none: the program writes
        // its price from what it tracks after the swap, and `applies`
        // counts the bins to that.
        let least = match self.tracked.curve {
            Curve::Concentrated { sqrt_price, .. } if self.a_to_b => {
                Some(sqrt_price.checked_sub(1)?)
            }
            Curve::Concentrated { sqrt_price, .. } => Some(sqrt_price.checked_add(1)?),
            Curve::Compounding { .. } => None,
        };
        // The least swap there is: an atom in, and nothing out yet.
        if !self.applies(1, 0, 0, least) {
            return None;
        }
        let (tracked_in, tracked_out) = if self.a_to_b {
            (self.tracked.a, self.tracked.b)
        } else {
            (self.tracked.b, self.tracked.a)
        };
        if tracked_out == 0 {
            return None;
        }
        // What multiplies the amount, over what divides it.
        let (n, d) = if exact_in {
            (kept, FEE_DENOMINATOR)
        } else {
            (FEE_DENOMINATOR, kept)
        };
        match self.tracked.curve {
            Curve::Concentrated {
                sqrt_price,
                min,
                max,
                ..
            } => {
                let room = if self.a_to_b {
                    sqrt_price > min
                } else {
                    sqrt_price < max
                };
                if !room {
                    return None;
                }
                // Token a is what is asked the worth of: the input of a
                // swap that gives it, the output of one that receives it.
                if self.a_to_b == exact_in {
                    b_for_a_at_sqrt_price(amount, sqrt_price, n, d, exact_in)
                } else {
                    a_for_b_at_sqrt_price(amount, sqrt_price, n, d, exact_in)
                }
            }
            Curve::Compounding { .. } if tracked_in == 0 => {
                // All the pool tracks of the output, for any atom.
                self.a_to_b.then_some(if exact_in { u64::MAX } else { 0 })
            }
            Curve::Compounding { .. } => {
                // Under 2¹²⁸: two u64.
                let amount = u128::from(amount) * u128::from(n);
                let (tracked_in, tracked_out) = (u128::from(tracked_in), u128::from(tracked_out));
                if exact_in {
                    at_ratio(amount, tracked_out, tracked_in, u128::from(d), true)
                } else {
                    at_ratio(amount, tracked_in, tracked_out, u128::from(d), false)
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use dad_num::{mul_div_ceil, U256};

    use super::super::{Priced, Tracked, Volatility};
    use super::*;

    const ONE_Q64: u128 = 1 << 64;
    /// The lowest and the highest price the program gives a pool's range.
    const MIN_SQRT_PRICE: u128 = 4_295_048_016;
    const MAX_SQRT_PRICE: u128 = 79_226_673_521_066_979_257_578_248_091;

    /// A swap on one position at `sqrt_price`, with a liquidity of
    /// `depth` atoms of each token at a price of one, a range as wide as
    /// the program allows, and what the pool tracks set to plenty.
    fn ranged(a_to_b: bool, sqrt_price: u128, depth: u64, fee_numerator: u64) -> Swap {
        Swap {
            a_to_b,
            fee_numerator,
            fee_on_input: true,
            tracked: Tracked {
                a: u64::MAX / 2,
                b: u64::MAX / 2,
                curve: Curve::Concentrated {
                    sqrt_price,
                    liquidity: u128::from(depth) << 64,
                    min: MIN_SQRT_PRICE,
                    max: MAX_SQRT_PRICE,
                },
            },
            protocol_fee_percent: 20,
            protocol_fee_accumulated: 0,
            compounding_fee_bps: 0,
            volatility: None,
            sqrt_price,
        }
    }

    /// A swap on a constant product that tracks `a` and `b`.
    fn product(a_to_b: bool, a: u64, b: u64, fee_numerator: u64) -> Swap {
        Swap {
            a_to_b,
            fee_numerator,
            fee_on_input: false,
            tracked: Tracked {
                a,
                b,
                curve: Curve::Compounding { a, b },
            },
            protocol_fee_percent: 20,
            protocol_fee_accumulated: 0,
            compounding_fee_bps: 5_000,
            volatility: None,
            // A price the account stores, and nothing prices on.
            sqrt_price: 7 * ONE_Q64,
        }
    }

    fn paid(swap: &Swap, amount: u64) -> Option<u64> {
        swap.exact_in(amount).map(|Priced { amount, .. }| amount)
    }

    /// **On one position an atom of token a is worth the square of `√P`
    /// in token b, and an atom of token b the inverse**, less the fee,
    /// from whichever side the pool takes it.
    #[test]
    fn the_rate_of_a_position_is_the_square_of_its_price() {
        let deep = 1_000_000_000_000_000;
        // At a price of one, 0.25 % of fee: 997,500 for a million, each
        // way, and a million for 997,500.
        for a_to_b in [true, false] {
            let swap = ranged(a_to_b, ONE_Q64, deep, 2_500_000);
            assert_eq!(swap.at_spot(1_000_000, true), Some(997_500));
            assert_eq!(swap.at_spot(997_500, false), Some(1_000_000));
            assert_eq!(swap.at_spot(1_000_001, true), Some(997_501));
            assert_eq!(swap.at_spot(997_499, false), Some(999_998));
            assert_eq!(swap.at_spot(1, true), Some(1));
            assert_eq!(swap.at_spot(1, false), Some(1));
            // The swap of the same million pays less: it moved the price.
            assert_eq!(paid(&swap, 1_000_000), Some(997_499));
            // The fee taken from the output is the same rate.
            let from_output = Swap {
                fee_on_input: false,
                ..swap
            };
            assert_eq!(from_output.at_spot(1_000_000, true), Some(997_500));
            assert_eq!(paid(&from_output, 1_000_000), Some(997_499));
        }
        // At a square root of two a token a is worth four of b.
        let down = ranged(true, 2 * ONE_Q64, deep, 0);
        assert_eq!(down.at_spot(7, true), Some(28));
        assert_eq!(down.at_spot(7, false), Some(1));
        let up = ranged(false, 2 * ONE_Q64, deep, 0);
        assert_eq!(up.at_spot(7, true), Some(2));
        assert_eq!(up.at_spot(7, false), Some(28));
        // The liquidity is not in the rate: a pool a million times
        // thinner prices an atom the same, and a swap far less.
        let thin = ranged(true, 2 * ONE_Q64, 1_000_000_000, 0);
        assert_eq!(thin.at_spot(1_000_000, true), Some(4_000_000));
        assert_eq!(down.at_spot(1_000_000, true), Some(4_000_000));
        assert!(paid(&thin, 1_000_000) < Some(3_999_000));
    }

    /// **On a constant product the rate is what the pool tracks of the two
    /// tokens**, not the price its account stores.
    #[test]
    fn the_rate_of_a_constant_product_is_what_it_tracks() {
        // A thousand of a against two thousand of b, 1 % of fee.
        let down = product(true, 1_000, 2_000, 10_000_000);
        assert_eq!(down.at_spot(100, true), Some(198));
        assert_eq!(down.at_spot(198, false), Some(100));
        assert_eq!(down.at_spot(101, true), Some(200));
        assert_eq!(down.at_spot(197, false), Some(99));
        assert_eq!(paid(&down, 100), Some(179));
        let up = product(false, 1_000, 2_000, 10_000_000);
        assert_eq!(up.at_spot(200, true), Some(99));
        assert_eq!(up.at_spot(99, false), Some(200));
        // The price the account stores is another one, and is not read:
        // the same pool with another stored price answers the same.
        let stored = Swap {
            sqrt_price: ONE_Q64 / 3,
            ..down
        };
        assert_eq!(stored.at_spot(100, true), Some(198));
        // A constant product that tracks nothing of the token that goes
        // in pays all of the other for an atom: more than any balance
        // where the program runs that swap, and no rate where it leaves
        // nothing of token a and the program refuses it.
        let no_a = product(true, 0, 2_000, 10_000_000);
        assert_eq!(no_a.at_spot(5, true), Some(u64::MAX));
        assert_eq!(no_a.at_spot(5, false), Some(0));
        let no_b = product(false, 1_000, 0, 10_000_000);
        assert_eq!(no_b.at_spot(5, true), None);
        assert_eq!(no_b.at_spot(5, false), None);
        // Nothing tracked of the output: nothing to pay with.
        assert_eq!(product(true, 1_000, 0, 0).at_spot(5, true), None);
        assert_eq!(product(false, 0, 2_000, 0).at_spot(5, true), None);
    }

    /// **A constant product with a dynamic fee is priced at what it tracks
    /// too**, with the fee at the clock. Its bins are counted to the price
    /// the program writes from what the pool tracks after the least swap,
    /// as after any swap on such a pool. Where they can be counted the rate
    /// is the one the pool has with no tracker, and no swap is paid more
    /// than it; from a reference 2⁶⁴ times under that price or more they
    /// cannot, no swap runs either way, and there is no rate.
    #[test]
    fn a_constant_product_with_a_dynamic_fee_is_priced_at_what_it_tracks() {
        let step = 1_844_674_407_370_955u128;
        for a_to_b in [true, false] {
            // A billion of a against four billion of b, 1 % of fee: a price
            // of two, written 2 · 2⁶⁴.
            let plain = product(a_to_b, 1_000_000_000, 4_000_000_000, 10_000_000);
            let dynamic = |reference: u128| Swap {
                volatility: Some(Volatility {
                    bin_step: step,
                    sqrt_price_reference: reference,
                    volatility_reference: 0,
                }),
                sqrt_price: 2 * ONE_Q64,
                ..plain
            };
            let tracked = dynamic(2 * ONE_Q64);
            let worth = if a_to_b { 396 } else { 25 };
            assert_eq!(tracked.at_spot(100, true), Some(worth));
            for amount in [1u64, 100, 1_000_000, 1_000_000_000] {
                for exact_in in [true, false] {
                    assert_eq!(
                        tracked.at_spot(amount, exact_in),
                        plain.at_spot(amount, exact_in),
                        "{a_to_b}: {amount}"
                    );
                }
                let paid = paid(&tracked, amount).unwrap();
                assert!(
                    Some(paid) <= tracked.at_spot(amount, true),
                    "{a_to_b}: {amount}"
                );
            }
            // Past counting: no rate, and no swap.
            let far = dynamic(1);
            for exact_in in [true, false] {
                assert_eq!(far.at_spot(1_000_000, exact_in), None, "{a_to_b}");
            }
            for amount in [1u64, 1_000, 1_000_000, 1_000_000_000] {
                assert_eq!(far.exact_in(amount), None, "{a_to_b}: {amount}");
                assert_eq!(far.exact_out(amount), None, "{a_to_b}: {amount}");
            }
        }
    }

    /// **Where nothing trades one way at any amount there is no rate that
    /// way**, and no swap of any size is priced there: the price at the
    /// end of the range the swap would leave by; nothing tracked of the
    /// output; all a balance can be tracked of the input; a fee of the
    /// whole; the bins of a dynamic fee that cannot be counted from where
    /// the price is.
    #[test]
    fn a_way_nothing_trades_has_no_rate() {
        let deep = 1_000_000_000_000_000;
        let ladder = [1u64, 1_000, 1_000_000, 1_000_000_000_000, u64::MAX];
        let no_rate = |swap: &Swap, what: &str| {
            for exact_in in [true, false] {
                assert_eq!(swap.at_spot(1_000_000, exact_in), None, "{what}");
            }
            // No swap that way pays an atom, and none takes an output.
            for amount in ladder {
                assert!(
                    paid(swap, amount).is_none_or(|paid| paid == 0),
                    "{what}: {amount}"
                );
                assert_eq!(swap.exact_out(amount), None, "{what}: {amount} out");
            }
        };
        let has_rate = |swap: &Swap, what: &str| {
            for exact_in in [true, false] {
                assert!(swap.at_spot(1_000_000, exact_in).is_some(), "{what}");
            }
        };
        let at_end = |a_to_b: bool, min: u128, max: u128| {
            let mut swap = ranged(a_to_b, ONE_Q64, deep, 2_500_000);
            swap.tracked.curve = Curve::Concentrated {
                sqrt_price: ONE_Q64,
                liquidity: u128::from(deep) << 64,
                min,
                max,
            };
            swap
        };
        // The price on the lower end of the range: token a in would leave
        // it, token b in does not; and the other end.
        no_rate(&at_end(true, ONE_Q64, 2 * ONE_Q64), "at the lower end");
        has_rate(&at_end(false, ONE_Q64, 2 * ONE_Q64), "from the lower end");
        no_rate(&at_end(false, ONE_Q64 / 2, ONE_Q64), "at the upper end");
        has_rate(&at_end(true, ONE_Q64 / 2, ONE_Q64), "from the upper end");
        has_rate(&at_end(true, ONE_Q64 - 1, ONE_Q64), "an atom inside");
        // Nothing tracked of the output.
        for a_to_b in [true, false] {
            let mut swap = ranged(a_to_b, ONE_Q64, deep, 2_500_000);
            if a_to_b {
                swap.tracked.b = 0;
            } else {
                swap.tracked.a = 0;
            }
            no_rate(&swap, "nothing to pay with");
            // All a balance can be tracked of the input.
            let mut swap = ranged(a_to_b, ONE_Q64, deep, 2_500_000);
            if a_to_b {
                swap.tracked.a = u64::MAX;
            } else {
                swap.tracked.b = u64::MAX;
            }
            no_rate(&swap, "no room");
            // A fee of the whole.
            let all = ranged(a_to_b, ONE_Q64, deep, FEE_DENOMINATOR);
            for exact_in in [true, false] {
                assert_eq!(all.at_spot(1_000_000, exact_in), None);
            }
            assert_eq!(
                ranged(a_to_b, ONE_Q64, deep, FEE_DENOMINATOR + 1).at_spot(1, true),
                None
            );
            // A dynamic fee whose reference is past counting from the
            // price, 2⁶⁴ times under it or more, and one it can be
            // counted from. No swap small against the pool runs there.
            let step = 1_844_674_407_370_955u128;
            let dynamic = |reference: u128, sqrt_price: u128| Swap {
                volatility: Some(Volatility {
                    bin_step: step,
                    sqrt_price_reference: reference,
                    volatility_reference: 0,
                }),
                ..ranged(a_to_b, sqrt_price, deep, 2_500_000)
            };
            for (reference, sqrt_price) in [(1, 2 * ONE_Q64), (0, ONE_Q64), (0, 2 * ONE_Q64)] {
                let swap = dynamic(reference, sqrt_price);
                for exact_in in [true, false] {
                    assert_eq!(swap.at_spot(1_000_000, exact_in), None);
                }
                for amount in [1u64, 1_000, 1_000_000, 1_000_000_000] {
                    assert_eq!(swap.exact_in(amount), None, "{reference}: {amount}");
                    assert_eq!(swap.exact_out(amount), None, "{reference}: {amount}");
                }
            }
            has_rate(&dynamic(ONE_Q64, ONE_Q64), "a reference at the price");
            has_rate(&dynamic(2 * ONE_Q64, ONE_Q64), "a reference above");
            // On the edge of what can be counted, a reference 2⁶⁴ times
            // under the price to the unit: the swap that moves the price
            // toward it is counted and has its rate, the one that moves
            // away is not.
            let edge = dynamic(1, ONE_Q64);
            assert_eq!(edge.at_spot(1_000_000, true).is_some(), a_to_b);
            assert_eq!(edge.exact_in(1_000_000).is_some(), a_to_b);
        }
    }

    /// The arithmetic at its edges: no fee and the highest one, the
    /// largest amounts, the lowest and the highest price a range has.
    #[test]
    fn an_amount_at_the_rate_at_the_edges_of_the_arithmetic() {
        let deep = 1_000_000_000_000_000;
        // No fee, at a price of one: an amount is itself, to the largest.
        for a_to_b in [true, false] {
            let free = ranged(a_to_b, ONE_Q64, deep, 0);
            assert_eq!(free.at_spot(u64::MAX, true), Some(u64::MAX));
            assert_eq!(free.at_spot(u64::MAX, false), Some(u64::MAX));
            // The highest fee the program lets a pool charge, 99 %; and
            // one numerator short of the whole.
            let dear = ranged(a_to_b, ONE_Q64, deep, 990_000_000);
            assert_eq!(dear.at_spot(1_000, true), Some(10));
            assert_eq!(dear.at_spot(10, false), Some(1_000));
            let dearest = ranged(a_to_b, ONE_Q64, deep, FEE_DENOMINATOR - 1);
            assert_eq!(dearest.at_spot(1_000_000_000, true), Some(1));
            assert_eq!(dearest.at_spot(1_000_000_001, true), Some(2));
            assert_eq!(dearest.at_spot(u64::MAX, false), Some(u64::MAX));
            // An atom costs a billion there, and the most a balance
            // holds is worth 18,446,744,074 atoms.
            assert_eq!(dearest.at_spot(1, false), Some(1_000_000_000));
            assert_eq!(dearest.at_spot(u64::MAX, true), Some(18_446_744_074));
        }
        // The lowest price a range has is a hair over 2⁻⁶⁴ of token b for
        // an atom of a, and under it once a fee is taken; the highest is
        // the mirror.
        let lowest = |a_to_b: bool| ranged(a_to_b, MIN_SQRT_PRICE + 1, deep, 2_500_000);
        assert_eq!(lowest(true).at_spot(u64::MAX, true), Some(1));
        assert_eq!(lowest(true).at_spot(1, false), Some(u64::MAX));
        assert_eq!(lowest(false).at_spot(2, true), Some(u64::MAX));
        assert_eq!(lowest(false).at_spot(u64::MAX / 2, false), Some(0));
        let highest = |a_to_b: bool| ranged(a_to_b, MAX_SQRT_PRICE - 1, deep, 2_500_000);
        assert_eq!(highest(true).at_spot(2, true), Some(u64::MAX));
        assert_eq!(highest(true).at_spot(u64::MAX / 2, false), Some(0));
        assert_eq!(highest(false).at_spot(u64::MAX, true), Some(1));
        assert_eq!(highest(false).at_spot(1, false), Some(u64::MAX));
        // A constant product at the two ends of what it can track.
        let steep = product(true, 1, u64::MAX, 0);
        assert_eq!(steep.at_spot(1, true), Some(u64::MAX));
        assert_eq!(steep.at_spot(u64::MAX, false), Some(1));
        let flat = product(true, u64::MAX - 1, 1, 0);
        assert_eq!(flat.at_spot(u64::MAX, true), Some(2));
        assert_eq!(flat.at_spot(u64::MAX - 1, true), Some(1));
        assert_eq!(flat.at_spot(1, false), Some(u64::MAX - 1));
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

    /// `⌈x⌉` of a quotient of two 256-bit numbers, as a u128 that
    /// saturates.
    fn ceil(numerator: &U256, denominator: &U256) -> u128 {
        numerator
            .div_round(denominator, true)
            .and_then(|q| q.try_u128())
            .unwrap_or(u128::MAX)
    }

    /// **No swap beats the rate, and a small one meets it**, on positions
    /// and constant products of every depth and price, at fees from
    /// either side. A swap of `x` falls short of what `x` is worth by its
    /// share of what the pool holds of the input at its price (`x` over
    /// `L / √P` of token a, `L · √P / 2¹²⁸` of token b, or the amount a
    /// constant product tracks), by what an atom of the input is worth
    /// (the fee leaves a whole number), by what a unit of `√P` is worth
    /// in the output (the price lands on one), and by two atoms of the
    /// output: no more. A pinned swap takes no less than its output
    /// costs.
    #[test]
    fn no_swap_beats_the_rate_and_a_small_one_meets_it() {
        let mut rng = Xorshift(0x5907_0000_0000_0005);
        let (mut priced, mut pinned, mut met) = (0u32, 0u32, 0u32);
        for round in 0..200_000u32 {
            let a_to_b = rng.next().is_multiple_of(2);
            let fee_numerator = match round % 4 {
                0 => rng.next() % FEE_DENOMINATOR,
                _ => rng.next() % 50_000_000,
            };
            let fee_on_input = rng.next().is_multiple_of(2);
            let amount = rng.sized().max(1);
            // What the pool holds of the input at its price, and what an
            // atom of the input and a unit of √P are worth in the output,
            // each rounded up.
            let (swap, held_in, atom, unit) = if round % 3 == 0 {
                let (a, b) = (rng.sized().max(1), rng.sized().max(1));
                let swap = Swap {
                    fee_on_input,
                    ..product(a_to_b, a, b, fee_numerator)
                };
                let (reserve_in, reserve_out) = if a_to_b { (a, b) } else { (b, a) };
                (
                    swap,
                    u128::from(reserve_in),
                    u128::from(reserve_out.div_ceil(reserve_in)),
                    0,
                )
            } else {
                // A price between 2⁻³² and 2³², a liquidity of any size.
                let sqrt_price = (u128::from(rng.next()) << 32 >> (rng.next() % 64))
                    .clamp(MIN_SQRT_PRICE + 1, MAX_SQRT_PRICE - 1);
                let liquidity = (u128::from(rng.next()) << 64 >> (rng.next() % 100)).max(1);
                let mut swap = ranged(a_to_b, sqrt_price, 1, fee_numerator);
                swap.fee_on_input = fee_on_input;
                swap.tracked.curve = Curve::Concentrated {
                    sqrt_price,
                    liquidity,
                    min: MIN_SQRT_PRICE,
                    max: MAX_SQRT_PRICE,
                };
                swap.tracked.a = u64::MAX - 1;
                swap.tracked.b = u64::MAX - 1;
                let square = U256::mul(sqrt_price, sqrt_price);
                let one = U256::from_parts(1, 0);
                let (held_in, atom, unit) = if a_to_b {
                    (
                        liquidity / sqrt_price,
                        ceil(&square, &one),
                        u128::from(liquidity != 0),
                    )
                } else {
                    (
                        U256::mul(liquidity, sqrt_price).parts().0,
                        ceil(&one, &square),
                        ceil(&U256::from(liquidity), &square),
                    )
                };
                (swap, held_in, atom, unit)
            };
            let Some(worth) = swap.at_spot(amount, true) else {
                panic!("no rate: {swap:?}");
            };
            assert!(worth >= 1);
            if let Some(quoted) = paid(&swap, amount) {
                assert!(
                    quoted <= worth,
                    "{amount} on {swap:?}: {quoted} over {worth}"
                );
                priced += 1;
                if worth != u64::MAX && held_in != 0 {
                    let share = mul_div_ceil(u128::from(worth), u128::from(amount), held_in)
                        .unwrap_or(u128::MAX);
                    let bound = share
                        .saturating_add(atom)
                        .saturating_add(unit)
                        .saturating_add(2);
                    assert!(
                        u128::from(worth - quoted) <= bound,
                        "{amount} on {swap:?}: {quoted} under {worth}, past {bound}"
                    );
                    if u128::from(amount) * 1_000_000 <= held_in {
                        assert!(share <= u128::from(worth).div_ceil(1_000_000) + 1);
                        met += 1;
                    }
                }
            }
            let cost = swap.at_spot(amount, false).unwrap();
            if let Some(Priced { amount: taken, .. }) = swap.exact_out(amount) {
                assert!(
                    taken >= cost,
                    "{amount} out of {swap:?}: {taken} under {cost}"
                );
                pinned += 1;
            }
        }
        assert!(
            priced > 50_000 && pinned > 20_000 && met > 5_000,
            "priced {priced}, pinned {pinned}, met {met}"
        );
    }
}
