//! **What a trade on a curve pays**: the program's arithmetic, on numbers.
//!
//! A curve's price lives in its lamports alone. With `k` the product of its
//! two virtual reserves and `X` its virtual lamports plus the lamports it
//! holds, the tokens it holds are `⌊k / X⌋`, and a trade moves `X`:
//!
//! - a buy of `L` lamports pays a fee of `⌊L · f / 10⁴⌋` into the fee vault,
//!   and the rest, `n`, buys `B − ⌊k / (X + n)⌋` tokens, `B` the tokens the
//!   curve is priced as holding: under the first formula (`damping_term`
//!   30) `⌊k / X⌋`, under the second (31) the tokens its account says it
//!   holds, which the floors of earlier trades leave a few atoms under
//!   `⌊k / X⌋` on a curve that has traded. Past the
//!   lamports left to the curve's graduation target the program takes only
//!   those, `n = target − held`, and their fee, `⌊n · f / (10⁴ − f)⌋`: the
//!   rest of the amount stays with the trader;
//! - a sale of `T` tokens is paid `X − ⌊k / (S + T)⌋` lamports, `S` the
//!   tokens the curve holds plus what its virtual tokens add to the billion
//!   it started with (its virtual tokens less the tokens it sold), of which
//!   the fee, `⌊g · f / 10⁴⌋` of that gross `g`, goes to the fee vault. A
//!   sale paid nothing is refused (`AmountOutTooLow`).
//!
//! The second formula's virtual tokens are the billion, so a sale's `S` is
//! the tokens held. Measured on the program in the conformance bench, both
//! ways, every case. Nothing here reads an account.

use dad_num::U256;

/// The basis points of a whole.
pub const BPS: u128 = 10_000;

/// The tokens every curve starts with: a billion, of nine decimals.
pub const SUPPLY: u128 = 1_000_000_000_000_000_000;

/// **A curve, as a trade prices it.**
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Curve {
    /// The product of the two virtual reserves.
    pub k: u128,
    /// The virtual lamports and the lamports held.
    pub x: u128,
    /// The tokens a buy is priced from: `⌊k / X⌋` under the first formula,
    /// those held under the second.
    pub b: u128,
    /// The tokens a sale is priced from: those held, and the virtual
    /// tokens over the billion the curve started with.
    pub s: u128,
    /// The lamports held.
    pub sol_reserves: u64,
    /// The lamports at which the curve stops selling.
    pub graduation_target: u64,
    /// The fee, in basis points of a trade's lamports.
    pub fee_bps: u16,
}

/// What a trade pays, and its fee.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Trade {
    /// What the trader receives: tokens on a buy, lamports on a sale.
    pub amount: u64,
    /// What leaves the trader: at most the amount asked, less where a buy
    /// fills the curve.
    pub takes: u64,
    /// The fee, in lamports.
    pub fee: u64,
}

impl Curve {
    /// The curve of its formula, two virtual reserves, the lamports and
    /// tokens it holds, its target and its fee. `None` for a formula the
    /// program has not written (a `damping_term` other than 30 or 31), a fee
    /// of the whole trade or more, a curve with no virtual lamports, or
    /// virtual tokens under the billion it started with.
    pub fn new(
        damping_term: u8,
        virtual_sol: u64,
        virtual_token: u64,
        sol_reserves: u64,
        token_reserves: u64,
        graduation_target: u64,
        fee_bps: u8,
    ) -> Option<Curve> {
        if u128::from(fee_bps) >= BPS || virtual_sol == 0 {
            return None;
        }
        let over = u128::from(virtual_token).checked_sub(SUPPLY)?;
        let k = u128::from(virtual_sol) * u128::from(virtual_token);
        let x = u128::from(virtual_sol) + u128::from(sol_reserves);
        let b = match damping_term {
            30 => k / x,
            31 => u128::from(token_reserves),
            _ => return None,
        };
        Some(Curve {
            k,
            x,
            b,
            s: u128::from(token_reserves) + over,
            sol_reserves,
            graduation_target,
            fee_bps: u16::from(fee_bps),
        })
    }

