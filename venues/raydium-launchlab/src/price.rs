//! **What a swap pays on a curve**, on numbers: the fee rates of its two
//! configs and the constant product of its virtual and real reserves.
//!
//! A curve prices on the quote side `virtual_quote + real_quote` and the
//! coin's side `virtual_base − real_base`. Every fee is a rate per million
//! of the swap's quote side, and the program charges them as one:
//! `⌈amount · (protocol + platform + creator) / 10⁶⌉`, then shares that
//! one fee out, the platform's and the creator's rounded down and the
//! protocol's the rest ([`Rates::split`]).
//!
//! - a buy takes the fee off the quote it is given, and pays
//!   `⌊net · base / (quote + net)⌋` of the coin;
//! - a sale pays `⌊given · quote / (base + given)⌋` of the quote, and takes
//!   the fee off that;
//! - a buy whose output is pinned costs `⌈quote · out / (base − out)⌉`
//!   and that cost raised by the fee, `⌈cost · 10⁶ / (10⁶ − rate)⌉`;
//! - a sale whose output is pinned asks the curve for the output raised
//!   by the fee the same way, and takes `⌈base · gross / (quote − gross)⌉`
//!   of the coin.
//!
//! A curve sells `total_base_sell − real_base` more at most, and buys
//! back at most the `real_base` it sold. The amounts here are what the
//! curve's vaults take and pay: what a mint withholds on a transfer is
//! the pool's to add ([`crate::LaunchLabPool`]).

use dad_num::U256;

use crate::accounts::PoolState;

/// The whole of a rate: rates are per million.
pub const FEE_RATE_DENOMINATOR: u64 = 1_000_000;

/// The fee rates of a swap, per million of its quote side: the protocol's
/// (its global config's), the platform's and the creator's (its
/// platform's config's). A swap that names a sharer adds the sharer's;
/// the module's legs name none.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rates {
    pub protocol: u64,
    pub platform: u64,
    pub creator: u64,
}

/// One fee, shared out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Shares {
    /// What stays in the curve's quote vault, counted on the curve.
    pub protocol: u64,
    /// What is paid into the platform's fee vault.
    pub platform: u64,
    /// What is paid into the creator's fee vault.
    pub creator: u64,
}

impl Rates {
    /// The one rate a swap is charged: the three together. `None` at the
    /// whole or past it, where no swap has a price.
    pub fn total(&self) -> Option<u64> {
        let total = self
            .protocol
            .checked_add(self.platform)?
            .checked_add(self.creator)?;
        (total < FEE_RATE_DENOMINATOR).then_some(total)
    }

    /// **One fee shared out by the rates**: the platform's and the
    /// creator's each `⌊fee · rate / total⌋`, and the protocol's what is
    /// left. All of it the protocol's at a total of zero.
    pub fn split(&self, fee: u64) -> Option<Shares> {
        let total = self.total()?;
        if total == 0 {
            return Some(Shares {
                protocol: fee,
                platform: 0,
                creator: 0,
            });
        }
        let share = |rate: u64| -> Option<u64> {
            u64::try_from(u128::from(fee) * u128::from(rate) / u128::from(total)).ok()
        };
        let (platform, creator) = (share(self.platform)?, share(self.creator)?);
        Some(Shares {
            protocol: fee.checked_sub(platform)?.checked_sub(creator)?,
            platform,
            creator,
        })
    }
}

/// `⌈amount · rate / 10⁶⌉`: the fee charged on `amount`.
fn fee_of(amount: u128, total: u64) -> Option<u128> {
    Some(
        amount
            .checked_mul(u128::from(total))?
            .div_ceil(u128::from(FEE_RATE_DENOMINATOR)),
    )
}

/// `⌈net · 10⁶ / (10⁶ − rate)⌉`: what leaves `net` once the fee is taken
/// off it.
fn before_fee(net: u128, total: u64) -> Option<u128> {
    let kept = FEE_RATE_DENOMINATOR
        .checked_sub(total)
        .filter(|k| *k != 0)?;
    Some(
        net.checked_mul(u128::from(FEE_RATE_DENOMINATOR))?
            .div_ceil(u128::from(kept)),
    )
}

/// The reserves a constant-product curve prices on, and what it can sell
/// and buy back.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Curve {
    pub virtual_base: u64,
    pub virtual_quote: u64,
    pub real_base: u64,
    pub real_quote: u64,
    pub total_base_sell: u64,
}

