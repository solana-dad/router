//! **What a trade on a curve pays**: the program's arithmetic, on numbers.
//!
//! A curve is a constant product on its *virtual* reserves, paid out of its
//! *real* ones. Fees are charged on the quote the curve moves, each share
//! rounded up on its own.
//!
//! - **A buy that spends an exact amount.** The program takes
//!   `net₀ = ⌊spend · 10⁴ / (10⁴ + bps)⌋`, charges each fee on it, and
//!   gives the curve the smaller of `net₀` and `spend − fees`. The curve
//!   pays `⌊vt · (net − 1) / (vq + net − 1)⌋`, priced on one atom less. On
//!   some spends the net and the fees, each rounded, come to an atom less
//!   than the spend: the program takes that much, and the atom stays with
//!   the trader ([`Priced::left`]).
//! - **A buy of an exact number of tokens `t`.** The curve takes
//!   `⌊vq · t / (vt − t)⌋ + 1`, and the trader pays it and its fees.
//! - **A sale of `t` tokens.** The curve pays `⌊vq · t / (vt + t)⌋`, and
//!   the trader receives it less its fees. A sale whose payout passes the
//!   curve's real quote is one the curve cannot pay.
//! - **A buy past the curve's last token.** The curve sells all its real
//!   tokens at the cost of an exact buy of that many and completes. On a
//!   coin that goes on to a pool, the rest is bought at the price of the
//!   pool the migration opens ([`AfterCurve`]), with the curve's fees on
//!   each part.
//!
//! Before a trade moves it the curve's price is `vt / vq`, a buy's fees
//! come on top of what enters the curve and a sale's out of what it pays:
//! [`at_spot`] is an amount at that rate, with none of a trade's own
//! roundings.
//!
//! Nothing here reads an account: the reserves, the fees and the pool
//! after the curve come in as numbers.

use dad_num::rate::at_ratio;
use dad_venue::Refusal;

use crate::accounts::Fees;

/// A curve's reserves at one moment.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Reserves {
    pub virtual_token: u64,
    pub virtual_quote: u64,
    pub real_token: u64,
    pub real_quote: u64,
    pub complete: bool,
}

/// One trade on a curve.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Trade {
    /// Spend exactly this much quote, fees included.
    BuyExactIn(u64),
    /// Receive exactly this many tokens.
    BuyExactOut(u64),
    /// Sell exactly this many tokens.
    Sell(u64),
}

/// What a trade pays, and what it moves on the curve.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Priced {
    /// [`Trade::BuyExactIn`] and [`Trade::Sell`]: what the trader receives.
    /// [`Trade::BuyExactOut`]: what the trader pays.
    pub amount: u64,
    /// The fees charged, in the quote.
    pub fee: u64,
    /// [`Trade::BuyExactIn`]: what of the spend the program does not take,
    /// an atom at most. Nothing on the other trades.
    pub left: u64,
    pub moved: Moved,
}

/// What a trade moves on the curve.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Moved {
    pub buy: bool,
    /// The tokens the curve gives (a buy) or takes (a sale).
    pub tokens: u64,
    /// The quote the curve takes (a buy, net of fees) or pays (a sale,
    /// before fees).
    pub quote: u64,
    /// The tokens that leave (a buy) or enter (a sale) the curve's token
    /// account: on a buy past the curve, those of its second part too.
    pub vault: u64,
}

/// **The pool a curve's migration opens**, which a buy past the curve's
/// last token is priced on: the tokens and the quote it would deposit,
/// given what the curve was paid for its last tokens. [`price`] asks for it
/// only when a buy goes past the curve.
pub trait AfterCurve {
    /// `(tokens, quote)` of the pool, both above zero, when the curve has
    /// just taken `cost` for its last tokens.
    fn pool(&self, cost: u64) -> Result<(u64, u64), Refusal>;
}

/// A coin with nothing after its curve: a buy past the last token fails on
/// chain, and has no depth here.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NothingAfter;

impl AfterCurve for NothingAfter {
    fn pool(&self, _cost: u64) -> Result<(u64, u64), Refusal> {
        Err(Refusal::NoDepth)
    }
}

const BPS: u128 = 10_000;
const WIDE: Refusal = Refusal::Degenerate("the fees do not fit a u64");

/// `⌈x · bps / 10⁴⌉`; `None` past a u64.
fn share(x: u64, bps: u64) -> Option<u64> {
    u64::try_from((u128::from(x) * u128::from(bps)).div_ceil(BPS)).ok()
}

/// **The three fees on `x`**, each rounded up on its own, as the program
/// rounds them; `None` past a u64. Summing the rates first and rounding
/// once is up to two atoms less.
pub fn charged_on(fees: Fees, x: u64) -> Option<u64> {
    share(x, fees.lp)?
        .checked_add(share(x, fees.protocol)?)?
        .checked_add(share(x, fees.creator)?)
}

/// **What enters the curve of a buy that spends `spend`**, fees included.
/// Not the largest `net` with `net + fees(net) ≤ spend`, which can be an
/// atom more: the program computes `net₀` first and never looks for a
/// better one. `None` past a u64.
pub fn net_of_spend(fees: Fees, spend: u64) -> Option<u64> {
    split_spend(fees, spend).map(|(net, _)| net)
}

/// The net moved and the fees charged on `net₀`, before that net is capped.
fn split_spend(fees: Fees, spend: u64) -> Option<(u64, u64)> {
    let whole = BPS.checked_add(u128::from(fees.total()))?;
    let net = u64::try_from(u128::from(spend) * BPS / whole).ok()?;
    let fee = charged_on(fees, net)?;
    Some((net.min(spend.saturating_sub(fee)), fee))
}

/// `⌊vq · t / (vt − t)⌋ + 1`: what the curve takes for `t` tokens. `None`
/// when `t` is all the virtual tokens or more, or past a u64.
fn cost_of(t: u64, vt: u64, vq: u64) -> Option<u64> {
    let left = vt.checked_sub(t).filter(|left| *left > 0)?;
    let floor = u128::from(vq) * u128::from(t) / u128::from(left);
    u64::try_from(floor.checked_add(1)?).ok()
}

/// `⌊out · (net − 1) / (in + net − 1)⌋`: what a constant product pays a buy
/// of `net`, priced on one atom less. Nothing where there is nothing to
/// divide by.
fn bought_with(net: u64, out_reserve: u64, in_reserve: u64) -> u64 {
    let d = u128::from(net.saturating_sub(1));
    // Below `out_reserve`: it fits.
    (u128::from(out_reserve) * d)
        .checked_div(u128::from(in_reserve) + d)
        .unwrap_or(0) as u64
}

