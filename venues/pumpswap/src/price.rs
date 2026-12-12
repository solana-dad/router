//! **What a swap on a pool pays**: the program's arithmetic, on numbers.
//!
//! A pool is a constant product of its base vault and its *effective* quote
//! reserve: the quote vault's balance plus the pool's signed virtual
//! reserve. Fees are charged on the quote the pool moves, each share
//! rounded up on its own.
//!
//! - **A buy that spends an exact amount.** The program takes
//!   `net₀ = ⌊spend · 10⁴ / (10⁴ + bps)⌋`, charges each fee on it, and
//!   gives the pool the smaller of `net₀` and `spend − fees`. The pool pays
//!   `⌊B · (net − 1) / (Q + net − 1)⌋`, priced on one atom less.
//! - **A buy of an exact amount of base `b`.** The pool takes
//!   `⌈Q · b / (B − b)⌉`, and the trader pays it and its fees.
//! - **A sale of `x` of base.** The pool pays `⌊Q · x / (B + x)⌋`, and the
//!   trader receives it less its fees. What leaves the vault is that
//!   amount less the liquidity providers' share, which stays: a sale whose
//!   outflow passes what the vault holds of the pool's own is one the pool
//!   cannot pay, whatever its effective reserve says.
//!
//! A vault is a token account: a swap that would carry one past the most a
//! balance can be is refused by the token program. A sale adds what is
//! sold to the base vault, exactly. A buy adds to the quote vault at most
//! what the trader pays: the program sends part of the fees elsewhere, and
//! a buy within its fees of that edge is refused here though the program
//! would run it.
//!
//! Before a swap moves it the pool's price is `B / Q`, a buy's fees come
//! on top of what prices it and a sale's out of what it pays:
//! [`at_spot`] is an amount at that rate, with none of a swap's own
//! roundings.
//!
//! Nothing here reads an account: the reserves and the fees come in as
//! numbers.

use dad_num::rate::at_ratio;
use dad_venue::Refusal;

use crate::accounts::Fees;

/// A pool's reserves at one moment.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Reserves {
    /// The base vault's balance.
    pub base: u64,
    /// The effective quote reserve the price is computed on: the quote
    /// vault's balance plus the pool's virtual reserve.
    pub quote: u64,
    /// What a sale can be paid out of: the quote vault's balance less the
    /// fees it holds until they are swept.
    pub payable: u64,
    /// The quote vault's balance: what a buy adds to it must leave it a
    /// balance.
    pub vault: u64,
}

/// One swap on a pool.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Trade {
    /// Spend exactly this much quote, fees included.
    BuyExactIn(u64),
    /// Receive exactly this much base.
    BuyExactOut(u64),
    /// Sell exactly this much base.
    Sell(u64),
}

/// What a swap pays.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Priced {
    /// [`Trade::BuyExactIn`] and [`Trade::Sell`]: what the trader receives.
    /// [`Trade::BuyExactOut`]: what the trader pays.
    pub amount: u64,
    /// The three fees charged, in the quote.
    pub fee: u64,
    /// The quote the pool's price moved by: what entered its effective
    /// reserve for the base it gave (a buy), or left it for the base it
    /// took (a sale), fees apart.
    pub quote: u64,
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

/// **What prices a buy that spends `spend`**, and the fees it is charged:
/// `(net, fees)`. The fees are those of `net₀ = ⌊spend · 10⁴ / (10⁴ +
/// bps)⌋`, and `net` is `net₀` less what `net₀` and its fees are over the
/// spend. Not the largest `net` with `net + fees(net) ≤ spend`, which can
/// be an atom more: the program computes `net₀` first and never looks for
/// a better one. `None` past a u64.
pub fn net_of_spend(fees: Fees, spend: u64) -> Option<(u64, u64)> {
    let whole = BPS.checked_add(u128::from(fees.total()))?;
    let net = u64::try_from(u128::from(spend) * BPS / whole).ok()?;
    let charged = charged_on(fees, net)?;
    Some((net.min(spend.saturating_sub(charged)), charged))
}

/// **A pool's market cap**, in atoms of its quote, as the fee program
/// tiers it: `⌊Q · supply / B⌋` on the effective quote reserve. `None`
/// for a pool with no base.
pub fn market_cap(reserves: &Reserves, supply: u64) -> Option<u128> {
    (u128::from(reserves.quote) * u128::from(supply)).checked_div(u128::from(reserves.base))
}

