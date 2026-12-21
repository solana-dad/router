//! **What a swap pays**: the program's arithmetic, on numbers.
//!
//! - The fee is half a percent of the input, what is left of it rounded
//!   down ([`net_of`]); it stays out of the reserves.
//! - The rest is swapped on `x · y = k`: `⌊net · R_out / (R_in + net)⌋`.
//! - While a proposal is decided the program goes on with the output it has
//!   just worked out ([`Markets::swap`]). It tries to sell a hundredth of it
//!   back to the spot market, to buy the same token with what that pays on
//!   the pass market and on the fail market, both, and keeps the lesser of
//!   the two; then two hundredths, three, and so on, each try on the
//!   markets as the swap left them, with no fee, and stops at the first
//!   that gains no more than the one before. The best gain is the trader's,
//!   beside the output.
//!
//! The arithmetic is in u128, as the program's, over amounts in u64; a
//! number past what the program computes in is no answer, as the program
//! has none.

use dad_num::rate::at_ratio;

/// What the fee leaves of an input, in ten-thousandths.
pub const KEPT_BPS: u64 = 9_950;
/// The whole of an input, in the same.
pub const BPS: u64 = 10_000;

/// The parts the program cuts an output into to look for its gain, and so
/// the most tries of a swap.
pub const TRIES: u32 = 100;

/// A market's two reserves.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Reserves {
    pub quote: u64,
    pub base: u64,
}

impl Reserves {
    /// The reserve a swap pays into and the one it is paid from.
    const fn sides(self, buy: bool) -> (u64, u64) {
        if buy {
            (self.quote, self.base)
        } else {
            (self.base, self.quote)
        }
    }

    /// What `amount` pays with no fee: `None` where a reserve is empty or
    /// the new one is past a u64.
    #[inline]
    fn pays(self, amount: u64, buy: bool) -> Option<u64> {
        let (reserve_in, reserve_out) = self.sides(buy);
        if reserve_in == 0 || reserve_out == 0 {
            return None;
        }
        let new_in = reserve_in.checked_add(amount)?;
        let paid = u128::from(amount) * u128::from(reserve_out) / u128::from(new_in);
        // Under the reserve it is paid from.
        u64::try_from(paid).ok()
    }

    /// The reserves after `amount` in and `paid` out.
    fn after(self, amount: u64, paid: u64, buy: bool) -> Option<Reserves> {
        let (reserve_in, reserve_out) = self.sides(buy);
        let (new_in, new_out) = (
            reserve_in.checked_add(amount)?,
            reserve_out.checked_sub(paid)?,
        );
        let (quote, base) = if buy {
            (new_in, new_out)
        } else {
            (new_out, new_in)
        };
        Some(Reserves { quote, base })
    }
}

/// A swap, priced.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Swap {
    /// What the trader receives, the gain in it.
    pub pays: u64,
    /// The fee, in atoms of the input.
    pub fee: u64,
    /// What a proposal's markets add to the output.
    pub gain: u64,
    /// How many tries the program makes for it, and whether the fail market
    /// pays more than the pass one in any: it logs each that does.
    pub tries: u32,
    pub logs: bool,
}

/// A DAO's markets: the spot one, and the pass and the fail one of the
/// proposal being decided.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Markets {
    pub spot: Reserves,
    pub conditional: Option<[Reserves; 2]>,
}

/// What the fee leaves of `amount`, rounded down.
pub fn net_of(amount: u64) -> u64 {
    // Under `amount`.
    (u128::from(amount) * u128::from(KEPT_BPS) / u128::from(BPS)) as u64
}

impl Markets {
    /// **`amount` swapped, as the program does it.** `None` where the
    /// program has no answer: an empty reserve, a number past a u64.
    pub fn swap(&self, amount: u64, buy: bool) -> Option<Swap> {
        let net = net_of(amount);
        let paid = self.spot.pays(net, buy)?;
        let mut swap = Swap {
            pays: paid,
            fee: amount - net,
            gain: 0,
            tries: 0,
            logs: false,
        };
        let Some([pass, fail]) = self.conditional else {
            return Some(swap);
        };
        let spot = self.spot.after(net, paid, buy)?;
        let part = paid / u64::from(TRIES);
        for n in 1..=TRIES {
            swap.tries = n;
            // At most `paid`.
            let sold = u64::from(n) * part;
            let got = spot.pays(sold, !buy)?;
            let (by_pass, by_fail) = (pass.pays(got, buy)?, fail.pays(got, buy)?);
            swap.logs |= by_fail > by_pass;
            match by_pass.min(by_fail).checked_sub(sold) {
                Some(gain) if gain > swap.gain => swap.gain = gain,
                _ => break,
            }
        }
        swap.pays = paid.checked_add(swap.gain)?;
        Some(swap)
    }

