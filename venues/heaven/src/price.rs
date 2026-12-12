//! **What a swap pays**, on numbers: the market cap a pool's fees are
//! chosen by, the rate of each group of fees at it, and the constant
//! product of the pool's two reserves.
//!
//! # The market cap
//!
//! The program counts a pool's market cap in whole dollars, in floating
//! point, from the reserves before the swap, the coin's supply and the
//! feed's latest price of SOL:
//!
//! ```text
//! ⌊ ((quote / 10^dq) · (answer / 10^df)) / (base / 10^db) · (supply / 10^db) ⌋
//! ```
//!
//! each number an `f64` rounded to nearest, each power of ten a `u64`
//! first (so a number of decimals past 19 fails the swap), each operation
//! in that order, and the last cut toward zero to a `u64`. The order is
//! the program's, found on the bench: of the ways of writing the same
//! product, it alone agreed with the program on 240 market caps written
//! within a part in 10⁸ of a whole dollar, either side of it, where the
//! exact quotient floored disagreed on 21 of 120. An IEEE `f64` operation
//! is rounded one way on every machine, the program's and this one.
//!
//! # The fees
//!
//! Five groups of up to four tiers. A group's rate is that of the first
//! of its counted tiers whose cap is at least the market cap, and nothing
//! where none is; the program fails a swap whose group counts more than
//! four tiers and is asked past the fourth. Groups 0, 1, 2 and 4 are
//! charged, each rounded down on its own. Group 3 is the protocol's share
//! of the creator's fee, already charged: it moves nothing a swap pays,
//! and is read for the count alone.
//!
//! In SOL ([`Terms::in_coin`] false), the fees come from what a buy gives
//! before its curve and from what a sale's curve gives after it. In the
//! coin, from what a buy's curve gives (the vault keeps them, out of the
//! reserve) and from what reaches the vault of a sale before its curve;
//! and each group charges its first counted tier, the program counting
//! the market cap as nothing.
//!
//! # The curve
//!
//! A constant product, rounded down: a buy's curve gives `n · B / (Q +
//! n)` for what is left of its input, `n`, a sale's `a · Q / (B + a)` for
//! its input `a`.
//!
//! # What a transfer of the coin withholds
//!
//! On a Pro pool the program takes back nothing of what a coin under
//! Token-2022 withholds on a transfer ([`Terms::withheld`]): a buy pays
//! the trader what the vault sends less what that transfer withholds, and
//! a sale prices what reaches the vault, the input less what its transfer
//! withholds. A standard pool's program takes it back in the same
//! instruction, and the trader gives and receives the curve's amounts.

use dad_num::rate::at_ratio;
use dad_num::U256;
use dad_token::fee::TransferFee;
use dad_venue::Refusal;

use crate::accounts::{Groups, TIERS};

/// The whole of a rate, in basis points.
pub const BPS: u64 = 10_000;

/// The groups a swap is charged by: all but the protocol's share of the
/// creator's fee.
pub const CHARGED: [usize; 4] = [0, 1, 2, 4];

/// The most decimals the program raises ten to: past it the power is no
/// `u64`, and the swap fails.
pub const MOST_DECIMALS: u8 = 19;

const COUNTED_PAST_THE_TIERS: Refusal =
    Refusal::Degenerate("a group of fees counts more tiers than it has, and is asked past them");

/// `10^decimals` as the program writes it: a `u64`, then an `f64`, which
/// is exact up to 10¹⁹.
fn power_of_ten(decimals: u8) -> Option<f64> {
    if decimals > MOST_DECIMALS {
        return None;
    }
    // Exact: 10¹⁹ is under 2⁶⁴, and 5¹⁹ under 2⁵³.
    Some(10u64.checked_pow(u32::from(decimals))? as f64)
}