/// A vault holding `held` takes `more` and is still a balance, or the pool
/// has no depth for the swap.
fn fits(held: u64, more: u64) -> Result<(), Refusal> {
    held.checked_add(more).map(|_| ()).ok_or(Refusal::NoDepth)
}

/// **What `trade` pays on `reserves` at `fees`.**
pub fn price(reserves: &Reserves, fees: Fees, trade: Trade) -> Result<Priced, Refusal> {
    let (base, quote) = (u128::from(reserves.base), u128::from(reserves.quote));
    if base == 0 || quote == 0 {
        return Err(Refusal::NoDepth);
    }
    let priced = match trade {
        Trade::BuyExactIn(spend) => {
            let (net, fee) = net_of_spend(fees, spend).ok_or(WIDE)?;
            // The two are the spend at most: their sum fits.
            fits(reserves.vault, net + fee)?;
            // Priced on one atom less than entered. Below the base
            // reserve: it fits.
            let entered = u128::from(net.saturating_sub(1));
            Priced {
                amount: (base * entered / (quote + entered)) as u64,
                fee,
                quote: net,
            }
        }
        Trade::BuyExactOut(out) => {
            let left = reserves
                .base
                .checked_sub(out)
                .filter(|left| *left > 0)
                .ok_or(Refusal::NoDepth)?;
            let cost = (quote * u128::from(out)).div_ceil(u128::from(left));
            let cost = u64::try_from(cost).map_err(|_| Refusal::NoDepth)?;
            let fee = charged_on(fees, cost).ok_or(WIDE)?;
            let amount = cost.checked_add(fee).ok_or(Refusal::NoDepth)?;
            fits(reserves.vault, amount)?;
            Priced {
                amount,
                fee,
                quote: cost,
            }
        }
        Trade::Sell(sold) => {
            fits(reserves.base, sold)?;
            // Below the effective reserve: it fits.
            let gross = (quote * u128::from(sold) / (base + u128::from(sold))) as u64;
            let fee = charged_on(fees, gross).ok_or(WIDE)?;
            let stays = share(gross, fees.lp).ok_or(WIDE)?;
            // What leaves the vault: the trader's part and the fees that
            // are not the liquidity providers'.
            if gross.saturating_sub(stays) > reserves.payable {
                return Err(Refusal::NoDepth);
            }
            Priced {
                amount: gross.checked_sub(fee).ok_or(Refusal::NoDepth)?,
                fee,
                quote: gross,
            }
        }
    };
    if priced.amount == 0 {
        return Err(Refusal::NoDepth);
    }
    Ok(priced)
}

/// **`amount` at the pool's price before a swap moves it**, the fees
/// taken: what [`price`] pays for an atom as its amount goes to nothing.
///
/// - a buy (the quote goes in): `B · 10⁴ / (Q · (10⁴ + bps))` of base for
///   an atom of quote, the three rates together on top of what prices it;
/// - a sale (the base goes in): `Q · (10⁴ − bps) / (B · 10⁴)` of quote for
///   an atom of base, the three rates together out of what it pays.
///
/// With `exact_in`, what `amount` of the input is worth, `⌈amount ·
/// rate⌉`; otherwise what `amount` of the output costs, `⌊amount /
/// rate⌋`, on a sale too, where the program pins no output. One division
/// of the whole products, [`u64::MAX`] past a u64. The atoms of a swap
/// are not in it: each share of a fee rounded up, the net of a spend
/// rounded down, the atom a buy is priced short of.
///
/// [`Refusal::NoDepth`] where nothing trades that way at any amount: a
/// side with nothing; a buy into a quote vault at the most a balance can
/// be; a sale into such a base vault, out of a vault that holds nothing of
/// the pool's own, or at rates that leave nothing of what it pays.
pub fn at_spot(
    reserves: &Reserves,
    fees: Fees,
    buy: bool,
    amount: u64,
    exact_in: bool,
) -> Result<u64, Refusal> {
    let (base, quote) = (u128::from(reserves.base), u128::from(reserves.quote));
    if base == 0 || quote == 0 {
        return Err(Refusal::NoDepth);
    }
    let amount = u128::from(amount);
    let bps = u128::from(fees.total());
    let answer = if buy {
        if reserves.vault == u64::MAX {
            return Err(Refusal::NoDepth);
        }
        let whole = BPS + bps;
        if exact_in {
            at_ratio(amount * BPS, base, quote, whole, true)
        } else {
            at_ratio(amount * quote, whole, base, BPS, false)
        }
    } else {
        let kept = BPS.checked_sub(bps).filter(|kept| *kept > 0);
        let Some(kept) = kept.filter(|_| reserves.payable > 0 && reserves.base < u64::MAX) else {
            return Err(Refusal::NoDepth);
        };
        if exact_in {
            at_ratio(amount * kept, quote, base, BPS, true)
        } else {
            at_ratio(amount * BPS, base, quote, kept, false)
        }
    };
    answer.ok_or(Refusal::NoDepth)
}