    /// The lamports a buy can still put in before the curve's target.
    pub const fn room(&self) -> u64 {
        self.graduation_target.saturating_sub(self.sol_reserves)
    }

    /// **A buy of `lamports`**: the tokens it pays, what it takes and its
    /// fee. `None` for a curve with no room left, or a buy that pays no
    /// token.
    pub fn buy(&self, lamports: u64) -> Option<Trade> {
        let fee_bps = u128::from(self.fee_bps);
        let room = u128::from(self.room());
        if room == 0 {
            return None;
        }
        let amount = u128::from(lamports);
        let fee = amount * fee_bps / BPS;
        let mut net = amount - fee;
        let (mut takes, mut fee) = (amount, fee);
        if net > room {
            // The curve fills: the program takes what fills it, and that
            // net's fee, grossed up as it is.
            net = room;
            fee = net * fee_bps / (BPS - fee_bps);
            takes = net + fee;
        }
        let out = self.b.checked_sub(self.k / self.x.checked_add(net)?)?;
        if out == 0 {
            return None;
        }
        Some(Trade {
            amount: u64::try_from(out).ok()?,
            takes: u64::try_from(takes).ok()?,
            fee: u64::try_from(fee).ok()?,
        })
    }

    /// **A sale of `tokens`**: the lamports it pays and its fee. `None` for
    /// a sale the curve's lamports do not cover.
    pub fn sell(&self, tokens: u64) -> Option<Trade> {
        let after = self.s.checked_add(u128::from(tokens))?;
        let gross = self.x.checked_sub(self.k.checked_div(after)?)?;
        if gross == 0 || gross > u128::from(self.sol_reserves) {
            return None;
        }
        let fee = gross * u128::from(self.fee_bps) / BPS;
        Some(Trade {
            amount: u64::try_from(gross - fee).ok()?,
            takes: tokens,
            fee: u64::try_from(fee).ok()?,
        })
    }