/// The pool after the curve, held to what [`AfterCurve::pool`] promises:
/// both sides above zero.
fn pool_after(after: &dyn AfterCurve, cost: u64) -> Result<(u64, u64), Refusal> {
    let (tokens, quote) = after.pool(cost)?;
    if tokens == 0 || quote == 0 {
        return Err(Refusal::Degenerate(
            "the pool after the curve has an empty side",
        ));
    }
    Ok((tokens, quote))
}

/// **What `trade` pays on `reserves` at `fees`.**
pub fn price(
    reserves: &Reserves,
    fees: Fees,
    trade: Trade,
    after: &dyn AfterCurve,
) -> Result<Priced, Refusal> {
    if reserves.complete {
        return Err(Refusal::Inactive("the curve is complete"));
    }
    let (vt, vq) = (reserves.virtual_token, reserves.virtual_quote);
    let (rt, rq) = (reserves.real_token, reserves.real_quote);
    if vt == 0 || vq == 0 {
        return Err(Refusal::Degenerate("the curve has no virtual reserves"));
    }
    let priced = match trade {
        Trade::BuyExactIn(spend) => {
            let (net, curve_fee) = split_spend(fees, spend).ok_or(WIDE)?;
            let tokens = bought_with(net, vt, vq);
            if tokens > rt {
                // All the real tokens at their exact cost, then the rest of
                // the budget on the pool the migration opens.
                let cost = cost_of(rt, vt, vq).ok_or(Refusal::NoDepth)?;
                let fee = charged_on(fees, cost).ok_or(WIDE)?;
                let (pool_tokens, pool_quote) = pool_after(after, cost)?;
                let left = spend
                    .checked_sub(cost.checked_add(fee).ok_or(WIDE)?)
                    .ok_or(Refusal::NoDepth)?;
                let (net, pool_fee) = split_spend(fees, left).ok_or(WIDE)?;
                let more = bought_with(net, pool_tokens, pool_quote);
                // A leftover that buys nothing would stay with the trader:
                // a spend short of the one asked.
                if more == 0 {
                    return Err(Refusal::NoDepth);
                }
                let all = rt.checked_add(more).ok_or(WIDE)?;
                Priced {
                    amount: all,
                    fee: fee.checked_add(pool_fee).ok_or(WIDE)?,
                    left: left.saturating_sub(net).saturating_sub(pool_fee),
                    moved: Moved {
                        buy: true,
                        tokens: rt,
                        quote: cost,
                        vault: all,
                    },
                }
            } else {
                Priced {
                    amount: tokens,
                    fee: curve_fee,
                    left: spend.saturating_sub(net).saturating_sub(curve_fee),
                    moved: Moved {
                        buy: true,
                        tokens,
                        quote: net,
                        vault: tokens,
                    },
                }
            }
        }
        Trade::BuyExactOut(tokens) if tokens > rt => {
            let cost = cost_of(rt, vt, vq).ok_or(Refusal::NoDepth)?;
            let fee = charged_on(fees, cost).ok_or(WIDE)?;
            let (pool_tokens, pool_quote) = pool_after(after, cost)?;
            let more = tokens - rt;
            let left = pool_tokens
                .checked_sub(more)
                .filter(|left| *left > 0)
                .ok_or(Refusal::NoDepth)?;
            let pool_in = (u128::from(pool_quote) * u128::from(more)).div_ceil(u128::from(left));
            let pool_in = u64::try_from(pool_in).map_err(|_| WIDE)?;
            let pool_fee = charged_on(fees, pool_in).ok_or(WIDE)?;
            let total = [cost, fee, pool_in, pool_fee]
                .into_iter()
                .try_fold(0u64, u64::checked_add)
                .ok_or(WIDE)?;
            Priced {
                amount: total,
                fee: fee.checked_add(pool_fee).ok_or(WIDE)?,
                left: 0,
                moved: Moved {
                    buy: true,
                    tokens: rt,
                    quote: cost,
                    vault: tokens,
                },
            }
        }
        Trade::BuyExactOut(tokens) => {
            let cost = cost_of(tokens, vt, vq).ok_or(Refusal::NoDepth)?;
            let fee = charged_on(fees, cost).ok_or(WIDE)?;
            Priced {
                amount: cost.checked_add(fee).ok_or(Refusal::NoDepth)?,
                fee,
                left: 0,
                moved: Moved {
                    buy: true,
                    tokens,
                    quote: cost,
                    vault: tokens,
                },
            }
        }
        Trade::Sell(tokens) => {
            // Below `vq`: it fits.
            let gross = (u128::from(vq) * u128::from(tokens)
                / (u128::from(vt) + u128::from(tokens))) as u64;
            if gross > rq {
                return Err(Refusal::NoDepth);
            }
            let fee = charged_on(fees, gross).ok_or(WIDE)?;
            Priced {
                amount: gross.checked_sub(fee).ok_or(Refusal::NoDepth)?,
                fee,
                left: 0,
                moved: Moved {
                    buy: false,
                    tokens,
                    quote: gross,
                    vault: tokens,
                },
            }
        }
    };
    if priced.amount == 0 {
        return Err(Refusal::NoDepth);
    }
    // A wide intermediate can give an in-range amount even when the
    // program cannot write the new reserves (e.g. virtual tokens + sell).
    reserves.after(&priced.moved).ok_or(Refusal::Degenerate(
        "the curve after the swap does not fit a u64",
    ))?;
    Ok(priced)
}