#[cfg(test)]
mod tests {
    use super::*;

    const fn fees(lp: u64, protocol: u64, creator: u64) -> Fees {
        Fees {
            lp,
            protocol,
            creator,
        }
    }

    const fn pool(base: u64, quote: u64) -> Reserves {
        Reserves {
            base,
            quote,
            payable: quote,
            vault: quote,
        }
    }

    fn priced(r: &Reserves, f: Fees, trade: Trade) -> (u64, u64) {
        let p = price(r, f, trade).unwrap();
        (p.amount, p.fee)
    }

    /// Each share is rounded up alone: 9,620,009,619 at 95 and 300 basis
    /// points pays 91,390,092 and 288,600,289, one atom more than the two
    /// rates summed and rounded once.
    #[test]
    fn each_share_rounds_up_on_its_own() {
        let f = fees(0, 95, 300);
        assert_eq!(charged_on(f, 9_620_009_619), Some(91_390_092 + 288_600_289));
        assert_eq!(
            (9_620_009_619u128 * 395).div_ceil(10_000) as u64 + 1,
            91_390_092 + 288_600_289
        );
        // All three, each its own: 1,001 at 1, 2 and 3 basis points is one
        // atom each.
        assert_eq!(charged_on(fees(1, 2, 3), 1_001), Some(3));
        assert_eq!(charged_on(fees(1, 0, 0), 10_000), Some(1));
        assert_eq!(charged_on(fees(0, 1, 0), 10_001), Some(2));
        assert_eq!(charged_on(fees(0, 0, 1), 20_001), Some(3));
        assert_eq!(charged_on(fees(0, 0, 0), u64::MAX), Some(0));
        // A rate past any payout does not wrap.
        assert_eq!(charged_on(fees(0, u64::MAX, 0), u64::MAX), None);
        assert_eq!(charged_on(fees(u64::MAX, 0, 0), u64::MAX), None);
        assert_eq!(charged_on(fees(0, 0, u64::MAX), u64::MAX), None);
        assert_eq!(charged_on(fees(6_000, 6_000, 6_000), u64::MAX), None);
    }

    /// The net of a spend is `net₀`, or less where `net₀` and its fees are
    /// over the spend: at 20, 5 and 95 basis points a spend of 162,240 is
    /// 160,316 by the division, whose fees of 321, 81 and 1,524 leave room
    /// for 160,314 only. The fees are `net₀`'s either way.
    #[test]
    fn the_net_of_a_spend_is_what_its_fees_leave() {
        let f = fees(20, 5, 95);
        assert_eq!(162_240u128 * 10_000 / 10_120, 160_316);
        assert_eq!(charged_on(f, 160_316), Some(321 + 81 + 1_524));
        assert_eq!(net_of_spend(f, 162_240), Some((160_314, 1_926)));
        // The largest net that fits with its own fees is an atom more.
        assert_eq!(charged_on(f, 160_315), Some(321 + 81 + 1_523));
        let f = fees(2, 93, 30);
        assert_eq!(net_of_spend(f, 100_000_000), Some((98_765_430, 1_234_570)));
        assert_eq!(net_of_spend(f, 1_000), Some((986, 14)));
        assert_eq!(net_of_spend(f, 81), Some((78, 3)));
        // Where `net₀` and its fees fit under the spend they are what is
        // taken, and the atom over stays with the trader: 10,126 at these
        // rates, and 4,013 at 25 and 5, as the program ran them.
        assert_eq!(net_of_spend(f, 10_125), Some((10_000, 125)));
        assert_eq!(net_of_spend(f, 10_126), Some((10_000, 125)));
        assert_eq!(net_of_spend(f, 10_127), Some((9_999, 128)));
        assert_eq!(net_of_spend(fees(25, 5, 0), 4_013), Some((4_000, 12)));
        assert_eq!(net_of_spend(fees(25, 5, 0), 4_014), Some((4_000, 14)));
        // No fee: the spend, whole.
        assert_eq!(net_of_spend(fees(0, 0, 0), 12_345), Some((12_345, 0)));
        assert_eq!(net_of_spend(f, 0), Some((0, 0)));
        // A spend the fees eat whole, and rates past any spend.
        assert_eq!(net_of_spend(fees(0, u64::MAX, 0), 1_000), Some((0, 0)));
        assert_eq!(
            net_of_spend(fees(u64::MAX, u64::MAX, 1), 1_000),
            Some((0, 0))
        );
        assert_eq!(
            net_of_spend(f, u64::MAX).map(|(net, _)| net < u64::MAX),
            Some(true)
        );
    }