/// The numbers a market cap is counted from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MarketCap {
    pub quote_reserve: u64,
    pub base_reserve: u64,
    pub supply: u64,
    /// The feed's latest answer, above zero.
    pub answer: i128,
    pub quote_decimals: u8,
    pub base_decimals: u8,
    pub feed_decimals: u8,
}

impl MarketCap {
    /// **The market cap in whole dollars, as the program counts it.**
    /// `None` where the program fails the swap: a number of decimals past
    /// [`MOST_DECIMALS`].
    pub fn dollars(&self) -> Option<u64> {
        let quote = self.quote_reserve as f64 / power_of_ten(self.quote_decimals)?;
        let price = self.answer as f64 / power_of_ten(self.feed_decimals)?;
        let base = self.base_reserve as f64 / power_of_ten(self.base_decimals)?;
        let supply = self.supply as f64 / power_of_ten(self.base_decimals)?;
        // `as` cuts toward zero and saturates: what the program does.
        Some((quote * price / base * supply) as u64)
    }
}

/// **A group's rate at a market cap**, the way a swap goes: the first of
/// its counted tiers whose cap is at least `dollars`, nothing where none
/// is. The program fails where it is asked past the fourth tier.
pub fn bps(group: &crate::accounts::Group, dollars: u64, buy: bool) -> Result<u32, Refusal> {
    let mut i = 0u64;
    while i < group.count {
        let tier = usize::try_from(i)
            .ok()
            .filter(|&i| i < TIERS)
            .and_then(|i| group.tiers.get(i))
            .ok_or(COUNTED_PAST_THE_TIERS)?;
        if dollars <= tier.cap {
            return Ok(if buy { tier.buy_bps } else { tier.sell_bps });
        }
        i += 1;
    }
    Ok(0)
}

/// **The rates a swap is charged**, of the groups [`CHARGED`], at a market
/// cap, the way it goes. The uncharged group is asked too: the program
/// fails a swap where it counts past its tiers.
pub fn rates(groups: &Groups, dollars: u64, buy: bool) -> Result<Rates, Refusal> {
    let mut charged = [0u32; 4];
    for (g, group) in groups.iter().enumerate() {
        let bps = bps(group, dollars, buy)?;
        if let Some(at) = CHARGED.iter().position(|&c| c == g) {
            charged[at] = bps;
        }
    }
    Ok(Rates { bps: charged })
}

/// **The rates of the four charged groups**, in basis points.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rates {
    pub bps: [u32; 4],
}

impl Rates {
    /// The fee of `amount`: each group's rate of it, rounded down, added.
    pub fn fee(&self, amount: u64) -> u64 {
        // Each part is at most `amount · 2³² / 10⁴`: four fit a u128, and
        // each is under `amount · 429,497`.
        let total: u128 = self
            .bps
            .iter()
            .map(|&bps| u128::from(amount) * u128::from(bps) / u128::from(BPS))
            .sum();
        u64::try_from(total).unwrap_or(u64::MAX)
    }

    /// The rates added: what the share of a swap is, its roundings left
    /// out.
    pub fn total(&self) -> u64 {
        self.bps.iter().map(|&bps| u64::from(bps)).sum()
    }

    /// The groups that take a part of every swap: those with a rate.
    pub fn charging(&self) -> u64 {
        self.bps.iter().filter(|&&bps| bps > 0).count() as u64
    }
}

/// **What a swap is charged, and what a transfer of the coin withholds
/// from the trader.**
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Terms {
    /// The rates of the charged groups.
    pub rates: Rates,
    /// The fees are taken in the coin, not in SOL.
    pub in_coin: bool,
    /// The schedule in force of what a transfer of the coin withholds,
    /// where the trader bears it: a Pro pool's coin under Token-2022 with
    /// a transfer fee. `None` where nothing is withheld, or where the
    /// program takes it back.
    pub withheld: Option<TransferFee>,
}

impl Terms {
    /// What is left of a transfer of `amount` of the coin. `None` where
    /// the token program has no answer.
    pub fn left(&self, amount: u64) -> Option<u64> {
        match &self.withheld {
            Some(fee) => amount.checked_sub(fee.fee(amount)?),
            None => Some(amount),
        }
    }
}