/// **`amount` at the curve's price before a trade moves it**, the fees
/// taken: what [`price`] pays for an atom as its amount goes to nothing.
///
/// - a buy (the quote goes in): `vt · 10⁴ / (vq · (10⁴ + bps))` tokens for
///   an atom of quote, the rates together on top of what enters the curve;
/// - a sale (the tokens go in): `vq · (10⁴ − bps) / (vt · 10⁴)` of quote
///   for a token atom, the rates together out of what the curve pays.
///
/// With `exact_in`, what `amount` of the input is worth, `⌈amount ·
/// rate⌉`; otherwise what `amount` of the output costs, `⌊amount /
/// rate⌋`, on a sale too, where the program pins no output. One division
/// of the whole products, [`u64::MAX`] past a u64. The atoms of a trade
/// are not in it: each share of a fee rounded up, the net of a spend
/// rounded down, the atom a buy is priced short of or pays over.
///
/// The rate is the curve's. A buy past the curve's last token is priced on
/// the curve and then on the pool its migration opens, and that pool's
/// price is not the curve's: such a buy can pay more than this says of
/// its amount, by the pool's price over the curve's at most, which has no
/// fixed bound (the module's page). A curve with no real token left that
/// is not complete, which no trade leaves, sells its next atom on that
/// pool: there the rate is the pool's, `after` at the one atom such a buy
/// pays the curve.
///
/// Refused as [`price`] refuses a state: a complete curve, a curve with no
/// virtual reserves. [`Refusal::NoDepth`] where nothing trades that way at
/// any amount: a sale on a curve that holds no quote to pay with, or at
/// rates that leave nothing of what it pays; a buy with no real token
/// left and nothing after the curve.
pub fn at_spot(
    reserves: &Reserves,
    fees: Fees,
    buy: bool,
    amount: u64,
    exact_in: bool,
    after: &dyn AfterCurve,
) -> Result<u64, Refusal> {
    if reserves.complete {
        return Err(Refusal::Inactive("the curve is complete"));
    }
    let (vt, vq) = (reserves.virtual_token, reserves.virtual_quote);
    if vt == 0 || vq == 0 {
        return Err(Refusal::Degenerate("the curve has no virtual reserves"));
    }
    let amount = u128::from(amount);
    let bps = u128::from(fees.total());
    let answer = if buy {
        // The tokens a buy is paid and the quote that prices them: the
        // curve's, or the pool's after it where the curve has none left.
        let (tokens, quote) = if reserves.real_token == 0 {
            let cost = cost_of(0, vt, vq).ok_or(Refusal::NoDepth)?;
            pool_after(after, cost)?
        } else {
            (vt, vq)
        };
        let (tokens, quote, whole) = (u128::from(tokens), u128::from(quote), BPS + bps);
        if exact_in {
            at_ratio(amount * BPS, tokens, quote, whole, true)
        } else {
            at_ratio(amount * quote, whole, tokens, BPS, false)
        }
    } else {
        let kept = BPS.checked_sub(bps).filter(|kept| *kept > 0);
        let Some(kept) = kept.filter(|_| reserves.real_quote > 0) else {
            return Err(Refusal::NoDepth);
        };
        let (vt, vq) = (u128::from(vt), u128::from(vq));
        if exact_in {
            at_ratio(amount * kept, vq, vt, BPS, true)
        } else {
            at_ratio(amount * BPS, vt, vq, kept, false)
        }
    };
    answer.ok_or(Refusal::NoDepth)
}

