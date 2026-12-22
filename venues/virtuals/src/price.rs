//! **What a trade on a curve pays**: the program's arithmetic, on numbers.
//!
//! A curve is a constant product of `x`, the VIRTUAL it holds and the
//! virtual VIRTUAL its account states, and `y`, the coins it holds. The fee
//! is a hundredth of a trade's VIRTUAL, rounded down.
//!
//! - A buy pins its output: `T` coins cost `c = ⌊xT / (y − T)⌋`, and
//!   `⌊c / 100⌋` of fee beside it. One that costs nothing is refused.
//! - The most coins `a` VIRTUAL pays for: the largest cost the fee fits
//!   beside is `c = ⌊(100a + 99) / 101⌋`, and the most coins that cost no
//!   more are `⌊((c + 1)y − 1) / (x + c + 1)⌋`.
//! - A sale of `T` coins takes `g = ⌈xT / (y + T)⌉` out of the curve and is
//!   paid `g − ⌊g / 100⌋`.
//!
//! Measured on the program in the conformance bench, both ways, every case.
//! Nothing here reads an account.

use dad_num::U256;

/// What the fee divides a trade's VIRTUAL by: one per cent.
pub const FEE_DIVISOR: u64 = 100;

/// **A curve, as a trade prices it.**
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Curve {
    /// The VIRTUAL it is priced as holding.
    pub x: u128,
    /// The VIRTUAL it holds: what a sale can be paid.
    pub held: u64,
    /// The coins it holds.
    pub y: u64,
}

/// What a trade moves, and its fee.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Trade {
    /// VIRTUAL: what a buy costs, its fee with it, or what a sale is paid,
    /// its fee off.
    pub amount: u64,
    pub fee: u64,
}

impl Curve {
    /// A curve that holds `held` VIRTUAL and `y` coins, priced on `virtual_quote`
    /// more.
    pub fn new(virtual_quote: u64, held: u64, y: u64) -> Curve {
        Curve {
            x: u128::from(virtual_quote) + u128::from(held),
            held,
            y,
        }
    }

    /// **What `coins` cost**, and the fee in it. `None` for as many as the
    /// curve holds or more, and for so few that they cost nothing.
    pub fn buy(&self, coins: u64) -> Option<Trade> {
        let left = self.y.checked_sub(coins).filter(|left| *left > 0)?;
        let cost = self.x.checked_mul(u128::from(coins))? / u128::from(left);
        let cost = u64::try_from(cost).ok()?;
        if cost == 0 {
            return None;
        }
        let fee = cost / FEE_DIVISOR;
        Some(Trade {
            amount: cost.checked_add(fee)?,
            fee,
        })
    }

    /// **The most coins `budget` VIRTUAL pays for**, and what they cost:
    /// `budget`, or less by what buys no other coin. `None` for a budget
    /// that pays for none.
    pub fn buy_within(&self, budget: u64) -> Option<(u64, Trade)> {
        let (hundred, budget) = (u128::from(FEE_DIVISOR), u128::from(budget));
        // One past the largest cost: under a u64's most, so no product
        // below passes a u128.
        let past = (hundred * budget + hundred - 1) / (hundred + 1) + 1;
        let most = (past * u128::from(self.y)).checked_sub(1)?;
        let coins = u64::try_from(most / self.x.checked_add(past)?).ok()?;
        Some((coins, self.buy(coins)?))
    }

    /// **What a buy within `budget` can beat its rate by**, in coins: the
    /// cost and its fee are each rounded down, two atoms of VIRTUAL between
    /// them at the most. Nothing from the budget whose own impact is more.
    pub fn buy_bound(&self, budget: u64) -> u64 {
        let (hundred, budget) = (u128::from(FEE_DIVISOR), u128::from(budget));
        // `(c + 1)y / (x + c + 1)` against `100ay / 101x`, `c + 1` at most
        // `100(a + 2) / 101`.
        let moved = (budget * (budget + 2)).saturating_mul(hundred);
        if moved >= self.x.saturating_mul(2 * (hundred + 1)) {
            return 0;
        }
        let (n, d) = self.rate(true);
        at_rate(2, &n, &d, true).unwrap_or(0)
    }

    /// **What a sale of `coins` is paid**, and its fee. `None` for one the
    /// VIRTUAL held does not cover, and for one that takes nothing.
    pub fn sell(&self, coins: u64) -> Option<Trade> {
        let after = u128::from(self.y) + u128::from(coins);
        if after == 0 {
            return None;
        }
        let gross = self.x.checked_mul(u128::from(coins))?.div_ceil(after);
        let gross = u64::try_from(gross).ok()?;
        if gross == 0 || gross > self.held {
            return None;
        }
        let fee = gross / FEE_DIVISOR;
        Some(Trade {
            amount: gross - fee,
            fee,
        })
    }