/// A swap, priced whole.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Swap {
    /// What the trader receives.
    pub output: u64,
    /// What the venue charged: in lamports, or in atoms of the coin where
    /// it takes its fees in the coin.
    pub fee: u64,
    /// What enters the curve (a buy) or leaves it (a sale), in lamports:
    /// what the config's count of SOL moves by.
    pub sol_on_curve: u64,
    /// What the vault the swap pays out of sends: the coin's on a buy,
    /// SOL's on a sale.
    pub from_vault: u64,
}

/// **A buy of `amount` lamports**: in SOL, the fee from the input and
/// the curve on what is left; in the coin, the curve on the input and the
/// fee from what it gives. The trader is paid what the coin's vault sends
/// less what its transfer withholds. `None` where the program fails it:
/// fees past the amount, a reserve past a `u64`.
pub fn buy(amount: u64, base: u64, quote: u64, terms: &Terms) -> Option<Swap> {
    let sol_fee = if terms.in_coin {
        0
    } else {
        terms.rates.fee(amount)
    };
    let net = amount.checked_sub(sol_fee)?;
    quote.checked_add(net)?;
    let gross = u128::from(net) * u128::from(base) / (u128::from(quote) + u128::from(net));
    // Under `base`: a u64.
    let gross = u64::try_from(gross).ok()?;
    let coin_fee = if terms.in_coin {
        terms.rates.fee(gross)
    } else {
        0
    };
    let sent = gross.checked_sub(coin_fee)?;
    Some(Swap {
        output: terms.left(sent)?,
        // One of the two is nothing.
        fee: sol_fee.max(coin_fee),
        sol_on_curve: net,
        from_vault: sent,
    })
}

/// **A sale of `amount` of the coin**: in SOL, the curve on what reaches
/// the vault and the fee from what it gives; in the coin, the fee from
/// what reaches the vault and the curve on what is left. `None` where the
/// program fails it: fees past the amount, a reserve past a `u64`, a
/// curve that gives nothing to price from.
pub fn sell(amount: u64, base: u64, quote: u64, terms: &Terms) -> Option<Swap> {
    let arrived = terms.left(amount)?;
    let coin_fee = if terms.in_coin {
        terms.rates.fee(arrived)
    } else {
        0
    };
    let net = arrived.checked_sub(coin_fee)?;
    let pool = u128::from(base) + u128::from(net);
    if u64::try_from(pool).is_err() || pool == 0 {
        return None;
    }
    // Under `quote`: a u64.
    let gross = u64::try_from(u128::from(net) * u128::from(quote) / pool).ok()?;
    let sol_fee = if terms.in_coin {
        0
    } else {
        terms.rates.fee(gross)
    };
    let output = gross.checked_sub(sol_fee)?;
    Some(Swap {
        output,
        // One of the two is nothing.
        fee: sol_fee.max(coin_fee),
        sol_on_curve: gross,
        from_vault: output,
    })
}

/// **What `amount` is worth at the pool's price before a swap moves it**
/// ([`dad_venue::Pool::at_spot`]): the reserves' ratio, the rates of the
/// charged groups as a share of the swap, their roundings left out.
///
/// - a buy: `amount` lamports buy `amount · (10⁴ − r) · B / (10⁴ · Q)`;
/// - a sale: `amount` of the coin pays `amount · Q · (10⁴ − r) / (10⁴ ·
///   B)`;
///
/// rounded up for an amount of the input, and for an amount of the
/// output (`exact_in` false) the inverse rounded down. `None` where there
/// is no rate: a reserve of nothing, or rates of the whole.
pub fn at_spot(
    amount: u64,
    base: u64,
    quote: u64,
    rates: &Rates,
    buy: bool,
    exact_in: bool,
) -> Option<u64> {
    let kept = BPS.checked_sub(rates.total()).filter(|&kept| kept > 0)?;
    if base == 0 || quote == 0 {
        return None;
    }
    let (amount, base, quote) = (u128::from(amount), u128::from(base), u128::from(quote));
    let (kept, whole) = (u128::from(kept), u128::from(BPS));
    match (buy, exact_in) {
        (true, true) => at_ratio(amount * kept, base, quote, whole, true),
        (true, false) => at_ratio(amount * whole, quote, base, kept, false),
        (false, true) => at_ratio(amount * kept, quote, base, whole, true),
        (false, false) => at_ratio(amount * whole, base, quote, kept, false),
    }
}