/// A swap priced, at the curve's vaults: what the vault of the input
/// receives, what leaves the vault of the output to the trader, and the
/// one fee, in the quote.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Priced {
    pub taken: u64,
    pub sent: u64,
    pub fee: u64,
}

impl Curve {
    /// The curve of a pool's account.
    pub const fn of(state: &PoolState) -> Curve {
        Curve {
            virtual_base: state.virtual_base,
            virtual_quote: state.virtual_quote,
            real_base: state.real_base,
            real_quote: state.real_quote,
            total_base_sell: state.total_base_sell,
        }
    }

    /// `(quote, base)`: `virtual_quote + real_quote` and `virtual_base −
    /// real_base`. `None` where either is zero or the coin's side is below
    /// zero.
    pub fn reserves(&self) -> Option<(u128, u128)> {
        let quote = u128::from(self.virtual_quote) + u128::from(self.real_quote);
        let base = u128::from(self.virtual_base.checked_sub(self.real_base)?);
        (quote != 0 && base != 0).then_some((quote, base))
    }

    /// What the curve still sells: `total_base_sell − real_base`.
    pub fn left(&self) -> Option<u64> {
        self.total_base_sell.checked_sub(self.real_base)
    }

    /// **A buy that takes all of `arrived`**. `None` for a partial fill
    /// (which does not take the pinned input) or where nothing comes out.
    pub fn buy_exact_in(&self, rates: &Rates, arrived: u64) -> Option<Priced> {
        self.buy_with_budget(rates, arrived)
            .filter(|priced| priced.taken == arrived)
    }

    /// **A buy of up to `arrived` quote atoms**: the fee off it, then the
    /// coin the rest buys. If this would take more than the curve has left,
    /// the program takes only the cost of the remainder.
    pub fn buy_with_budget(&self, rates: &Rates, arrived: u64) -> Option<Priced> {
        let (quote, base) = self.reserves()?;
        let total = rates.total()?;
        let fee = fee_of(u128::from(arrived), total)?;
        let net = u128::from(arrived).checked_sub(fee)?;
        let out = net.checked_mul(base)? / quote.checked_add(net)?;
        let left = self.left()?;
        if out > u128::from(left) {
            return self
                .buy_exact_out(rates, left)
                .filter(|all| all.taken <= arrived);
        }
        if out == 0 {
            return None;
        }
        Some(Priced {
            taken: arrived,
            sent: u64::try_from(out).ok()?,
            fee: u64::try_from(fee).ok()?,
        })
    }

    /// **A buy of `out` of the coin from the base vault**: what it costs on
    /// the curve, raised by the fee. `None` for nothing, for more than the
    /// curve has left, and for all of its side.
    pub fn buy_exact_out(&self, rates: &Rates, out: u64) -> Option<Priced> {
        let (quote, base) = self.reserves()?;
        let total = rates.total()?;
        let y = u128::from(out);
        if y == 0 || out > self.left()? || y >= base {
            return None;
        }
        let cost = quote.checked_mul(y)?.div_ceil(base - y);
        let taken = before_fee(cost, total)?;
        Some(Priced {
            taken: u64::try_from(taken).ok()?,
            sent: out,
            fee: u64::try_from(taken.checked_sub(cost)?).ok()?,
        })
    }

    /// **A sale of what reaches the base vault, `arrived`**: the quote it
    /// fetches on the curve, the fee off that. `None` past what the curve
    /// sold, or where nothing is left after the fee.
    pub fn sell_exact_in(&self, rates: &Rates, arrived: u64) -> Option<Priced> {
        let (quote, base) = self.reserves()?;
        let total = rates.total()?;
        if arrived > self.real_base {
            return None;
        }
        let x = u128::from(arrived);
        let gross = x.checked_mul(quote)? / base.checked_add(x)?;
        let fee = fee_of(gross, total)?;
        let sent = gross.checked_sub(fee)?;
        if sent == 0 {
            return None;
        }
        Some(Priced {
            taken: arrived,
            sent: u64::try_from(sent).ok()?,
            fee: u64::try_from(fee).ok()?,
        })
    }