    /// A buy is priced on one atom less than its net: a pool of one
    /// thousand against one thousand gives ⌊1000·98/1098⌋ for a net of 99.
    #[test]
    fn a_buy_is_priced_on_one_atom_less_than_its_net() {
        let r = pool(1_000, 1_000);
        // No fees: the net is the spend.
        assert_eq!(priced(&r, fees(0, 0, 0), Trade::BuyExactIn(99)), (89, 0));
        assert_eq!(1_000u64 * 98 / 1_098, 89);
        assert_eq!(1_000u64 * 99 / 1_099, 90);
        // With fees the net is what they leave: 10,100 at one percent in
        // all is 10,000 net and 100 in fees, and 9,999 is what is priced.
        let r = pool(1_000_000, 1_000_000);
        assert_eq!(
            priced(&r, fees(20, 30, 50), Trade::BuyExactIn(10_100)),
            (9_900, 100)
        );
        assert_eq!(1_000_000u128 * 9_999 / 1_009_999, 9_900);
        // 10,201 is 10,100 by the division, whose fees of 21, 31 and 51
        // leave 10,098: 10,097 is what is priced.
        assert_eq!(
            priced(&r, fees(20, 30, 50), Trade::BuyExactIn(10_201)),
            (9_996, 103)
        );
        assert_eq!(1_000_000u128 * 10_097 / 1_010_097, 9_996);
        // A net of one atom prices nothing, and buys nothing.
        assert_eq!(
            price(&r, fees(0, 0, 0), Trade::BuyExactIn(1)),
            Err(Refusal::NoDepth)
        );
        assert_eq!(priced(&r, fees(0, 0, 0), Trade::BuyExactIn(3)), (1, 0));
    }

    /// A pinned buy takes the ceiling of what the base costs, and its fees
    /// on that: 100 of a thousand against a thousand cost ⌈100000/900⌉.
    #[test]
    fn a_pinned_buy_takes_the_ceiling_and_its_fees() {
        let r = pool(1_000, 1_000);
        assert_eq!(priced(&r, fees(0, 0, 0), Trade::BuyExactOut(100)), (112, 0));
        assert_eq!(100_000u64.div_ceil(900), 112);
        assert_eq!(
            priced(&r, fees(100, 100, 100), Trade::BuyExactOut(100)),
            (112 + 6, 6)
        );
        // Where the division is exact nothing is added.
        assert_eq!(
            priced(&r, fees(0, 0, 0), Trade::BuyExactOut(500)),
            (1_000, 0)
        );
        // All but one atom of the base can be bought; all of it, and more,
        // cannot.
        assert_eq!(
            priced(&r, fees(0, 0, 0), Trade::BuyExactOut(999)),
            (999_000, 0)
        );
        for all_or_more in [1_000, 1_001, u64::MAX] {
            assert_eq!(
                price(&r, fees(0, 0, 0), Trade::BuyExactOut(all_or_more)),
                Err(Refusal::NoDepth)
            );
        }
        // A cost past a u64, and a cost whose fees are.
        let deep = pool(u64::MAX, u64::MAX);
        assert_eq!(
            price(&deep, fees(0, 0, 0), Trade::BuyExactOut(u64::MAX - 1)),
            Err(Refusal::NoDepth)
        );
        let r = pool(4, u64::MAX / 2);
        assert_eq!(
            priced(&r, fees(0, 0, 0), Trade::BuyExactOut(2)),
            (u64::MAX / 2, 0)
        );
        assert_eq!(
            price(&r, fees(0, 0, 10_001), Trade::BuyExactOut(2)),
            Err(Refusal::NoDepth)
        );
        assert_eq!(
            price(&r, fees(0, 0, u64::MAX), Trade::BuyExactOut(2)),
            Err(WIDE)
        );
    }