/// **The small-trade bound** ([`dad_venue::Pool::small_trade_bound`]):
/// the most a swap is paid over its answer ([`at_spot`]), `answer` here,
/// for the floors of its fees, `k` the charged groups with a rate.
/// `entering` is what the fees and the curve are worked from: a buy's
/// lamports, what reaches the coin's vault of a sale. Each floor leaves
/// under an atom of the fee's mint uncharged:
///
/// - **where the fees come off the side that enters** (SOL's of a buy,
///   the coin's of a sale), what they leave of it is known at the amount,
///   `Σ (entering · rᵢ) mod 10⁴` ten-thousandths of an atom: the bound is
///   what the curve's rate makes of what the fees as charged leave,
///   `⌈(entering − fee) · rate⌉`, of a buy's coin what its transfer
///   leaves, over the answer. Nothing where the curve's slope covers
///   those parts, at the amount: with `x` what enters, `n = x − fee` what
///   the fees leave and `R` the reserve it enters, `(10⁴ · n − (10⁴ − r) ·
///   x) · R ≤ (10⁴ − r) · x · n`;
/// - **where they come off the side that leaves** (SOL's of a sale, the
///   coin's of a buy), what they are taken on is what the curve gives,
///   and the bound is under an atom of that side for each group: `k − 1`
///   atoms. Nothing where the curve's slope covers `k` atoms:
///   `k · B · (B + x) ≤ (1 − f) · Q · x²` on a sale,
///   `k · Q · (Q + x) ≤ (1 − f) · B · x²` on a buy, `f` the fees' share.
///
/// With no group charging, nothing.
pub fn small_trade_bound(
    entering: u64,
    answer: u64,
    base: u64,
    quote: u64,
    terms: &Terms,
    buy: bool,
) -> u64 {
    let rates = &terms.rates;
    let k = u128::from(rates.charging());
    let Some(kept) = BPS.checked_sub(rates.total()).filter(|&kept| kept > 0) else {
        return 0;
    };
    if k == 0 || base == 0 || quote == 0 || answer == u64::MAX {
        return 0;
    }
    let (x, b, q) = (u128::from(entering), u128::from(base), u128::from(quote));
    let (kept, whole) = (u128::from(kept), u128::from(BPS));
    let at_most =
        |lhs: Option<U256>, rhs: Option<U256>| matches!((lhs, rhs), (Some(l), Some(r)) if l <= r);
    if terms.in_coin != buy {
        // The fees come off what enters: SOL before a buy's curve, the
        // coin before a sale's. What they leave of it, as charged.
        let net = u128::from(entering.saturating_sub(rates.fee(entering)));
        // Over the fraction, in ten-thousandths of an atom; none where
        // the floors leave nothing.
        let Some(over) = (net * whole)
            .checked_sub(x * kept)
            .filter(|over| *over != 0)
        else {
            return 0;
        };
        let reserve = if buy { q } else { b };
        if at_most(
            Some(U256::mul(over, reserve)),
            Some(U256::mul(x * kept, net)),
        ) {
            return 0;
        }
        // What the curve's rate makes of it, rounded up as the answer is.
        let (n, d) = if buy { (b, q) } else { (q, b) };
        let Some(charged) = at_ratio(net, n, d, 1, true) else {
            return 0;
        };
        let charged = if buy {
            terms.left(charged).unwrap_or(0)
        } else {
            charged
        };
        return charged.saturating_sub(answer);
    }
    // The fees come off what leaves: under an atom of it a group.
    let covered = if buy {
        at_most(
            U256::mul(q, q + x).scale(k * whole),
            U256::mul(x, x).scale(kept * b),
        )
    } else {
        at_most(
            U256::mul(b, b + x).scale(k * whole),
            U256::mul(x, x).scale(kept * q),
        )
    };
    if covered {
        0
    } else {
        u64::try_from(k - 1).unwrap_or(u64::MAX)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::accounts::{Group, Tier, GROUPS};

    fn group(tiers: &[(u64, u32, u32)], count: u64) -> Group {
        let mut g = Group {
            count,
            ..Group::default()
        };
        for (slot, &(cap, buy_bps, sell_bps)) in g.tiers.iter_mut().zip(tiers) {
            *slot = Tier {
                cap,
                buy_bps,
                sell_bps,
            };
        }
        g
    }

    /// A group's rate is its first counted tier whose cap is at least the
    /// market cap; none past the count; a count past four tiers fails only
    /// where it is asked past them.
    #[test]
    fn a_group_charges_its_first_tier_at_or_above_the_market_cap() {
        let g = group(&[(99_999, 100, 90), (u64::MAX, 25, 20)], 2);
        assert_eq!(bps(&g, 99_999, true), Ok(100));
        assert_eq!(bps(&g, 99_999, false), Ok(90));
        assert_eq!(bps(&g, 100_000, true), Ok(25));
        assert_eq!(
            bps(
                &group(&[(99_999, 100, 90), (u64::MAX, 25, 20)], 1),
                100_000,
                true
            ),
            Ok(0)
        );
        assert_eq!(bps(&group(&[(1, 1, 1)], 0), 0, true), Ok(0));
        let five = group(&[(1, 7, 7), (2, 7, 7), (3, 7, 7), (u64::MAX, 9, 9)], 5);
        assert_eq!(bps(&five, 4, true), Ok(9));
        assert_eq!(
            bps(&group(&[(1, 7, 7)], 5), 4, true),
            Err(COUNTED_PAST_THE_TIERS)
        );
    }

    /// Group 3 is asked and not charged.
    #[test]
    fn the_third_group_is_not_charged() {
        let mut groups = [Group::default(); GROUPS];
        groups[0] = group(&[(u64::MAX, 100, 100)], 1);
        groups[3] = group(&[(u64::MAX, 5_000, 5_000)], 1);
        groups[4] = group(&[(u64::MAX, 15, 35)], 1);
        assert_eq!(rates(&groups, 0, true).unwrap().bps, [100, 0, 0, 15]);
        assert_eq!(rates(&groups, 0, false).unwrap().bps, [100, 0, 0, 35]);
        groups[3] = group(&[(0, 5_000, 5_000)], 6);
        assert_eq!(rates(&groups, 1, true), Err(COUNTED_PAST_THE_TIERS));
    }

    /// Each group is rounded down on its own: at 10,009,999 lamports and
    /// rates of 100 and 10, 100,099 and 10,009, where one rounding of the
    /// sum takes 110,109.
    #[test]
    fn each_group_is_rounded_down_on_its_own() {
        let rates = Rates {
            bps: [100, 0, 10, 0],
        };
        assert_eq!(rates.fee(10_009_999), 110_108);
        assert_eq!(rates.fee(90), 0);
        assert_eq!(rates.total(), 110);
        assert_eq!(rates.charging(), 2);
    }

    /// Four market caps of the bench, each where its two neighbours are
    /// written either side of a whole dollar, as the program counted them.
    #[test]
    fn the_market_cap_is_counted_in_floating_point_in_the_programs_order() {
        let cap = |quote, base, supply, answer, db| {
            MarketCap {
                quote_reserve: quote,
                base_reserve: base,
                supply,
                answer,
                quote_decimals: 9,
                base_decimals: db,
                feed_decimals: 8,
            }
            .dollars()
        };
        // A recorded pool, at the bench's price of SOL.
        assert_eq!(
            cap(
                37_081_452_274,
                943_868_120_419_530_576,
                999_245_224_418_731_461,
                7_264_365_787,
                9
            ),
            Some(2_851)
        );
        // Within a part in 10⁸ of a whole dollar: the program's dollar,
        // measured on the bench, is the floating point's, and the exact
        // quotient floored is the dollar next to it.
        for (quote, base, supply, answer, programs, exact) in [
            (
                903_231_286_071,
                65_670_462_648_394_832,
                1_914_601_500_356_876,
                29_080_915_251,
                7_658,
                7_657,
            ),
            (
                903_231_286_071,
                65_670_462_648_394_832,
                2_871_902_250_535_314,
                29_080_915_251,
                11_487,
                11_486,
            ),
            (
                1_321_673_859_791,
                67_172_583_418_485_268,
                1_121_067_557_845_025,
                11_487_951_052,
                2_534,
                2_533,
            ),
            (
                1_279_796_851_375,
                737_062_179_473_666_137,
                2_190_420_130_585_525,
                22_874_674_357,
                869,
                870,
            ),
            (
                1_279_796_851_375,
                737_062_179_473_666_137,
                3_066_588_182_819_735,
                22_874_674_357,
                1_217,
                1_218,
            ),
            (
                1_321_673_859_791,
                67_172_583_418_485_268,
                1_018_870_791_522_136,
                11_487_951_052,
                2_302,
                2_303,
            ),
        ] {
            assert_eq!(cap(quote, base, supply, answer, 9), Some(programs));
            let floored = u128::from(quote) * u128::from(supply) * answer as u128
                / (u128::from(base) * 10u128.pow(17));
            assert_eq!(floored, exact);
        }
        assert_eq!(cap(1, 1, 1, 1, 20), None);
        assert_eq!(cap(1, 0, 1, 1, 9), Some(u64::MAX));
    }

    fn terms(bps: [u32; 4]) -> Terms {
        Terms {
            rates: Rates { bps },
            in_coin: false,
            withheld: None,
        }
    }

    /// Fees in the coin, on the recorded standard pool (the bench's
    /// numbers): a buy of a SOL is paid its curve's 24,785,507,486,119,529
    /// less 1.1 % of it, and a sale of 10¹⁴ is priced on what 1.1 % of it
    /// leaves; the SOL the config counts is the whole of the buy and what
    /// the sale's curve gives.
    #[test]
    fn fees_in_the_coin_come_off_the_coins_side() {
        let terms = Terms {
            in_coin: true,
            ..terms([100, 0, 10, 0])
        };
        let (base, quote) = (943_868_120_419_530_576, 37_081_452_274);
        let b = buy(1_000_000_000, base, quote, &terms).unwrap();
        assert_eq!(
            (b.output, b.fee, b.from_vault, b.sol_on_curve),
            (
                24_512_866_903_772_215,
                272_640_582_347_314,
                24_512_866_903_772_215,
                1_000_000_000
            )
        );
        let s = sell(100_000_000_000_000, base, quote, &terms).unwrap();
        assert_eq!(
            (s.output, s.fee, s.sol_on_curve),
            (3_885_046, 1_100_000_000_000, 3_885_046)
        );
    }

    /// **A sale with the fees in the coin, where an atom of the coin is
    /// worth more than a lamport**, on a state no recorded pool has (a
    /// million atoms of the coin against 10¹² lamports, two groups charging
    /// 100 and 50 basis points): what the floors leave of the coin that
    /// enters is worth lamports, and the bound is what the curve's rate
    /// makes of what the fees as charged leave, over the answer, nothing
    /// where the curve's slope covers it. Every sale of 1 to 5,000 atoms is
    /// paid no more than its answer and its bound; how many are declared
    /// one, how many are paid over the answer, and how near a sale comes to
    /// its bound are pinned.
    #[test]
    fn a_sale_in_the_coin_worth_lamports_is_held_to_the_bound_at_the_amount() {
        let terms = Terms {
            in_coin: true,
            ..terms([100, 50, 0, 0])
        };
        let (base, quote) = (1_000_000, 1_000_000_000_000);
        let (mut declared, mut over, mut nearest) = (0, 0, u64::MAX);
        let mut covered_from = None;
        for x in 1..=5_000u64 {
            let answer = at_spot(x, base, quote, &terms.rates, false, true).unwrap();
            let bound = small_trade_bound(x, answer, base, quote, &terms, false);
            let Some(paid) = sell(x, base, quote, &terms) else {
                continue;
            };
            assert!(
                paid.output <= answer + bound,
                "{x}: paid {} over {answer} and {bound}",
                paid.output
            );
            declared += u32::from(bound != 0);
            over += u32::from(paid.output > answer);
            if bound != 0 {
                nearest = nearest.min(answer + bound - paid.output);
                covered_from = None;
            } else if covered_from.is_none() {
                covered_from = Some(x);
            }
        }
        assert_eq!(
            (declared, over, nearest, covered_from),
            (969, 969, 1, Some(1_400)),
            "sales declared a bound, paid over their answer, the nearest gap, and the least \
             amount from which every sale is covered"
        );
    }

    /// The curve is a constant product rounded down; a buy whose fees are
    /// its whole input buys nothing, one whose fees are more fails.
    #[test]
    fn the_curve_is_a_constant_product_rounded_down() {
        let rates = terms([100, 0, 10, 0]);
        let b = buy(
            1_000_000_000,
            943_868_120_419_530_576,
            37_081_452_274,
            &rates,
        )
        .unwrap();
        assert_eq!(b.output, 24_519_949_602_291_287);
        assert_eq!((b.fee, b.from_vault), (11_000_000, b.output));
        let s = sell(
            10u64.pow(15),
            943_868_120_419_530_576,
            37_081_452_274,
            &rates,
        )
        .unwrap();
        assert_eq!(
            (s.output, s.fee, s.sol_on_curve, s.from_vault),
            (38_813_412, 431_696, 39_245_108, 38_813_412)
        );
        let all = terms([9_990, 0, 10, 0]);
        assert_eq!(buy(10_000, 5, 5, &all).map(|s| s.output), Some(0));
        let more = terms([9_991, 0, 10, 0]);
        assert_eq!(buy(10_000, 5, 5, &more), None);
        assert_eq!(buy(1, 5, 5, &more).map(|s| s.fee), Some(0));
    }

    /// What a Pro pool's coin withholds, on the recorded Pro pool at 3 %
    /// with no maximum (the bench's numbers): a buy is paid what the vault
    /// sends less 3 % of it, rounded up; a sale is priced on the 97 % that
    /// reaches the vault.
    #[test]
    fn what_the_coin_withholds_comes_off_what_the_trader_receives_and_gives() {
        let terms = Terms {
            withheld: Some(TransferFee {
                epoch: 0,
                maximum_fee: u64::MAX,
                transfer_fee_basis_points: 300,
            }),
            ..terms([30, 0, 0, 0])
        };
        let (base, quote) = (998_999_999_342_475, 26_650);
        let b = buy(1_000_000_000, base, quote, &terms).unwrap();
        assert_eq!(
            (b.output, b.from_vault, b.fee),
            (969_004_097_698_003, 998_973_296_595_880, 3_000_000)
        );
        let s = sell(100_000_000_000_000, base, quote, &terms).unwrap();
        assert_eq!((s.output, s.fee, s.from_vault), (2_351, 7, 2_351));
        assert_eq!(terms.left(1), Some(0));
    }
}