impl Reserves {
    /// **The curve as a trade leaves it**: its virtual and real reserves
    /// moved by the tokens it gave or took and by the quote it took or
    /// paid, complete when no real token is left. `None` where a reserve
    /// would leave a u64.
    pub fn after(&self, moved: &Moved) -> Option<Reserves> {
        let step = |x: u64, up: bool, by: u64| {
            if up {
                x.checked_add(by)
            } else {
                x.checked_sub(by)
            }
        };
        let real_token = step(self.real_token, !moved.buy, moved.tokens)?;
        Some(Reserves {
            virtual_token: step(self.virtual_token, !moved.buy, moved.tokens)?,
            virtual_quote: step(self.virtual_quote, moved.buy, moved.quote)?,
            real_token,
            real_quote: step(self.real_quote, moved.buy, moved.quote)?,
            complete: real_token == 0,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const fn fees(protocol: u64, creator: u64) -> Fees {
        Fees {
            lp: 0,
            protocol,
            creator,
        }
    }

    const fn curve(vt: u64, vq: u64, rt: u64, rq: u64) -> Reserves {
        Reserves {
            virtual_token: vt,
            virtual_quote: vq,
            real_token: rt,
            real_quote: rq,
            complete: false,
        }
    }

    fn amount(r: &Reserves, f: Fees, trade: Trade) -> u64 {
        price(r, f, trade, &NothingAfter).unwrap().amount
    }

    /// The pool a migration opens, as two numbers.
    struct Pool(u64, u64);

    impl AfterCurve for Pool {
        fn pool(&self, _cost: u64) -> Result<(u64, u64), Refusal> {
            Ok((self.0, self.1))
        }
    }

    /// A pool after the curve with an empty side is not one: both shapes of
    /// a buy past the last token refuse it, and nothing is divided by zero.
    #[test]
    fn a_pool_after_the_curve_with_an_empty_side_is_refused() {
        let r = curve(1_000_000, 1_000_000, 10, 500);
        let f = fees(95, 30);
        for pool in [Pool(1_000, 0), Pool(0, 1_000), Pool(0, 0)] {
            for trade in [
                Trade::BuyExactIn(15),
                Trade::BuyExactIn(1_000_000),
                Trade::BuyExactOut(11),
            ] {
                assert_eq!(
                    price(&r, f, trade, &pool).map(|p| p.amount),
                    Err(Refusal::Degenerate(
                        "the pool after the curve has an empty side"
                    )),
                    "{trade:?}"
                );
            }
        }
        // The same buys on a pool with both sides: priced, or out of depth.
        let pool = Pool(1_000, 1_000);
        assert!(price(&r, f, Trade::BuyExactIn(1_000_000), &pool).is_ok());
        assert!(price(&r, f, Trade::BuyExactOut(11), &pool).is_ok());
        assert_eq!(bought_with(1, 1_000, 0), 0);
        assert_eq!(bought_with(0, 1_000, 0), 0);
    }

    /// Trades the program made, to the atom, on a curve quoted in SOL at the
    /// rates of the fee program (95 + 30) and on one quoted in a token at a
    /// creator rate of its own (95 + 300). The 0.01 SOL buy's net is one
    /// lamport under `⌊10⁷ · 10⁴ / 10125⌋` once each share rounds up.
    #[test]
    fn buys_and_sales_are_the_programs_to_the_atom() {
        let sol = curve(
            937_556_518_266_435,
            107_041_627_570,
            800_000_000_000_000,
            100_000_000_000,
        );
        let f = fees(95, 30);
        assert_eq!(net_of_spend(f, 10_000_000), Some(9_876_542));
        assert_eq!(
            amount(&sol, f, Trade::BuyExactIn(10_000_000)),
            86_498_694_898
        );
        assert_eq!(
            amount(&sol, f, Trade::BuyExactIn(1_000_000_000)),
            8_571_581_041_554
        );
        // Selling those back: 969,758,731 before fees of 9,212,708 and
        // 2,909,277.
        let sale = price(&sol, f, Trade::Sell(8_571_581_041_554), &NothingAfter).unwrap();
        assert_eq!(sale.amount, 957_636_746);
        assert_eq!(sale.fee, 9_212_708 + 2_909_277);
        assert_eq!(sale.moved.quote, 969_758_731);

        let token_quoted = curve(
            1_052_164_445_946_468,
            154_305_110_462_734,
            800_000_000_000_000,
            100_000_000_000_000,
        );
        let own = fees(95, 300);
        assert_eq!(
            amount(&token_quoted, own, Trade::BuyExactIn(10_000_000_000)),
            65_592_131_475
        );
        assert_eq!(
            amount(&token_quoted, own, Trade::BuyExactIn(1_000_000_000)),
            6_559_581_168
        );
        assert_eq!(amount(&token_quoted, own, Trade::Sell(1_000_000)), 140_860);
        // At the fee program's creator rate the same sale pays more.
        assert!(amount(&token_quoted, f, Trade::Sell(1_000_000)) > 140_860);
    }

    /// A buy at 95 + 200: fees on the initial net (8,139,551) are
    /// 240,118, so the net is capped to 8,139,550 to fit the spend. The
    /// fees are not recomputed on the capped net.
    #[test]
    fn an_exact_in_buy_keeps_the_fees_from_before_the_net_is_capped() {
        let r = curve(
            498_205_746_040_637,
            650_671_180,
            218_305_746_040_637,
            348_557_559,
        );
        let f = fees(95, 200);
        let p = price(&r, f, Trade::BuyExactIn(8_379_668), &NothingAfter).unwrap();
        assert_eq!(p.amount, 6_155_288_466_741);
        assert_eq!(p.fee, 77_326 + 162_792);
        assert_eq!(p.moved.quote, 8_139_550);
        assert_eq!(charged_on(f, 8_139_550), Some(77_326 + 162_791));
    }

    /// **The last buy of a curve, as the chain ran it**: 9,900,000 lamports
    /// asked, 32,077,617 atoms left, and 28 taken for them, 26 into the
    /// curve and an atom of each fee. That is what those atoms cost; 28
    /// lamports given buy an atom of input less.
    #[test]
    fn the_last_tokens_cost_an_atom_more_than_buys_them() {
        let r = curve(279_900_032_077_617, 219_050_764, 32_077_617, 189_474_157);
        let f = fees(95, 30);
        assert_eq!(amount(&r, f, Trade::BuyExactOut(32_077_617)), 28);
        assert_eq!(amount(&r, f, Trade::BuyExactIn(28)), 31_944_650);
    }

    /// **No spend is refused for a rounding**: of 200,000 at each pair of
    /// rates, a buy that leaves an atom is the buy of an atom less, and none
    /// leaves more. 50,001,301 at 95 + 30 is a net of 49,384,000 and
    /// 617,300 of fees.
    #[test]
    fn a_spend_that_does_not_split_whole_leaves_an_atom() {
        let r = curve(
            1_073_000_000_000_000,
            30_000_000_000,
            793_100_000_000_000,
            0,
        );
        let left = |f, spend| {
            let buy = |spend| price(&r, f, Trade::BuyExactIn(spend), &NothingAfter);
            let p = buy(spend).unwrap_or_else(|e| panic!("{spend}: {e}"));
            assert_eq!(p.moved.quote + p.fee + p.left, spend, "{spend}");
            if p.left > 0 {
                let less = buy(spend - 1).unwrap();
                assert_eq!((p.left, less.left), (1, 0), "{spend}");
                assert_eq!((p.amount, p.fee), (less.amount, less.fee), "{spend}");
                assert_eq!(p.moved, less.moved, "{spend}");
            }
            p.left
        };
        assert_eq!(left(fees(95, 30), 50_001_301), 1);
        for (protocol, creator, one_in) in
            [(95, 30, 1_900), (195, 30, 730), (95, 0, 108), (195, 0, 51)]
        {
            let mut seed = 0x9E37_79B9_7F4A_7C15_u64;
            let atoms: u64 = (0..200_000)
                .map(|_| {
                    seed ^= seed << 13;
                    seed ^= seed >> 7;
                    seed ^= seed << 17;
                    left(fees(protocol, creator), 1_000_000 + seed % 4_999_000_000)
                })
                .sum();
            let usual = 200_000 / one_in;
            assert!(
                (usual / 2..usual * 2).contains(&atoms),
                "{protocol} + {creator}: {atoms}"
            );
        }
    }

    /// The net of a spend is the program's `net₀` capped by `spend − fees`,
    /// not the largest net that fits. At 20 + 5 + 95 a spend of 162,240 has
    /// `net₀` = 160,316, whose fees are 321 + 81 + 1,524: the curve gets
    /// 160,314. A net of 160,315 would have fitted the spend exactly.
    #[test]
    fn the_net_is_the_programs_and_not_the_largest_that_fits() {
        let f = Fees {
            lp: 20,
            protocol: 5,
            creator: 95,
        };
        assert_eq!(charged_on(f, 160_316), Some(321 + 81 + 1_524));
        assert_eq!(net_of_spend(f, 162_240), Some(160_314));
        assert_eq!(charged_on(f, 160_315).map(|c| c + 160_315), Some(162_240));
        // Each share rounds up on its own: one atom at three rates pays
        // three atoms, where the summed rate would pay one.
        assert_eq!(charged_on(f, 1), Some(3));
        assert_eq!(net_of_spend(f, 0), Some(0));
        assert_eq!(net_of_spend(fees(u64::MAX, u64::MAX), 1_000_000), Some(0));
    }

    /// An exact buy of 912,701,957,363 tokens at 95 + 100: the curve takes
    /// `⌊vq · t / (vt − t)⌋ + 1` = 4,189,604, and the trader pays it and
    /// 39,802 + 41,897.
    #[test]
    fn an_exact_out_buy_pays_one_over_the_floor_and_its_fees() {
        let r = curve(
            280_812_701_957_363,
            1_284_833_502,
            912_701_957_363,
            948_583_065,
        );
        let p = price(
            &r,
            fees(95, 100),
            Trade::BuyExactOut(912_701_957_363),
            &NothingAfter,
        )
        .unwrap();
        assert_eq!(p.amount, 4_189_604 + 39_802 + 41_897);
        assert_eq!(p.fee, 39_802 + 41_897);
        assert_eq!(p.moved.quote, 4_189_604);
        // Those were the curve's last tokens: it is complete after them.
        assert!(r.after(&p.moved).unwrap().complete);
    }

    /// A sale of 970,000,000 before fees on a curve with no creator: the
    /// protocol's 9,215,000 and nothing else. With a creator, 2,910,000
    /// more.
    #[test]
    fn a_rate_of_zero_charges_nothing() {
        let r = curve(
            1_036_019_430_323_151,
            31_070_845_864,
            756_119_430_323_151,
            1_070_845_864,
        );
        let p = price(
            &r,
            fees(95, 0),
            Trade::Sell(33_385_734_490_257),
            &NothingAfter,
        )
        .unwrap();
        assert_eq!((p.amount, p.fee), (970_000_000 - 9_215_000, 9_215_000));
        assert_eq!(
            amount(&r, fees(95, 30), Trade::Sell(33_385_734_490_257)),
            970_000_000 - 9_215_000 - 2_910_000
        );
    }

    /// **The buy that empties a curve.** 2,533,576,603 lamports on a curve
    /// with 5,734,240,575,806 tokens left: the curve sells them all for
    /// 2,308,786,222 and its fees and completes, and the rest buys
    /// 470,013,405,798 more on the pool the migration opens
    /// (206,900,000,000,000 tokens against 84,990,359,540 lamports). An
    /// exact buy of the same tokens pays one lamport less: its second part
    /// is the ceiling for those tokens, the other the floor for its budget.
    #[test]
    fn a_buy_past_the_last_token_goes_on_into_the_pool() {
        let r = curve(
            285_634_240_575_806,
            112_696_573_319,
            5_734_240_575_806,
            82_696_573_319,
        );
        let f = fees(95, 30);
        let pool = Pool(206_900_000_000_000, 84_990_359_540);
        let all = 5_734_240_575_806 + 470_013_405_798;
        let p = price(&r, f, Trade::BuyExactIn(2_533_576_603), &pool).unwrap();
        assert_eq!(p.amount, all);
        assert_eq!(p.fee, 21_933_470 + 6_926_359 + 1_838_361 + 580_535);
        assert_eq!(
            p.moved,
            Moved {
                buy: true,
                tokens: 5_734_240_575_806,
                quote: 2_308_786_222,
                vault: all,
            }
        );
        // The curve after it is the one the program's event states.
        assert_eq!(
            r.after(&p.moved),
            Some(Reserves {
                virtual_token: 279_900_000_000_000,
                virtual_quote: 115_005_359_541,
                real_token: 0,
                real_quote: 85_005_359_541,
                complete: true,
            })
        );
        let exact = price(&r, f, Trade::BuyExactOut(all), &pool).unwrap();
        assert_eq!(exact.amount, 2_533_576_602);
        assert_eq!(exact.moved.vault, all);
        // Up to the curve's last token, the curve alone, and the pool is
        // not asked.
        let last = price(&r, f, Trade::BuyExactOut(5_734_240_575_806), &NothingAfter).unwrap();
        assert_eq!(last.amount, 2_308_786_222 + 21_933_470 + 6_926_359);
        // One token more goes past it.
        assert_eq!(
            price(&r, f, Trade::BuyExactOut(5_734_240_575_807), &NothingAfter),
            Err(Refusal::NoDepth)
        );
        assert!(price(&r, f, Trade::BuyExactOut(5_734_240_575_807), &pool).is_ok());
        // With nothing after the curve, the buy has no depth either way.
        assert_eq!(
            price(&r, f, Trade::BuyExactIn(2_533_576_603), &NothingAfter),
            Err(Refusal::NoDepth)
        );
        // More tokens than the pool would hold.
        assert_eq!(
            price(
                &r,
                f,
                Trade::BuyExactOut(5_734_240_575_806 + 206_900_000_000_000),
                &pool
            ),
            Err(Refusal::NoDepth)
        );
    }

    /// A buy that goes one step past the curve's last token with a leftover
    /// too small to buy anything in the pool has no depth: the trader would
    /// keep the leftover, a spend short of the one asked. Here the curve's
    /// last 1,000 tokens cost 1,002 and 14 of fees; a spend of 1,018 leaves
    /// 2, whose net is nothing.
    #[test]
    fn a_leftover_that_buys_nothing_has_no_depth() {
        let r = curve(1_000_000, 1_000_000, 1_000, 10_000);
        let f = fees(95, 30);
        let pool = Pool(500_000, 500_000);
        assert_eq!(
            price(&r, f, Trade::BuyExactOut(1_000), &NothingAfter).map(|p| (p.amount, p.fee)),
            Ok((1_002 + 14, 14))
        );
        assert_eq!(
            price(&r, f, Trade::BuyExactIn(1_018), &pool),
            Err(Refusal::NoDepth)
        );
        // A leftover that buys one token is a trade.
        let p = price(&r, f, Trade::BuyExactIn(1_030), &pool).unwrap();
        assert!(p.amount > 1_000);
        assert_eq!(p.moved.tokens, 1_000);
    }

    /// The program does not cap a curve's rate: a sale whose fees pass its
    /// payout has no depth, a buy at a rate past any spend buys nothing, and
    /// nothing wraps.
    #[test]
    fn a_rate_past_the_payout_has_no_depth() {
        let r = curve(
            1_073_000_000_000_000,
            30_000_000_000,
            793_100_000_000_000,
            1_000_000_000,
        );
        assert_eq!(
            price(
                &r,
                fees(95, 10_000),
                Trade::Sell(1_000_000_000_000),
                &NothingAfter
            ),
            Err(Refusal::NoDepth)
        );
        assert!(amount(&r, fees(95, 10_000), Trade::BuyExactIn(2_009_500_000)) > 0);
        assert_eq!(
            price(
                &r,
                fees(95, u64::MAX),
                Trade::BuyExactIn(1_000_000_000),
                &NothingAfter
            ),
            Err(Refusal::NoDepth)
        );
        // A sale past the curve's real quote is one it cannot pay; the last
        // one it can pay is the one whose payout is the real quote.
        assert_eq!(
            price(
                &r,
                fees(95, 30),
                Trade::Sell(100_000_000_000_000),
                &NothingAfter
            ),
            Err(Refusal::NoDepth)
        );
        let pays_all = (1_000_000_000u128 * 1_073_000_000_000_000u128)
            .div_ceil(30_000_000_000 - 1_000_000_000) as u64;
        let p = price(&r, fees(95, 30), Trade::Sell(pays_all), &NothingAfter).unwrap();
        assert_eq!(p.moved.quote, 1_000_000_000);
        let one_more_atom = price(&r, fees(95, 30), Trade::Sell(pays_all * 2), &NothingAfter);
        assert_eq!(one_more_atom, Err(Refusal::NoDepth));
    }

    #[test]
    fn a_curve_that_cannot_trade_says_why() {
        let r = curve(1_000, 1_000, 500, 500);
        let f = fees(95, 30);
        let done = Reserves {
            complete: true,
            ..r
        };
        assert_eq!(
            price(&done, f, Trade::BuyExactIn(100), &NothingAfter),
            Err(Refusal::Inactive("the curve is complete"))
        );
        for empty in [curve(0, 1_000, 0, 0), curve(1_000, 0, 500, 0)] {
            assert!(matches!(
                price(&empty, f, Trade::Sell(1), &NothingAfter),
                Err(Refusal::Degenerate(_))
            ));
        }
        // Nothing in is nothing out, and nothing out is no trade.
        assert_eq!(
            price(&r, f, Trade::BuyExactIn(0), &NothingAfter),
            Err(Refusal::NoDepth)
        );
        assert_eq!(
            price(&r, f, Trade::Sell(0), &NothingAfter),
            Err(Refusal::NoDepth)
        );
        // All the virtual tokens cannot be bought, pool or not.
        let all_virtual = curve(1_000, 1_000, 1_000, 500);
        assert_eq!(
            price(&all_virtual, f, Trade::BuyExactOut(1_000), &Pool(10, 10)),
            Err(Refusal::NoDepth)
        );
        // The largest numbers do not wrap.
        let huge = curve(u64::MAX, u64::MAX, u64::MAX - 1, u64::MAX);
        for trade in [
            Trade::BuyExactIn(u64::MAX),
            Trade::BuyExactOut(u64::MAX - 1),
            Trade::BuyExactOut(u64::MAX),
            Trade::Sell(u64::MAX),
        ] {
            let _ = price(
                &huge,
                fees(u64::MAX, u64::MAX),
                trade,
                &Pool(u64::MAX, u64::MAX),
            );
            let _ = price(&huge, f, trade, &Pool(u64::MAX, 1));
        }
    }

    fn spot(r: &Reserves, f: Fees, buy: bool, amount: u64, exact_in: bool) -> u64 {
        at_spot(r, f, buy, amount, exact_in, &NothingAfter).unwrap()
    }

    /// What `trade` pays where a buy can go on into `after`.
    fn amount_past(r: &Reserves, f: Fees, trade: Trade, after: &Pool) -> u64 {
        price(r, f, trade, after).unwrap().amount
    }

    /// **An amount at the price before the trade**: the virtual reserves
    /// and the rates together, whole, rounded once and toward the trader.
    /// A buy's fees are on top of what enters the curve, a sale's out of
    /// what it pays. The real reserves are not in the rate.
    #[test]
    fn the_spot_rate_is_the_virtual_reserves_and_the_rates() {
        // A million virtual tokens against two million of quote, at one
        // percent in all: an atom of quote buys 1/2.02 of a token, and a
        // token atom sells for 1.98 of quote.
        let r = curve(1_000_000, 2_000_000, 400_000, 300_000);
        let f = fees(50, 50);
        assert_eq!(spot(&r, f, true, 20_200, true), 10_000);
        assert_eq!(spot(&r, f, true, 20_201, true), 10_001, "rounded up");
        assert_eq!(spot(&r, f, true, 10_000, false), 20_200);
        assert_eq!(spot(&r, f, true, 9_999, false), 20_197, "rounded down");
        assert_eq!(spot(&r, f, false, 10_000, true), 19_800);
        assert_eq!(spot(&r, f, false, 10_001, true), 19_802);
        assert_eq!(spot(&r, f, false, 19_800, false), 10_000);
        assert_eq!(spot(&r, f, false, 19_799, false), 9_999);
        assert_eq!(spot(&r, f, true, 1, true), 1);
        assert_eq!(spot(&r, f, false, 1, false), 0);
        // The trades of the same amounts pay less, and the pinned buy
        // takes more.
        assert_eq!(amount(&r, f, Trade::BuyExactIn(20_200)), 9_900);
        assert_eq!(amount(&r, f, Trade::Sell(10_000)), 19_601);
        assert_eq!(amount(&r, f, Trade::BuyExactOut(10_000)), 20_203 + 204);
        // The real reserves move no rate: with one real token, or one atom
        // of real quote, an amount is worth the same.
        let thin = curve(1_000_000, 2_000_000, 1, 1);
        for (buy, exact_in) in [(true, true), (true, false), (false, true), (false, false)] {
            assert_eq!(
                spot(&thin, f, buy, 12_345, exact_in),
                spot(&r, f, buy, 12_345, exact_in)
            );
        }
        // No fee: the reserves alone.
        let free = fees(0, 0);
        assert_eq!(spot(&r, free, true, 3, true), 2);
        assert_eq!(spot(&r, free, true, 3, false), 6);
        assert_eq!(spot(&r, free, false, 3, true), 6);
        assert_eq!(spot(&r, free, false, 3, false), 1);
        // The 0.01 SOL buy the program made on this curve for
        // 86,498,694,898 tokens was worth 86,506,695,335 at the rate
        // before it.
        let sol = curve(
            937_556_518_266_435,
            107_041_627_570,
            800_000_000_000_000,
            100_000_000_000,
        );
        let worth = (10_000_000u128 * 937_556_518_266_435 * 10_000)
            .div_ceil(107_041_627_570 * 10_125) as u64;
        assert_eq!(spot(&sol, fees(95, 30), true, 10_000_000, true), worth);
        assert_eq!(worth, 86_506_695_335);
        // The program does not cap a rate. A buy at any has a price: at
        // 100 % an atom of quote buys half of what the reserves say; at
        // the most the rates can be, next to nothing.
        assert_eq!(spot(&r, fees(0, 10_000), true, 4_000, true), 1_000);
        let most = fees(u64::MAX, u64::MAX);
        assert_eq!(spot(&r, most, true, u64::MAX, true), 5_000);
        assert_eq!(spot(&r, most, true, 1, true), 1);
        assert_eq!(spot(&r, most, true, 5_001, false), u64::MAX);
        // A sale keeps something up to one basis point short of the whole,
        // and nothing from there.
        assert_eq!(spot(&r, fees(9_999, 0), false, 10_000, true), 2);
        assert_eq!(spot(&r, fees(9_999, 0), false, 1, false), 5_000);
        for all in [fees(10_000, 0), fees(5_000, 5_000), fees(95, 10_000), most] {
            for exact_in in [true, false] {
                assert_eq!(
                    at_spot(&r, all, false, 10_000, exact_in, &NothingAfter),
                    Err(Refusal::NoDepth)
                );
            }
        }
        // The largest amounts: past a u64 it is the most a u64 holds.
        assert_eq!(spot(&r, f, false, u64::MAX, true), u64::MAX);
        assert_eq!(spot(&r, f, true, u64::MAX, false), u64::MAX);
        assert_eq!(
            spot(&r, f, true, u64::MAX, true),
            ((u128::from(u64::MAX) * 10_000).div_ceil(20_200)) as u64
        );
        // The highest and the lowest rate two reserves have.
        let steep = curve(u64::MAX, 1, 1, 1);
        assert_eq!(spot(&steep, free, true, 1, true), u64::MAX);
        assert_eq!(spot(&steep, free, true, u64::MAX, false), 1);
        assert_eq!(spot(&steep, free, false, u64::MAX, true), 1);
        assert_eq!(spot(&steep, free, false, 1, false), u64::MAX);
        assert_eq!(spot(&steep, fees(9_999, 0), false, u64::MAX, true), 1);
    }

    /// **Where nothing trades one way at any amount there is no rate that
    /// way**: a complete curve and a curve with no virtual reserves, as a
    /// trade is refused; a sale on a curve that holds no quote to pay
    /// with. A curve with no real token left that is not complete sells
    /// its next atom on the pool after it, at that pool's rate, and has no
    /// depth where there is none.
    #[test]
    fn a_way_nothing_trades_has_no_spot_rate() {
        let r = curve(1_000_000, 2_000_000, 400_000, 300_000);
        let f = fees(50, 50);
        let every = [(true, true), (true, false), (false, true), (false, false)];
        let done = Reserves {
            complete: true,
            ..r
        };
        for (buy, exact_in) in every {
            assert_eq!(
                at_spot(&done, f, buy, 100, exact_in, &Pool(10, 10)),
                Err(Refusal::Inactive("the curve is complete"))
            );
            for empty in [curve(0, 1_000, 0, 0), curve(1_000, 0, 500, 0)] {
                assert!(matches!(
                    at_spot(&empty, f, buy, 100, exact_in, &Pool(10, 10)),
                    Err(Refusal::Degenerate(_))
                ));
            }
        }
        // No quote on the curve yet: nothing to pay a sale with, and a buy
        // has its rate. No sale of any size is priced there.
        let fresh = curve(1_000_000, 2_000_000, 400_000, 0);
        for exact_in in [true, false] {
            assert_eq!(
                at_spot(&fresh, f, false, 100, exact_in, &NothingAfter),
                Err(Refusal::NoDepth)
            );
            assert!(at_spot(&fresh, f, true, 100, exact_in, &NothingAfter).is_ok());
        }
        for sold in [1, 100, 10_000, 1_000_000, u64::MAX] {
            assert!(price(&fresh, f, Trade::Sell(sold), &NothingAfter).is_err());
        }
        assert!(at_spot(
            &curve(1_000_000, 2_000_000, 400_000, 1),
            f,
            false,
            100,
            true,
            &NothingAfter
        )
        .is_ok());
        // No real token left, and not complete: a state no trade leaves.
        // With nothing after the curve no buy is priced, and there is no
        // rate; with a pool after it, the rate is the pool's.
        let sold_out = curve(1_000_000, 2_000_000, 0, 300_000);
        let pool = Pool(3_000_000_000_000, 1_000_000_000_000);
        for exact_in in [true, false] {
            assert_eq!(
                at_spot(&sold_out, f, true, 100, exact_in, &NothingAfter),
                Err(Refusal::NoDepth)
            );
            assert!(at_spot(&sold_out, f, false, 100, exact_in, &pool).is_ok());
        }
        assert_eq!(at_spot(&sold_out, f, true, 10_100, true, &pool), Ok(30_000));
        assert_eq!(
            at_spot(&sold_out, f, true, 30_000, false, &pool),
            Ok(10_100)
        );
        // The buy of that state is priced on the pool, less the atoms the
        // curve's part takes: under the rate, and within a part in a
        // thousand of it.
        let bought = amount_past(&sold_out, f, Trade::BuyExactIn(1_010_000), &pool);
        let worth = at_spot(&sold_out, f, true, 1_010_000, true, &pool).unwrap();
        assert!(
            bought < worth && worth - bought < worth / 1_000,
            "{bought} {worth}"
        );
        assert_eq!(worth, 3_000_000);
        for empty in [Pool(1_000, 0), Pool(0, 1_000)] {
            assert_eq!(
                at_spot(&sold_out, f, true, 100, true, &empty),
                Err(Refusal::Degenerate(
                    "the pool after the curve has an empty side"
                ))
            );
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

    /// **No trade the curve fills beats the spot rate, and a small one
    /// meets it**, on reserves, rates and amounts of every size. A buy of
    /// `a` falls short of what `a` is worth by its share of the virtual
    /// quote (`a / vq` of the answer), by what four atoms of quote are
    /// worth (the net rounded down, the shares rounded up past it, the
    /// atom it is priced short of) and by the atom its tokens are rounded
    /// down by. A sale of `t` falls short by its share of the virtual
    /// tokens and by four atoms. A pinned buy takes no less than its
    /// tokens cost.
    #[test]
    fn no_trade_on_the_curve_beats_the_spot_rate_and_a_small_one_meets_it() {
        let mut rng = Xorshift(0x5907_0000_0000_0003);
        let (mut bought, mut sold, mut pinned, mut met) = (0u32, 0u32, 0u32, 0u32);
        for round in 0..200_000u32 {
            let (vt, vq) = (rng.sized().max(1), rng.sized().max(1));
            let r = curve(vt, vq, vt.min(rng.sized().max(1)), vq.min(rng.sized()));
            let rate = |rng: &mut Xorshift| match round % 4 {
                0 => rng.sized(),
                _ => rng.next() % 400,
            };
            let f = fees(rate(&mut rng), rate(&mut rng));
            let amount = rng.sized().max(1);
            let (tokens, quote) = (u128::from(vt), u128::from(vq));
            let small = |reserve: u128| u128::from(amount) * 1_000_000 <= reserve;

            let worth = spot(&r, f, true, amount, true);
            assert!(worth >= 1);
            if let Ok(trade) = price(&r, f, Trade::BuyExactIn(amount), &NothingAfter) {
                assert!(trade.amount <= worth, "{amount} on {r:?} at {f:?}");
                bought += 1;
                if worth != u64::MAX {
                    let share = (u128::from(worth) * u128::from(amount)).div_ceil(quote);
                    let atoms = 4 * tokens.div_ceil(quote) + 1;
                    assert!(
                        u128::from(worth - trade.amount) <= share + atoms,
                        "{amount} on {r:?} at {f:?}: {} under {worth}",
                        trade.amount
                    );
                    if small(quote) {
                        assert!(share <= u128::from(worth).div_ceil(1_000_000));
                        met += 1;
                    }
                }
            }
            let cost = spot(&r, f, true, amount, false);
            if let Ok(trade) = price(&r, f, Trade::BuyExactOut(amount), &NothingAfter) {
                assert!(trade.amount >= cost, "{amount} out of {r:?} at {f:?}");
                pinned += 1;
            }
            let Ok(worth) = at_spot(&r, f, false, amount, true, &NothingAfter) else {
                assert!(f.total() >= 10_000 || r.real_quote == 0);
                continue;
            };
            if let Ok(trade) = price(&r, f, Trade::Sell(amount), &NothingAfter) {
                assert!(trade.amount <= worth, "{amount} sold on {r:?} at {f:?}");
                sold += 1;
                if worth != u64::MAX {
                    let share = (u128::from(worth) * u128::from(amount)).div_ceil(tokens);
                    assert!(
                        u128::from(worth - trade.amount) <= share + 4,
                        "{amount} sold on {r:?} at {f:?}: {} under {worth}",
                        trade.amount
                    );
                    if small(tokens) {
                        assert!(share <= u128::from(worth).div_ceil(1_000_000));
                        met += 1;
                    }
                }
            }
        }
        assert!(
            bought > 20_000 && sold > 20_000 && pinned > 10_000 && met > 2_000,
            "bought {bought}, sold {sold}, pinned {pinned}, met {met}"
        );
    }

    /// **A buy past the curve's last token can beat the curve's rate.** The
    /// rest of its budget is priced on the pool the migration opens, and
    /// that pool's price is not the curve's: on the curve the program left
    /// at 279,900,000,000,000 virtual tokens against 115,005,359,541
    /// lamports it opens a pool of 206,900,000,000,000 against
    /// 84,990,359,540, where a lamport buys 2,434.4 tokens and the curve's
    /// last sold 2,433.8: a quarter of a thousandth apart. A curve one
    /// token short of that end prices a buy of 0.01 SOL at the pool's
    /// price almost whole, and so small a buy moves that pool by half as
    /// much: it pays more than the amount is worth at the curve's rate, by
    /// about a part in ten thousand. A buy of one SOL moves the pool by
    /// more than the two prices differ and stays under the rate, and so
    /// does the buy the program made past a fiftieth of a curve.
    #[test]
    fn a_buy_past_the_last_token_can_beat_the_curves_rate() {
        let f = fees(95, 30);
        let pool = Pool(206_900_000_000_000, 84_990_359_540);
        let near_its_end = curve(
            279_900_001_000_000,
            115_005_359_130,
            1_000_000,
            85_005_359_130,
        );
        let spend = 10_000_000;
        let paid = amount_past(&near_its_end, f, Trade::BuyExactIn(spend), &pool);
        let worth = at_spot(&near_its_end, f, true, spend, true, &pool).unwrap();
        assert!(paid > worth, "{paid} {worth}");
        assert_eq!((paid, worth), (24_040_593_231, 24_037_527_253));
        assert!((paid - worth) * 10_000 < worth * 3);
        // No more than at the better of the two prices: a buy is paid no
        // more than its answer times the pool's price over the curve's,
        // `paid · pool quote · vt ≤ worth · pool tokens · vq`.
        let at_the_better = |paid: u64, worth: u64, pool: &Pool| {
            let (vt, vq) = (279_900_001_000_000u128, 115_005_359_130u128);
            dad_num::U256::mul3(paid.into(), pool.1.into(), vt).unwrap()
                <= dad_num::U256::mul3(worth.into(), pool.0.into(), vq).unwrap()
        };
        assert!(at_the_better(paid, worth, &pool));
        // The pool is opened with what the curve's token account holds
        // beyond its real tokens, and anyone can send tokens there. With
        // ten times as many the curve's rate is what it was, and the buy
        // is paid ten times its answer: the two prices have no fixed
        // distance.
        let richer = Pool(10 * pool.0, pool.1);
        let paid_more = amount_past(&near_its_end, f, Trade::BuyExactIn(spend), &richer);
        assert_eq!(
            at_spot(&near_its_end, f, true, spend, true, &richer),
            Ok(worth)
        );
        assert!(paid_more > 10 * worth && paid_more < 11 * worth);
        assert!(at_the_better(paid_more, worth, &richer));
        assert!(!at_the_better(paid_more, worth, &pool));
        // One SOL moves the pool it goes on to by more than that.
        let paid = amount_past(&near_its_end, f, Trade::BuyExactIn(100 * spend), &pool);
        let worth = at_spot(&near_its_end, f, true, 100 * spend, true, &pool).unwrap();
        assert!(paid < worth, "{paid} {worth}");
        // What the curve itself fills stays under its rate, to the last
        // token.
        let last = price(&near_its_end, f, Trade::BuyExactOut(1_000_000), &pool).unwrap();
        assert!(last.amount >= at_spot(&near_its_end, f, true, 1_000_000, false, &pool).unwrap());
        // With 5,734,240,575,806 tokens still on the curve, the buy the
        // program made past them paid under the curve's rate.
        let r = curve(
            285_634_240_575_806,
            112_696_573_319,
            5_734_240_575_806,
            82_696_573_319,
        );
        let paid = amount_past(&r, f, Trade::BuyExactIn(2_533_576_603), &pool);
        let worth = at_spot(&r, f, true, 2_533_576_603, true, &pool).unwrap();
        assert_eq!(paid, 5_734_240_575_806 + 470_013_405_798);
        assert!(paid < worth, "{paid} {worth}");
    }

    /// A sale moves the curve the other way, and a reserve that would leave
    /// a u64 is no curve.
    #[test]
    fn the_curve_after_a_trade_moves_by_what_the_trade_moved() {
        let r = curve(1_000_000, 2_000_000, 400_000, 300_000);
        let buy = Moved {
            buy: true,
            tokens: 1_000,
            quote: 2_500,
            vault: 1_000,
        };
        assert_eq!(
            r.after(&buy),
            Some(curve(999_000, 2_002_500, 399_000, 302_500))
        );
        let sale = Moved {
            buy: false,
            tokens: 1_000,
            quote: 2_500,
            vault: 1_000,
        };
        assert_eq!(
            r.after(&sale),
            Some(curve(1_001_000, 1_997_500, 401_000, 297_500))
        );
        let too_much = Moved {
            quote: 300_001,
            ..sale
        };
        assert_eq!(r.after(&too_much), None);
        let past = Moved {
            tokens: 400_001,
            ..buy
        };
        assert_eq!(r.after(&past), None);
    }
}