    /// A sale pays the floor of the constant product, less its fees.
    #[test]
    fn a_sale_pays_the_floor_less_its_fees() {
        let r = pool(1_000, 1_000);
        assert_eq!(priced(&r, fees(0, 0, 0), Trade::Sell(100)), (90, 0));
        assert_eq!(100_000u64 / 1_100, 90);
        // Each fee on the gross, rounded up: three atoms of 90.
        assert_eq!(priced(&r, fees(100, 100, 100), Trade::Sell(100)), (87, 3));
        // A sale that pays nothing after its fees is no sale.
        assert_eq!(
            price(&r, fees(0, 0, 0), Trade::Sell(1)),
            Err(Refusal::NoDepth)
        );
        assert_eq!(
            price(&r, fees(5_000, 5_000, 0), Trade::Sell(100)),
            Err(Refusal::NoDepth)
        );
        // Fees past the gross.
        assert_eq!(
            price(&r, fees(5_000, 5_000, 1), Trade::Sell(100)),
            Err(Refusal::NoDepth)
        );
        // A fee past a u64: half a million gross at a rate past any.
        let r = pool(1_000_000, 1_000_000);
        for wide in [
            fees(u64::MAX, 0, 0),
            fees(0, u64::MAX, 0),
            fees(0, 0, u64::MAX),
        ] {
            assert_eq!(price(&r, wide, Trade::Sell(1_000_000)), Err(WIDE));
        }
        // The largest sale there is: the one that fills the base vault.
        let deep = pool(u64::MAX / 2 + 1, u64::MAX);
        assert_eq!(
            priced(&deep, fees(0, 0, 0), Trade::Sell(u64::MAX / 2)),
            (u64::MAX / 2, 0)
        );
    }

    /// **A sale is paid out of the vault, not out of the effective
    /// reserve.** What leaves the vault is the gross less the liquidity
    /// providers' share: at the atom the vault holds of its own the sale
    /// is paid, one atom past it there is no depth.
    #[test]
    fn a_sale_the_vault_cannot_pay_has_no_depth() {
        let f = fees(100, 50, 50);
        let with = |payable: u64| Reserves {
            base: 1_000_000,
            quote: 1_000_000,
            payable,
            vault: 1_000_000,
        };
        // 500,000 gross; 5,000 stay with the pool: 495,000 leave.
        let sale = Trade::Sell(1_000_000);
        assert_eq!(priced(&with(1_000_000), f, sale), (490_000, 10_000));
        assert_eq!(priced(&with(495_000), f, sale), (490_000, 10_000));
        assert_eq!(price(&with(494_999), f, sale), Err(Refusal::NoDepth));
        assert_eq!(price(&with(0), f, sale), Err(Refusal::NoDepth));
        // With no liquidity providers' share the whole gross leaves.
        let f = fees(0, 50, 50);
        assert_eq!(priced(&with(500_000), f, sale), (495_000, 5_000));
        assert_eq!(price(&with(499_999), f, sale), Err(Refusal::NoDepth));
        // A buy does not read what the vault can pay.
        assert!(price(&with(0), f, Trade::BuyExactIn(10_000)).is_ok());
        assert!(price(&with(0), f, Trade::BuyExactOut(10_000)).is_ok());
    }