    /// **The rate before a trade moves the curve**, the fee taken or not:
    /// `(numerator, denominator)`, output over input. Tokens a lamport,
    /// `k / X²`; lamports a token, `k / S²` with `S` the tokens a sale is
    /// priced from. `None` for a curve that holds no token.
    pub fn rate(&self, buy: bool, with_fee: bool) -> Option<(U256, U256)> {
        let keep = if with_fee {
            BPS - u128::from(self.fee_bps)
        } else {
            BPS
        };
        let over = if buy { self.x } else { self.s };
        if over == 0 {
            return None;
        }
        Some((U256::mul(self.k, keep), U256::mul(over, over).scale(BPS)?))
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

    /// Coin `1hcy…boop`'s curve (selector 31) as mainnet held it, with
    /// trades the program paid on it, run by `simulateTransaction`.
    fn curve_31() -> Curve {
        Curve::new(
            31,
            29_731_395_800,
            1_000_000_000_000_000_000,
            400_485_721,
            986_708_904_297_234_575,
            86_000_000_000,
            100,
        )
        .unwrap()
    }

    /// Coin `E2W3…boop`'s curve (selector 30), the same way.
    fn curve_30() -> Curve {
        Curve::new(
            30,
            30_000_000_000,
            1_002_320_930_000_000_000,
            1_720_118_280,
            945_646_149_893_929_132,
            86_000_000_000,
            100,
        )
        .unwrap()
    }

    #[test]
    fn a_buy_is_paid_what_the_program_paid() {
        let c = curve_31();
        for (lamports, tokens, fee) in [
            (1_000, 32_418_877_742, 10),
            (1_001, 32_451_624_082, 10),
            (1_003, 32_517_116_762, 10),
            (1_010, 32_746_341_142, 10),
        ] {
            let t = c.buy(lamports).unwrap();
            assert_eq!(
                (t.amount, t.takes, t.fee),
                (tokens, lamports, fee),
                "{lamports}"
            );
        }
        let c = curve_30();
        for (lamports, tokens) in [(1_000, 29_586_503_163), (1_001, 29_616_388_518)] {
            assert_eq!(c.buy(lamports).unwrap().amount, tokens, "{lamports}");
        }
    }

    /// Past the target the program takes what fills the curve and its fee:
    /// 84,279,881,720 lamports and 851,311,936 of fee, however much more is
    /// asked.
    #[test]
    fn a_buy_past_the_target_takes_what_fills_the_curve() {
        let c = curve_30();
        for lamports in [86_000_000_000, 90_000_000_000, 200_000_000_000] {
            let t = c.buy(lamports).unwrap();
            assert_eq!(
                (t.amount, t.takes, t.fee),
                (
                    688_746_149_728_399_237,
                    84_279_881_720 + 851_311_936,
                    851_311_936
                )
            );
        }
        let t = c.buy(85_000_000_000).unwrap();
        assert_eq!((t.amount, t.fee), (688_455_582_490_093_377, 850_000_000));
    }

    #[test]
    fn a_sale_is_paid_what_the_program_paid() {
        let c = curve_31();
        for (tokens, lamports, fee) in [
            (1_000_000, 1, 0),
            (123_456_789, 4, 0),
            (100_000_000_000, 3_024, 30),
            (13_291_095_702_764_713, 396_480_864, 4_004_857),
        ] {
            let t = c.sell(tokens).unwrap();
            assert_eq!((t.amount, t.fee), (lamports, fee), "{tokens}");
        }
        let c = curve_30();
        for (tokens, lamports, fee) in [
            (1_000_000_000, 34, 0),
            (10_000_000_000_000, 334_609 - 3_346, 3_346),
            (28_029_673_252_032_347, 910_970_808 - 9_109_708, 9_109_708),
            (6_883_899, 1, 0),
        ] {
            let t = c.sell(tokens).unwrap();
            assert_eq!((t.amount, t.fee), (lamports, fee), "{tokens}");
        }
        // Under 6,883,899 tokens the first formula's sale is paid nothing,
        // and the program refuses it.
        for tokens in [1, 1_000_000, 6_883_898] {
            assert_eq!(c.sell(tokens), None, "{tokens}");
        }
    }

    /// One token sold is a lamport: the floor of the curve's lamports
    /// after the sale leaves one.
    #[test]
    fn the_least_sale_is_paid_a_lamport() {
        assert_eq!(curve_31().sell(1).map(|t| t.amount), Some(1));
    }

    #[test]
    fn a_full_curve_takes_no_buy() {
        let billion = SUPPLY as u64;
        let c = Curve::new(
            31,
            30_000_000_000,
            billion,
            86_000_000_000,
            1,
            86_000_000_000,
            100,
        )
        .unwrap();
        assert_eq!(c.buy(1_000), None);
        assert_eq!(
            Curve::new(31, 1, billion, 0, 0, 1, 100).unwrap().sell(0),
            None
        );
        assert_eq!(
            Curve::new(31, 1, billion, 0, 0, 1, 255).map(|c| c.fee_bps),
            Some(255)
        );
        assert_eq!(Curve::new(31, 0, billion, 0, 0, 1, 100), None);
        // Virtual tokens under the billion are no curve the program writes,
        // nor is a formula other than its two.
        assert_eq!(Curve::new(31, 1, billion - 1, 0, 0, 1, 100), None);
        assert_eq!(Curve::new(29, 1, billion, 0, 0, 1, 100), None);
    }

    /// The deep case's curve (selector 31, `58rU…`), which has traded: the
    /// tokens it holds are 552,731 under `⌊k / X⌋`, and a buy is priced from
    /// them.
    #[test]
    fn a_second_formula_buy_is_priced_from_the_tokens_held() {
        let c = Curve::new(
            31,
            29_731_395_800,
            SUPPLY as u64,
            24_257_801_316,
            550_691_571_428_445_883,
            86_000_000_000,
            100,
        )
        .unwrap();
        for (lamports, tokens) in [
            (1_000, 10_097_479_372),
            (100_000, 1_009_800_824_459),
            (1_000_000_000, 9_916_198_931_280_150),
        ] {
            assert_eq!(
                c.buy(lamports).map(|t| t.amount),
                Some(tokens),
                "{lamports}"
            );
        }
    }
}
