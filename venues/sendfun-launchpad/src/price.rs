//! **What a trade on a curve pays**: the program's arithmetic, on numbers.
//!
//! A curve is a constant product of its two virtual reserves, `B` coins and
//! `Q` lamports of wrapped SOL. Two fees are taken off a trade's wrapped
//! SOL: the creator's, at the rate the curve holds, and the program's,
//! at the rate of its platform's partner config ([`PartnerConfig`]). The two
//! are rounded up together, `⌈a·f / 10⁴⌉` with `f` their
//! sum.
//!
//! - A buy of `L` lamports puts `n = L − ⌈Lf / 10⁴⌉` in and is paid
//!   `⌊Bn / (Q + n)⌋` coins. Where that is more than the `R` coins left, it
//!   is paid the `R` coins and takes only what they cost: `n =
//!   ⌈QR / (B − R)⌉` put in, `⌈10⁴n / (10⁴ − f)⌉` taken, the fees the
//!   difference. The rest of `L` stays with the trader, and the curve is
//!   complete.
//! - A sale of `T` coins is paid `g = ⌊QT / (B + T)⌋` lamports, no more
//!   than the curve raised, less `⌈gf / 10⁴⌉`.
//!
//! Measured on the program in the conformance bench, both ways, every case.
//! Nothing here reads an account.

use dad_num::U256;

use crate::accounts::{CurveState, PartnerConfig};

/// The basis points of a whole.
pub const BPS: u128 = 10_000;

/// **A curve, as a trade prices it.**
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Curve {
    /// The virtual coins, `B`.
    pub base: u128,
    /// The virtual lamports, `Q`.
    pub quote: u128,
    /// The coins left to sell.
    pub held: u64,
    /// The lamports raised.
    pub raised: u64,
    /// The two fees together, in basis points: under a whole.
    pub fee_bps: u16,
}

/// What a trade pays, and its fees.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Trade {
    /// What the trader receives: coins on a buy, lamports on a sale.
    pub amount: u64,
    /// What leaves the trader: the amount asked, less where a buy takes the
    /// last coins.
    pub takes: u64,
    /// The two fees together, in lamports.
    pub fee: u64,
}

impl Curve {
    /// `None` where the fees leave nothing of a trade.
    pub fn new(s: &CurveState, config: &PartnerConfig) -> Option<Curve> {
        let fee_bps = s
            .creator_fee_bps
            .checked_add(config.protocol_fee_bps)
            .filter(|fee| u128::from(*fee) < BPS)?;
        Some(Curve {
            base: u128::from(s.virtual_base),
            quote: u128::from(s.virtual_quote),
            held: s.real_base,
            raised: s.real_quote,
            fee_bps,
        })
    }

    /// The two fees of `lamports`, rounded up together.
    fn fees(&self, lamports: u128) -> u128 {
        (lamports * u128::from(self.fee_bps)).div_ceil(BPS)
    }

    /// **A buy of `lamports`**: the coins it pays, what it takes and its
    /// fees. `None` for a buy that pays no coin, that the fees eat whole,
    /// or on a curve with no coin left.
    pub fn buy(&self, lamports: u64) -> Option<Trade> {
        let given = u128::from(lamports);
        let fee = self.fees(given);
        let put = given.checked_sub(fee).filter(|put| *put > 0)?;
        let out = self.base.checked_mul(put)? / (self.quote + put);
        if out == 0 || self.held == 0 {
            return None;
        }
        let held = u128::from(self.held);
        if out <= held {
            return Some(Trade {
                amount: u64::try_from(out).ok()?,
                takes: lamports,
                fee: u64::try_from(fee).ok()?,
            });
        }
        // The last coins, at what they cost.
        let put = self
            .quote
            .checked_mul(held)?
            .div_ceil(self.base.checked_sub(held)?);
        let takes = (put * BPS).div_ceil(self.kept()).min(given);
        Some(Trade {
            amount: self.held,
            takes: u64::try_from(takes).ok()?,
            fee: u64::try_from(takes - put).ok()?,
        })
    }

    /// **A sale of `coins`**: the lamports it pays and its fees. `None` for a
    /// sale that is paid nothing, or more than the curve raised.
    pub fn sell(&self, coins: u64) -> Option<Trade> {
        let given = u128::from(coins);
        let gross = self.quote.checked_mul(given)? / (self.base + given);
        if gross == 0 || gross > u128::from(self.raised) {
            return None;
        }
        let fee = self.fees(gross);
        let out = gross.checked_sub(fee).filter(|out| *out > 0)?;
        Some(Trade {
            amount: u64::try_from(out).ok()?,
            takes: coins,
            fee: u64::try_from(fee).ok()?,
        })
    }

    /// What is left of ten thousand lamports after the two fees, exactly.
    fn kept(&self) -> u128 {
        BPS - u128::from(self.fee_bps)
    }

    /// **The rate before a trade moves the curve**, its fees taken or not:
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

    /// A sale mainnet logged on its deepest curve, by a partner (no fee),
    /// from the reserves before it: the lamports it was paid, and what the
    /// same sale pays without a partner, the program's fee off.
    #[test]
    fn a_mainnet_sale_is_paid_what_the_formula_says() {
        let c = Curve {
            base: 412_891_667_484_137,
            quote: 77_962_338_763,
            held: 132_991_667_484_137,
            raised: 47_962_338_763,
            fee_bps: 200,
        };
        let gross = 2_101_564_289u64;
        assert_eq!(
            c.quote * 11_438_301_148_073 / (c.base + 11_438_301_148_073),
            u128::from(gross)
        );
        let fee = (gross * 200).div_ceil(10_000);
        assert_eq!(
            c.sell(11_438_301_148_073),
            Some(Trade {
                amount: gross - fee,
                takes: 11_438_301_148_073,
                fee
            })
        );
    }

    /// A buy past the coins left takes what they cost, as the program took
    /// it on the deepest recorded curve; a sale past what was raised, and
    /// a buy of one lamport, are no trades.
    #[test]
    fn edges() {
        let c = Curve {
            base: 424_329_968_632_210,
            quote: 75_860_774_474,
            held: 144_429_968_632_210,
            raised: 45_860_774_474,
            fee_bps: 200,
        };
        assert_eq!(
            c.buy(1_000_000_000_000),
            Some(Trade {
                amount: 144_429_968_632_210,
                takes: 39_943_453_850,
                fee: 798_869_077
            })
        );
        assert_eq!(c.buy(1), None);
        let c = Curve { raised: 0, ..c };
        assert_eq!(c.sell(1_000_000_000), None);
    }
}