    /// **A vault is a balance after the swap too.** A buy whose payment
    /// would carry the quote vault past the most a balance can be has no
    /// depth, whichever amount it pins, and a sale that would carry the
    /// base vault past it: at the last atom that fits they are priced.
    #[test]
    fn a_swap_that_carries_a_vault_past_a_balance_has_no_depth() {
        let f = fees(20, 30, 50);
        // A pool priced on a million of quote whose vault is all but
        // 10,100 atoms of the most a balance can be.
        let with = |room: u64| Reserves {
            base: 1_000_000,
            quote: 1_000_000,
            payable: 1_000_000,
            vault: u64::MAX - room,
        };
        // 10,100 is 10,000 and its fees of 100: all of it may enter.
        let spend = Trade::BuyExactIn(10_100);
        assert_eq!(priced(&with(10_100), f, spend), (9_900, 100));
        assert_eq!(price(&with(10_099), f, spend), Err(Refusal::NoDepth));
        // What counts is what is taken, not the spend: of 10,101 the
        // program leaves an atom with the trader.
        assert_eq!(net_of_spend(f, 10_101), Some((10_000, 100)));
        assert_eq!(
            priced(&with(10_100), f, Trade::BuyExactIn(10_101)),
            (9_900, 100)
        );
        // The same base pinned costs 9,999 and fees of 100.
        let pinned = Trade::BuyExactOut(9_900);
        assert_eq!(priced(&with(10_099), f, pinned), (10_099, 100));
        assert_eq!(price(&with(10_098), f, pinned), Err(Refusal::NoDepth));
        assert_eq!(price(&with(0), f, pinned), Err(Refusal::NoDepth));
        // A sale does not add to the quote vault.
        assert_eq!(priced(&with(0), f, Trade::Sell(10_000)), (9_800, 100));
        // The base vault takes what is sold, to the atom.
        let full = |room: u64| Reserves {
            base: u64::MAX - room,
            quote: u64::MAX,
            payable: u64::MAX,
            vault: 0,
        };
        assert_eq!(priced(&full(1_000), f, Trade::Sell(1_000)), (990, 10));
        assert_eq!(
            price(&full(999), f, Trade::Sell(1_000)),
            Err(Refusal::NoDepth)
        );
        assert_eq!(price(&full(0), f, Trade::Sell(1)), Err(Refusal::NoDepth));
        // A buy does not add to the base vault.
        assert!(price(&full(0), f, Trade::BuyExactIn(10_100)).is_ok());
    }

    /// A pool with a side at zero prices nothing, either way.
    #[test]
    fn a_pool_with_an_empty_side_has_no_depth() {
        for r in [pool(0, 1_000), pool(1_000, 0), pool(0, 0)] {
            for trade in [
                Trade::BuyExactIn(100),
                Trade::BuyExactOut(100),
                Trade::Sell(100),
            ] {
                assert_eq!(
                    price(&r, fees(20, 5, 5), trade),
                    Err(Refusal::NoDepth),
                    "{r:?} {trade:?}"
                );
            }
        }
    }

    /// The quote the price moved by is what the next swap's reserve grew
    /// or shrank by, fees apart.
    #[test]
    fn a_swap_says_what_it_moved() {
        let r = pool(1_000_000, 1_000_000);
        let f = fees(20, 30, 50);
        assert_eq!(
            price(&r, f, Trade::BuyExactIn(10_100)).unwrap().quote,
            10_000
        );
        let pinned = price(&r, f, Trade::BuyExactOut(10_000)).unwrap();
        assert_eq!(pinned.quote, 10_102);
        assert_eq!(pinned.amount, pinned.quote + pinned.fee);
        let sold = price(&r, f, Trade::Sell(10_000)).unwrap();
        assert_eq!(sold.quote, 9_900);
        assert_eq!(sold.amount, sold.quote - sold.fee);
    }

    fn spot(r: &Reserves, f: Fees, buy: bool, amount: u64, exact_in: bool) -> u64 {
        at_spot(r, f, buy, amount, exact_in).unwrap()
    }