    /// **The market whose rate a swap of no size gets**: the spot one, or,
    /// while a proposal is decided, the one of the two conditional ones that
    /// pays less, where it pays more than the spot one: the program sells
    /// all of a small swap back and buys there.
    fn best(&self, buy: bool) -> Reserves {
        // Whether `a` pays more than `b`: `out / in` against `out / in`.
        let more = |a: Reserves, b: Reserves| {
            let ((a_in, a_out), (b_in, b_out)) = (a.sides(buy), b.sides(buy));
            u128::from(a_out) * u128::from(b_in) > u128::from(b_out) * u128::from(a_in)
        };
        match self.conditional {
            None => self.spot,
            Some([pass, fail]) => {
                let lesser = if more(pass, fail) { fail } else { pass };
                if more(lesser, self.spot) {
                    lesser
                } else {
                    self.spot
                }
            }
        }
    }

    /// Whether every reserve holds something: the program swaps nothing
    /// otherwise.
    pub fn stand(&self) -> bool {
        let holds = |r: &Reserves| r.quote > 0 && r.base > 0;
        holds(&self.spot) && self.conditional.iter().flatten().all(holds)
    }

    /// **`amount` at the rate of a swap of no size**, the fee taken at its
    /// fraction:
    ///
    /// - `exact_in`: what `amount` of the input is worth, rounded up;
    /// - otherwise: what `amount` of the output costs, rounded down.
    ///
    /// `None` where a market holds nothing.
    pub fn at_spot(&self, amount: u64, buy: bool, exact_in: bool) -> Option<u64> {
        if !self.stand() {
            return None;
        }
        let (reserve_in, reserve_out) = self.best(buy).sides(buy);
        let [amount, reserve_in, reserve_out] = [amount, reserve_in, reserve_out].map(u128::from);
        let (kept, whole) = (u128::from(KEPT_BPS), u128::from(BPS));
        if exact_in {
            at_ratio(amount * reserve_out, kept, reserve_in, whole, true)
        } else {
            at_ratio(amount * reserve_in, whole, reserve_out, kept, false)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SPOT: Reserves = Reserves {
        quote: 243_403_177_245,
        base: 1_232_523_147_414,
    };

    fn spot() -> Markets {
        Markets {
            spot: SPOT,
            conditional: None,
        }
    }

    /// The tries stop where a gain is no more than the one before, and are
    /// at most a hundred; the two conditional markets are taken by the
    /// lesser of what they pay.
    #[test]
    fn a_proposals_markets_add_their_gain() {
        // A buy raises the spot price 2% over markets that did not move.
        let markets = Markets {
            spot: SPOT,
            conditional: Some([SPOT, SPOT]),
        };
        let amount = SPOT.quote / 100;
        let alone = spot().swap(amount, true).unwrap();
        let swap = markets.swap(amount, true).unwrap();
        assert_eq!(swap.pays, alone.pays + swap.gain);
        assert!(swap.gain > 0 && (2..=TRIES).contains(&swap.tries) && !swap.logs);
        // A fail market that pays less takes the gain down.
        let dearer = Reserves {
            quote: SPOT.quote / 100 * 101,
            ..SPOT
        };
        let lesser = Markets {
            conditional: Some([SPOT, dearer]),
            ..markets
        };
        assert!(lesser.swap(amount, true).unwrap().gain < swap.gain);
        // One that pays more takes nothing, and is logged.
        let logged = Markets {
            conditional: Some([dearer, SPOT]),
            ..markets
        };
        assert!(logged.swap(amount, true).unwrap().logs);
        // Too small to cut in a hundred: one try, no gain.
        let small = markets.swap(5, true).unwrap();
        assert_eq!((small.gain, small.tries), (0, 1));
    }

    /// Nothing divides by zero, and no number past a u64 is answered.
    #[test]
    fn a_market_that_holds_nothing_pays_nothing() {
        for reserves in [(0, 0), (0, 5), (5, 0)] {
            let markets = Markets {
                spot: Reserves {
                    quote: reserves.0,
                    base: reserves.1,
                },
                conditional: None,
            };
            for buy in [true, false] {
                assert_eq!(markets.swap(1_000, buy), None);
                assert_eq!(markets.at_spot(1_000, buy, true), None);
                assert_eq!(markets.at_spot(1_000, buy, false), None);
            }
        }
        let brimful = Markets {
            spot: Reserves {
                quote: u64::MAX / 2,
                ..SPOT
            },
            conditional: None,
        };
        assert_eq!(brimful.swap(u64::MAX, true), None);
    }
}
