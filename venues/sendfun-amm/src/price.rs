//! **What a trade on a pool pays**: the program's arithmetic, on numbers.
//!
//! A pool is a constant product of its two reserves, `B` coins and `Q`
//! lamports of wrapped SOL, the pool's own count of them. Three fees are
//! taken off a trade's wrapped SOL: the creator's, at the rate the pool
//! holds, and the program's and the LPs', at the rates of its platform's
//! partner config ([`PartnerConfig`]).
//!
//! The three are rounded up together, `⌈af / 10⁴⌉` with `f` their sum.
//!
//! - A buy of `L` lamports puts `n = L − ⌈Lf / 10⁴⌉` in and is paid
//!   `⌊Bn / (Q + n)⌋` coins.
//! - A sale of `T` coins is paid `g = ⌊QT / (B + T)⌋` lamports, less
//!   `⌈gf / 10⁴⌉`.
//!
//! Measured on the program in the conformance bench, both ways, every case.
//! Nothing here reads an account.

use dad_num::U256;

use crate::accounts::{PartnerConfig, PoolState};

/// The basis points of a whole.
pub const BPS: u128 = 10_000;

/// **A pool, as a trade prices it.**
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Reserves {
    /// The coins, `B`.
    pub base: u128,
    /// The lamports, `Q`.
    pub quote: u128,
    /// The three fees together, in basis points: under a whole.
    pub fee_bps: u16,
}

/// What a trade pays, and its fees.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Trade {
    /// What the trader receives: coins on a buy, lamports on a sale.
    pub amount: u64,
    /// The three fees together, in lamports.
    pub fee: u64,
}

impl Reserves {
    /// `None` where the fees leave nothing of a trade.
    pub fn new(s: &PoolState, config: &PartnerConfig) -> Option<Reserves> {
        let fee_bps = s
            .creator_fee_bps
            .checked_add(config.protocol_fee_bps)?
            .checked_add(config.lp_fee_bps)
            .filter(|fee| u128::from(*fee) < BPS)?;
        Some(Reserves {
            base: u128::from(s.base_reserves),
            quote: u128::from(s.quote_reserves),
            fee_bps,
        })
    }

    /// The three fees of `lamports`, rounded up together.
    fn fees(&self, lamports: u128) -> u128 {
        (lamports * u128::from(self.fee_bps)).div_ceil(BPS)
    }

    /// **A buy of `lamports`**: the coins it pays and its fees. `None` for a
    /// buy that pays no coin, or that the fees eat whole.
    pub fn buy(&self, lamports: u64) -> Option<Trade> {
        let given = u128::from(lamports);
        let fee = self.fees(given);
        let put = given.checked_sub(fee).filter(|put| *put > 0)?;
        let out = self.base.checked_mul(put)? / (self.quote + put);
        if out == 0 || out >= self.base {
            return None;
        }
        Some(Trade {
            amount: u64::try_from(out).ok()?,
            fee: u64::try_from(fee).ok()?,
        })
    }

    /// **A sale of `coins`**: the lamports it pays and its fees. `None` for a
    /// sale that is paid nothing.
    pub fn sell(&self, coins: u64) -> Option<Trade> {
        let given = u128::from(coins);
        let gross = self.quote.checked_mul(given)? / (self.base + given);
        let fee = self.fees(gross);
        let out = gross.checked_sub(fee).filter(|out| *out > 0)?;
        if gross >= self.quote {
            return None;
        }
        Some(Trade {
            amount: u64::try_from(out).ok()?,
            fee: u64::try_from(fee).ok()?,
        })
    }

    /// What is left of ten thousand lamports after the fees, exactly.
    fn kept(&self) -> u128 {
        BPS - u128::from(self.fee_bps)
    }

    /// **The rate before a trade moves the pool**, its fees taken or not:
    /// `(numerator, denominator)`, output over input. The fees round up and
    /// the product down: no trade is paid more than this.
    pub fn rate(&self, buy: bool, with_fee: bool) -> (U256, U256) {
        let keep = if with_fee { self.kept() } else { BPS };
        let (n, d) = if buy {
            (self.base, self.quote)
        } else {
            (self.quote, self.base)
        };
        (U256::mul(n, keep), U256::mul(d, BPS))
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

    /// Trades mainnet logged on its deepest pool, each from the reserves
    /// before it: what they paid and their fees, under a partner that waives
    /// the program's fee, and under none.
    #[test]
    fn mainnet_trades_are_paid_what_the_formula_says() {
        let r = Reserves {
            base: 141_217_563_195_124,
            quote: 124_542_645_995,
            fee_bps: 10,
        };
        assert_eq!(
            r.buy(2_043_145_550),
            Some(Trade {
                amount: 2_277_065_668_935,
                fee: 2_043_146
            })
        );
        let r = Reserves { fee_bps: 15, ..r };
        assert_eq!(r.fees(8_024_547), 8_024_547 - 8_012_510);
    }

    /// A sale pays what its gross leaves after the fees, and a buy that the
    /// fees eat whole, or that pays nothing, is no trade.
    #[test]
    fn edges() {
        let r = Reserves {
            base: 1_000_000_000_000_000,
            quote: 100_000_000_000,
            fee_bps: 15,
        };
        assert_eq!(r.buy(1), None);
        assert_eq!(r.sell(1), None);
        let t = r.sell(1_000_000_000).unwrap();
        let gross = 100_000_000_000u128 * 1_000_000_000 / 1_000_001_000_000_000;
        assert_eq!(u128::from(t.amount + t.fee), gross);
        assert!(r.buy(u64::MAX).is_some());
    }
}