    /// **An amount at the price before the swap**: the two reserves and
    /// the three rates together, whole, rounded once and toward the
    /// trader. A buy's fees are on top of what prices it, a sale's out of
    /// what it pays.
    #[test]
    fn the_spot_rate_is_the_two_reserves_and_the_three_rates() {
        // A million of base against two million of quote, at one percent
        // in all: an atom of quote buys 1/2.02 of base, and an atom of
        // base sells for 1.98 of quote.
        let r = pool(1_000_000, 2_000_000);
        let f = fees(20, 30, 50);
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
        // The swaps of the same amounts pay less: the price moved, each
        // share was rounded up, and a buy is priced an atom short.
        assert_eq!(priced(&r, f, Trade::BuyExactIn(20_200)), (9_900, 200));
        assert_eq!(priced(&r, f, Trade::Sell(10_000)), (19_601, 200));
        assert_eq!(priced(&r, f, Trade::BuyExactOut(10_000)), (20_407, 204));
        // No fee: the reserves alone.
        let free = fees(0, 0, 0);
        assert_eq!(spot(&r, free, true, 3, true), 2);
        assert_eq!(spot(&r, free, true, 3, false), 6);
        assert_eq!(spot(&r, free, false, 3, true), 6);
        assert_eq!(spot(&r, free, false, 3, false), 1);
        // The rates are not capped. A buy at any of them has a price: at
        // 100 % an atom of quote buys half of what the reserves say, and
        // at the most three rates can be next to nothing.
        assert_eq!(spot(&r, fees(0, 10_000, 0), true, 4_000, true), 1_000);
        let most = fees(u64::MAX, u64::MAX, u64::MAX);
        assert_eq!(spot(&r, most, true, u64::MAX, true), 5_000);
        assert_eq!(spot(&r, most, true, 1, true), 1);
        assert_eq!(spot(&r, most, true, 1, false), 3_689_348_814_741_912);
        assert_eq!(spot(&r, most, true, 5_001, false), u64::MAX);
        // A sale keeps something up to one basis point short of the whole:
        // at 99.99 % ten thousand atoms of base sell for two of quote. At
        // the whole, and past it, nothing: no rate.
        assert_eq!(spot(&r, fees(9_999, 0, 0), false, 10_000, true), 2);
        assert_eq!(spot(&r, fees(9_999, 0, 0), false, 1, false), 5_000);
        for all in [fees(10_000, 0, 0), fees(5_000, 5_000, 1), most] {
            for exact_in in [true, false] {
                assert_eq!(
                    at_spot(&r, all, false, 10_000, exact_in),
                    Err(Refusal::NoDepth)
                );
            }
        }
        // The largest amounts: past a u64 it is the most a u64 holds.
        assert_eq!(spot(&r, f, false, u64::MAX, true), u64::MAX);
        assert_eq!(
            spot(&r, f, true, u64::MAX, true),
            ((u128::from(u64::MAX) * 10_000).div_ceil(20_200)) as u64
        );
        assert_eq!(spot(&r, f, true, u64::MAX, false), u64::MAX);
        // The highest and the lowest rate two reserves have: an atom
        // against the most a balance can be.
        let steep = pool(u64::MAX - 1, 1);
        assert_eq!(spot(&steep, free, true, 1, true), u64::MAX - 1);
        assert_eq!(spot(&steep, free, true, 2, true), u64::MAX);
        assert_eq!(spot(&steep, free, true, u64::MAX, false), 1);
        assert_eq!(spot(&steep, free, false, u64::MAX, true), 2);
        assert_eq!(spot(&steep, free, false, u64::MAX - 1, true), 1);
        assert_eq!(spot(&steep, f, false, 1, false), u64::MAX);
        assert_eq!(spot(&steep, fees(9_999, 0, 0), false, u64::MAX, true), 1);
    }