    /// **A sale that pays `out` of the quote from the quote vault**: the
    /// output raised by the fee, and the coin that fetches it on the curve.
    /// `None` for nothing, for more than the curve raised, and for more of
    /// the coin than it sold.
    pub fn sell_exact_out(&self, rates: &Rates, out: u64) -> Option<Priced> {
        let (quote, base) = self.reserves()?;
        let total = rates.total()?;
        if out == 0 {
            return None;
        }
        let gross = before_fee(u128::from(out), total)?;
        if gross > u128::from(self.real_quote) || gross >= quote {
            return None;
        }
        let taken = base.checked_mul(gross)?.div_ceil(quote - gross);
        if taken > u128::from(self.real_base) {
            return None;
        }
        Some(Priced {
            taken: u64::try_from(taken).ok()?,
            sent: out,
            fee: u64::try_from(gross - u128::from(out)).ok()?,
        })
    }

    /// **The curve as a swap leaves it**: a buy adds what it sent to the
    /// coin the curve sold and what it took less the fee to the quote it
    /// raised; a sale takes them away.
    pub fn after(&self, buy: bool, priced: &Priced) -> Option<Curve> {
        let (real_base, real_quote) = if buy {
            (
                self.real_base.checked_add(priced.sent)?,
                self.real_quote
                    .checked_add(priced.taken.checked_sub(priced.fee)?)?,
            )
        } else {
            (
                self.real_base.checked_sub(priced.taken)?,
                self.real_quote
                    .checked_sub(priced.sent.checked_add(priced.fee)?)?,
            )
        };
        Some(Curve {
            real_base,
            real_quote,
            ..*self
        })
    }

    /// Whether the curve as a buy leaves it has sold all it sells.
    pub fn is_complete(&self) -> bool {
        self.real_base >= self.total_base_sell
    }