    /// **The rate before a trade moves the curve**, its fee taken:
    /// `(numerator, denominator)`, output over input. A buy gives 101 for a
    /// hundred that go in.
    pub fn rate(&self, buy: bool) -> (U256, U256) {
        let (hundred, y) = (u128::from(FEE_DIVISOR), u128::from(self.y));
        if buy {
            (
                U256::mul(y, hundred),
                U256::mul(self.x, u128::from(FEE_DIVISOR + 1)),
            )
        } else {
            (
                U256::mul(self.x, u128::from(FEE_DIVISOR - 1)),
                U256::mul(y, hundred),
            )
        }
    }
}

/// **The least a sale must take out of the curve for the trader to be paid
/// `paid`**: the program holds its minimum to the sale before its fee.
pub const fn gross_of(paid: u64) -> u64 {
    match paid {
        0 => 0,
        paid => paid.saturating_add((paid - 1) / (FEE_DIVISOR - 1)),
    }
}

/// `⌈n · a / d⌉` or `⌊…⌋`, the most a u64 holds past one; `None` for a
/// divisor of nothing.
pub fn at_rate(amount: u64, n: &U256, d: &U256, up: bool) -> Option<u64> {
    let Some(product) = n.scale(u128::from(amount)) else {
        return Some(u64::MAX);
    };
    let (q, r) = product.div_rem(d)?;
    let q = q
        .try_u128()
        .and_then(|q| u64::try_from(q).ok())
        .unwrap_or(u64::MAX);
    Some(if up && !r.is_zero() {
        q.saturating_add(1)
    } else {
        q
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The coins a budget is said to pay for are the most it does: they cost
    /// no more, and one more costs more. What is left is under a coin's
    /// price, or the one atom no cost and its fee add up to. No buy beats
    /// its rate by more than the bound.
    #[test]
    fn a_budget_buys_the_most_it_pays_for() {
        let curves = [
            Curve::new(6_000_000_000_000, 0, 1_000_000_000_000_000),
            Curve::new(6_000_000_000_000, 41_000_000_000_000, 130_000_000_000_000),
            Curve::new(700, 13, 90_000),
            Curve::new(90_000, 0, 713),
            Curve::new(0, 1, 2),
            Curve::new(u64::MAX, u64::MAX, u64::MAX),
            Curve::new(1, 0, u64::MAX),
        ];
        let budgets = (1..3_000)
            .chain((0..64).map(|bit| (1 << bit) + 77))
            .chain([u64::MAX]);
        let (mut paid, mut none, mut exact) = (0, 0, 0);
        for (curve, budget) in curves
            .iter()
            .flat_map(|curve| budgets.clone().map(move |budget| (curve, budget)))
        {
            let costs = |coins: u64| curve.buy(coins).map(|trade| trade.amount);
            let Some((coins, trade)) = curve.buy_within(budget) else {
                // The least that costs anything costs more.
                let least = u64::try_from(u128::from(curve.y).div_ceil(curve.x + 1)).unwrap();
                assert!(
                    costs(least).is_none_or(|cost| cost > budget),
                    "{curve:?} {budget}"
                );
                none += 1;
                continue;
            };
            assert_eq!(costs(coins), Some(trade.amount));
            assert!(trade.amount <= budget, "{curve:?} {budget}");
            assert!(
                costs(coins + 1).is_none_or(|cost| cost > budget),
                "{curve:?} {budget}"
            );
            let (n, d) = curve.rate(true);
            let spot = at_rate(budget, &n, &d, true).unwrap();
            assert!(
                coins <= spot.saturating_add(curve.buy_bound(budget)),
                "{curve:?} {budget}"
            );
            paid += 1;
            exact += u32::from(trade.amount == budget);
        }
        println!("{paid} paid, {none} not, {exact} with nothing left");
        assert!(paid > 10_000 && none > 0 && exact > 0);
    }

    /// The minimum written is the least that pays what is asked: one less
    /// pays less.
    #[test]
    fn the_minimum_before_the_fee_is_the_least_that_pays() {
        let paid = |gross: u64| gross - gross / FEE_DIVISOR;
        for asked in (0..10_000).chain([1 << 40, (1 << 40) + 77]) {
            let gross = gross_of(asked);
            assert!(paid(gross) >= asked, "{asked}");
            assert!(gross == 0 || paid(gross - 1) < asked, "{asked}");
        }
        assert_eq!(gross_of(u64::MAX), u64::MAX);
    }
}