    /// **Where nothing trades one way at any amount there is no rate that
    /// way**, and the other way has its own: a side with nothing; a quote
    /// vault that takes no atom more; a base vault that takes none; a vault
    /// that holds nothing of the pool's own to pay a sale with.
    #[test]
    fn a_way_nothing_trades_has_no_spot_rate() {
        let f = fees(20, 30, 50);
        for r in [pool(0, 1_000), pool(1_000, 0), pool(0, 0)] {
            for (buy, exact_in) in [(true, true), (true, false), (false, true), (false, false)] {
                assert_eq!(at_spot(&r, f, buy, 100, exact_in), Err(Refusal::NoDepth));
            }
        }
        let r = pool(1_000_000, 1_000_000);
        let full_quote = Reserves {
            vault: u64::MAX,
            ..r
        };
        let full_base = Reserves {
            base: u64::MAX,
            ..r
        };
        let nothing_to_pay = Reserves { payable: 0, ..r };
        for (state, buys, sells) in [
            (r, true, true),
            (full_quote, false, true),
            (full_base, true, false),
            (nothing_to_pay, true, false),
        ] {
            for exact_in in [true, false] {
                assert_eq!(
                    at_spot(&state, f, true, 100, exact_in).is_ok(),
                    buys,
                    "{state:?}"
                );
                assert_eq!(
                    at_spot(&state, f, false, 100, exact_in).is_ok(),
                    sells,
                    "{state:?}"
                );
            }
            // And no swap that way is priced at any size.
            for amount in [1, 100, 10_000, 1_000_000, u64::MAX] {
                if !buys {
                    assert!(price(&state, f, Trade::BuyExactIn(amount)).is_err());
                    assert!(price(&state, f, Trade::BuyExactOut(amount)).is_err());
                }
                if !sells {
                    assert!(price(&state, f, Trade::Sell(amount)).is_err());
                }
            }
        }
        // One atom of room, or one atom to pay with, is a way that trades.
        let room = Reserves {
            vault: u64::MAX - 1,
            ..r
        };
        assert!(at_spot(&room, f, true, 100, true).is_ok());
        let one = Reserves { payable: 1, ..r };
        assert!(at_spot(&one, f, false, 100, true).is_ok());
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
    /// reserves, rates and amounts of every size. A buy of `a` falls
    /// short of what `a` is worth by its share of the quote reserve
    /// (`a / Q` of the answer), by what four atoms of quote are worth (the
    /// net rounded down, two of the three shares rounded up past it, the
    /// atom it is priced short of) and by the atom its output is rounded
    /// down by. A sale of `x` falls short by its share of the base reserve
    /// and by four atoms: its output and each share. A pinned buy takes no
    /// less than its output costs.
    #[test]
    fn no_swap_beats_the_spot_rate_and_a_small_one_meets_it() {
        let mut rng = Xorshift(0x5907_0000_0000_0002);
        let (mut bought, mut sold, mut pinned, mut met) = (0u32, 0u32, 0u32, 0u32);
        for round in 0..200_000u32 {
            let r = pool(rng.sized().max(1), rng.sized().max(1));
            // Rates as the fee program sets them, and any at all.
            let rate = |rng: &mut Xorshift| match round % 4 {
                0 => rng.sized(),
                _ => rng.next() % 400,
            };
            let f = fees(rate(&mut rng), rate(&mut rng), rate(&mut rng));
            let amount = rng.sized().max(1);
            let (base, quote) = (u128::from(r.base), u128::from(r.quote));
            let small = |reserve: u128| u128::from(amount) * 1_000_000 <= reserve;

            let worth = spot(&r, f, true, amount, true);
            assert!(worth >= 1);
            if let Ok(swap) = price(&r, f, Trade::BuyExactIn(amount)) {
                assert!(swap.amount <= worth, "{amount} on {r:?} at {f:?}");
                bought += 1;
                if worth != u64::MAX {
                    let share = (u128::from(worth) * u128::from(amount)).div_ceil(quote);
                    let atoms = 4 * base.div_ceil(quote) + 1;
                    assert!(
                        u128::from(worth - swap.amount) <= share + atoms,
                        "{amount} on {r:?} at {f:?}: {} under {worth}",
                        swap.amount
                    );
                    if small(quote) {
                        assert!(share <= u128::from(worth).div_ceil(1_000_000));
                        met += 1;
                    }
                }
            }
            let cost = spot(&r, f, true, amount, false);
            if let Ok(swap) = price(&r, f, Trade::BuyExactOut(amount)) {
                assert!(swap.amount >= cost, "{amount} out of {r:?} at {f:?}");
                pinned += 1;
            }
            let Ok(worth) = at_spot(&r, f, false, amount, true) else {
                assert!(f.total() >= 10_000 || r.base == u64::MAX);
                continue;
            };
            if let Ok(swap) = price(&r, f, Trade::Sell(amount)) {
                assert!(swap.amount <= worth, "{amount} sold on {r:?} at {f:?}");
                sold += 1;
                if worth != u64::MAX {
                    let share = (u128::from(worth) * u128::from(amount)).div_ceil(base);
                    assert!(
                        u128::from(worth - swap.amount) <= share + 4,
                        "{amount} sold on {r:?} at {f:?}: {} under {worth}",
                        swap.amount
                    );
                    if small(base) {
                        assert!(share <= u128::from(worth).div_ceil(1_000_000));
                        met += 1;
                    }
                }
            }
        }
        assert!(
            bought > 50_000 && sold > 50_000 && pinned > 20_000 && met > 5_000,
            "bought {bought}, sold {sold}, pinned {pinned}, met {met}"
        );
    }

    /// The market cap is the effective quote reserve times the supply over
    /// the base reserve, rounded down, in more bits than a u64.
    #[test]
    fn the_market_cap_is_the_price_of_the_whole_supply() {
        let r = pool(3, 10);
        assert_eq!(market_cap(&r, 1_000), Some(3_333));
        assert_eq!(market_cap(&pool(3, 1), 2), Some(0));
        assert_eq!(
            market_cap(&pool(1, u64::MAX), u64::MAX),
            Some(u128::from(u64::MAX) * u128::from(u64::MAX))
        );
        assert_eq!(market_cap(&pool(0, 10), 1_000), None);
        // What a sale can be paid out of is not the price.
        let lean = Reserves {
            base: 3,
            quote: 10,
            payable: 0,
            vault: 0,
        };
        assert_eq!(market_cap(&lean, 1_000), Some(3_333));
    }
}