    /// **`amount` at the curve's price before a swap moves it**, the fees
    /// taken: the coin a quote atom buys is `base · (10⁶ − rate) / (quote ·
    /// 10⁶)`, what [`Curve::buy_exact_in`] pays for an atom as its amount
    /// goes to nothing, and a coin atom fetches `quote · (10⁶ − rate) /
    /// (base · 10⁶)` of the quote.
    ///
    /// - `exact_in`: what `amount` of the input is worth, rounded up;
    /// - otherwise: what `amount` of the output costs, rounded down.
    ///
    /// `buy` says which way. One division of the whole products, in 256
    /// bits, rounded once, [`u64::MAX`] past a u64. `None` where there is
    /// no price: a reserve of zero, a fee of the whole or more; and, for
    /// a buy, a curve with nothing left to sell, and for a sale, one that
    /// sold nothing.
    pub fn at_spot(&self, rates: &Rates, amount: u64, buy: bool, exact_in: bool) -> Option<u64> {
        let (quote, base) = self.reserves()?;
        let kept = u128::from(FEE_RATE_DENOMINATOR - rates.total()?);
        let whole = u128::from(FEE_RATE_DENOMINATOR);
        if (buy && self.left()? == 0) || (!buy && self.real_base == 0) {
            return None;
        }
        // The price of the output in the input, as a fraction.
        let (per_in, per_out) = if buy { (base, quote) } else { (quote, base) };
        let amount = u128::from(amount);
        let (numerator, denominator) = if exact_in {
            (U256::mul3(amount, kept, per_in)?, U256::mul(per_out, whole))
        } else {
            (U256::mul3(amount, whole, per_out)?, U256::mul(per_in, kept))
        };
        let quotient = numerator.div_round(&denominator, exact_in)?;
        Some(
            quotient
                .try_u128()
                .and_then(|q| u64::try_from(q).ok())
                .unwrap_or(u64::MAX),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn curve(vb: u64, vq: u64, rb: u64, rq: u64, sell: u64) -> Curve {
        Curve {
            virtual_base: vb,
            virtual_quote: vq,
            real_base: rb,
            real_quote: rq,
            total_base_sell: sell,
        }
    }

    const fn rates(protocol: u64, platform: u64, creator: u64) -> Rates {
        Rates {
            protocol,
            platform,
            creator,
        }
    }

    /// A buy recorded on chain: 181,736,800 atoms of the quote bought
    /// 937,907,097,021 of the coin, at 2,500 + 10,000 + 5,000, and the
    /// event's three fees sum to the one fee.
    #[test]
    fn a_buy_is_its_trade_event() {
        let c = curve(
            1_066_666_666_666_666,
            28_333_333_333,
            667_764_355_363_718,
            47_430_134_026,
            800_000_000_000_000,
        );
        let r = rates(2_500, 10_000, 5_000);
        let priced = c.buy_exact_in(&r, 181_736_800).unwrap();
        assert_eq!(
            (priced.sent, priced.fee),
            (937_907_097_021, 454_342 + 1_817_368 + 908_684)
        );
        assert_eq!(
            r.split(priced.fee),
            Some(Shares {
                protocol: 454_342,
                platform: 1_817_368,
                creator: 908_684,
            })
        );
    }

    /// A sale recorded on chain, at 2,500 + 12,500: 34,154,363,327,103 of
    /// the coin fetched 1,074,190,721 of the quote, of a gross
    /// 1,090,548,956.
    #[test]
    fn a_sale_is_its_trade_event() {
        let c = curve(
            1_073_025_605_596_382,
            30_000_852_951,
            85_868_230_646_645,
            2_609_634_895,
            800_000_000_000_000,
        );
        let r = rates(2_500, 12_500, 0);
        let priced = c.sell_exact_in(&r, 34_154_363_327_103).unwrap();
        assert_eq!(
            (priced.sent, priced.fee),
            (1_074_190_721, 2_726_373 + 13_631_862)
        );
        // Past what the curve sold, nothing; all of it, something.
        assert_eq!(c.sell_exact_in(&r, 85_868_230_646_646), None);
        assert!(c.sell_exact_in(&r, 85_868_230_646_645).is_some());
    }

    /// A pinned buy recorded on chain, at 2,500 + 10,000: 6,802,028,818,953
    /// of the coin took 303,778,315 of the quote, fees 759,446 and
    /// 3,037,783.
    #[test]
    fn a_pinned_buy_is_its_trade_event() {
        let c = curve(
            1_073_025_605_596_382,
            30_000_852_951,
            215_251_459_463_329,
            7_528_470_535,
            793_100_000_000_000,
        );
        let r = rates(2_500, 10_000, 0);
        let priced = c.buy_exact_out(&r, 6_802_028_818_953).unwrap();
        assert_eq!(
            (priced.taken, priced.fee),
            (303_778_315, 759_446 + 3_037_783)
        );
        assert_eq!(
            r.split(priced.fee).map(|s| (s.protocol, s.platform)),
            Some((759_446, 3_037_783))
        );
        // What the input pinned buys is at least as much.
        assert!(c.buy_exact_in(&r, 303_778_315).unwrap().sent >= 6_802_028_818_953);
    }

    /// The buy that completed a curve recorded on chain: the last
    /// 973,386,179,156 of the coin cost 21,014,955 of the quote. Any
    /// input that would buy more is one the program fills in part.
    #[test]
    fn the_last_coin_of_a_curve_is_its_trade_event() {
        let c = curve(
            1_073_025_605_637_830,
            1_562_295_216,
            792_126_613_820_844,
            4_405_625_077,
            793_100_000_000_000,
        );
        let r = rates(2_500, 10_000, 0);
        assert_eq!(c.left(), Some(973_386_179_156));
        let last = c.buy_exact_out(&r, 973_386_179_156).unwrap();
        assert_eq!((last.taken, last.fee), (21_014_955, 52_538 + 210_149));
        assert_eq!(c.buy_exact_out(&r, 973_386_179_157), None);
        assert_eq!(c.buy_exact_in(&r, 21_129_804), None);
        assert_eq!(c.buy_with_budget(&r, 21_129_804), Some(last));
        let after = c.after(true, &last).unwrap();
        assert!(after.is_complete());
        assert!(!c.is_complete());
        assert_eq!(after.buy_exact_in(&r, 1_000_000), None);
        assert_eq!(after.at_spot(&r, 1_000_000, true, true), None);
    }

    /// A pinned sale pays at least what it was asked, and a sale of a
    /// thousand atoms less of the coin pays less.
    #[test]
    fn a_pinned_sale_inverts_the_sale() {
        let c = curve(
            1_073_025_605_596_382,
            30_000_852_951,
            85_868_230_646_645,
            2_609_634_895,
            800_000_000_000_000,
        );
        let r = rates(2_500, 12_500, 0);
        for want in [1_000_000u64, 1_074_190_721, 2_000_000_000] {
            let priced = c.sell_exact_out(&r, want).unwrap();
            assert!(
                c.sell_exact_in(&r, priced.taken).unwrap().sent >= want,
                "{want}"
            );
            assert!(
                c.sell_exact_in(&r, priced.taken - 1_000).unwrap().sent < want,
                "{want}"
            );
        }
        // More than the curve raised.
        assert_eq!(c.sell_exact_out(&r, 2_609_634_895), None);
    }

    /// One ceiling of the whole fee, and the shares out of it rounded
    /// down: the protocol's takes what they leave.
    #[test]
    fn the_fee_is_one_ceiling_shared_out() {
        let r = rates(2_500, 7_500, 500);
        assert_eq!(r.total(), Some(10_500));
        assert_eq!(fee_of(1, 10_500), Some(1));
        assert_eq!(fee_of(1_000_000, 10_500), Some(10_500));
        assert_eq!(fee_of(1_000_001, 10_500), Some(10_501));
        let s = r.split(10_501).unwrap();
        assert_eq!(s.platform, 10_501 * 7_500 / 10_500);
        assert_eq!(s.creator, 10_501 * 500 / 10_500);
        assert_eq!(s.protocol + s.platform + s.creator, 10_501);
        // No fee at all is all the protocol's, of nothing.
        assert_eq!(
            rates(0, 0, 0).split(0),
            Some(Shares {
                protocol: 0,
                platform: 0,
                creator: 0
            })
        );
        // At the whole or past it, no rate.
        assert_eq!(rates(500_000, 500_000, 0).total(), None);
        assert_eq!(rates(u64::MAX, 1, 0).total(), None);
        assert_eq!(rates(999_999, 0, 0).total(), Some(999_999));
    }

    /// The price of an atom, and the swaps around it: no swap pays more
    /// than an amount is worth at it, nor takes less than an output costs
    /// at it, and small swaps come to it.
    #[test]
    fn a_swap_comes_to_the_price_as_it_shrinks() {
        let c = curve(
            1_073_025_605_596_382,
            30_000_852_951,
            85_868_230_646_645,
            2_609_634_895,
            800_000_000_000_000,
        );
        let r = rates(2_500, 7_500, 500);
        for amount in [10_000u64, 1_000_000, 100_000_000] {
            let worth = c.at_spot(&r, amount, true, true).unwrap();
            let paid = c.buy_exact_in(&r, amount).unwrap().sent;
            assert!(paid <= worth, "{amount}");
            let cost = c.at_spot(&r, paid, true, false).unwrap();
            assert!(cost <= c.buy_exact_out(&r, paid).unwrap().taken, "{amount}");
        }
        for amount in [1_000_000_000u64, 1_000_000_000_000] {
            let worth = c.at_spot(&r, amount, false, true).unwrap();
            let paid = c.sell_exact_in(&r, amount).unwrap().sent;
            assert!(paid <= worth, "{amount}");
            let cost = c.at_spot(&r, paid, false, false).unwrap();
            assert!(
                cost <= c.sell_exact_out(&r, paid).unwrap().taken,
                "{amount}"
            );
        }
        // A curve that sold nothing has no price to sell at.
        let fresh = curve(
            1_073_025_605_596_382,
            30_000_852_951,
            0,
            0,
            800_000_000_000_000,
        );
        assert_eq!(fresh.at_spot(&r, 1_000, false, true), None);
        assert!(fresh.at_spot(&r, 1_000, true, true).is_some());
        // Past a u64, the most there is.
        assert_eq!(c.at_spot(&r, u64::MAX, false, false), Some(u64::MAX));
    }

    /// Nothing panics, and nothing comes out of a curve that has no side
    /// to price on.
    #[test]
    fn a_curve_with_no_side_prices_nothing() {
        let r = rates(2_500, 0, 0);
        for c in [
            curve(0, 1, 0, 0, 10),
            curve(1, 0, 0, 0, 10),
            curve(5, 5, 6, 0, 10),
            curve(u64::MAX, u64::MAX, 0, u64::MAX, u64::MAX),
        ] {
            for amount in [0u64, 1, 1_000, u64::MAX] {
                let _ = c.buy_exact_in(&r, amount);
                let _ = c.buy_exact_out(&r, amount);
                let _ = c.sell_exact_in(&r, amount);
                let _ = c.sell_exact_out(&r, amount);
                let _ = c.at_spot(&r, amount, true, true);
                let _ = c.at_spot(&r, amount, false, false);
            }
        }
        assert_eq!(curve(0, 1, 0, 0, 10).reserves(), None);
        assert_eq!(curve(5, 5, 6, 0, 10).reserves(), None);
    }
}
