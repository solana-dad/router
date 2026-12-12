//! **What a swap on a pool pays**: the program's arithmetic, on numbers.
//!
//! A pool is a constant product of its two reserves. Its fees are rates
//! per million ([`RATE_DENOMINATOR`]): the trade fee, always of the input,
//! and on a pool that takes one the creator's fee, of the input or of the
//! output by the pool's side and the way of the swap.
//!
//! With the input pinned (`swap_base_input`):
//!
//! - the creator's fee on the input: one fee for both, `⌈in · (t + c) /
//!   10⁶⌉`, of which the creator's part is `⌊fee · c / (t + c)⌋` and the
//!   trade fee the rest; the pool pays `⌊net · R_out / (R_in + net)⌋` for
//!   the input net of it;
//! - the creator's fee on the output, or none: the trade fee is `⌈in · t /
//!   10⁶⌉`, the curve gives `⌊net · R_out / (R_in + net)⌋`, and the
//!   creator's fee is `⌈that · c / 10⁶⌉`, taken off it.
//!
//! With the output pinned (`swap_base_output`) each step is taken back,
//! rounded against the trader: the curve gives `⌈out · 10⁶ / (10⁶ − c)⌉`
//! where the creator's fee is on the output, the pool is owed `⌈R_in ·
//! that / (R_out − that)⌉` for it, and takes `⌈owed · 10⁶ / (10⁶ − r)⌉`,
//! with `r` the rate charged on the input.
//!
//! The protocol's and the fund's fees are shares of the trade fee,
//! rounded down: they change nothing of what a swap pays, and are what
//! the pool owes out of its input vault after it.
//!
//! Before a swap moves it the pool's price is `R_out / R_in`, and the
//! fees leave `(10⁶ − r) / 10⁶` of an input and `(10⁶ − c) / 10⁶` of what
//! the curve gives where the creator's fee is on the output: [`at_spot`]
//! is an amount at that rate, with none of a swap's own roundings.
//!
//! Nothing here reads an account.

use dad_num::U256;

/// What a rate is a part of: a million.
pub const RATE_DENOMINATOR: u64 = 1_000_000;

const WHOLE: u128 = RATE_DENOMINATOR as u128;

/// **The rates a swap is charged at**, per million.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rates {
    /// The trade fee, of the input.
    pub trade: u64,
    /// The creator's fee; zero on a pool that takes none.
    pub creator: u64,
    /// `true` where the creator's fee is taken from the input, with the
    /// trade fee; `false` where it is taken from the output.
    pub creator_on_input: bool,
    /// The protocol's and the fund's shares of the trade fee.
    pub protocol: u64,
    pub fund: u64,
}

impl Rates {
    /// The rate charged on the input: the trade fee, and the creator's
    /// where it is taken there. `None` past a u64, where the program's
    /// own sum stops.
    pub fn on_input(&self) -> Option<u64> {
        if self.creator_on_input {
            self.trade.checked_add(self.creator)
        } else {
            Some(self.trade)
        }
    }

    /// The rate charged on the output: the creator's where it is taken
    /// there, nothing otherwise.
    pub const fn on_output(&self) -> u64 {
        if self.creator_on_input {
            0
        } else {
            self.creator
        }
    }

    /// **What the fees leave of a swap**, in parts per million: of the
    /// input, and of what the curve gives for it. `None` for rates the
    /// program swaps nothing at: the whole or more on either side, and
    /// nothing at all where the creator's fee is on the input, where the
    /// program divides by the sum of the two.
    pub fn kept(&self) -> Option<(u128, u128)> {
        let on_input = self.on_input()?;
        if self.creator_on_input && on_input == 0 {
            return None;
        }
        let kept = |rate: u64| WHOLE.checked_sub(u128::from(rate)).filter(|kept| *kept > 0);
        Some((kept(on_input)?, kept(self.on_output())?))
    }
}

/// **A swap, priced**: what the pool's two vaults take and send, and the
/// fees it is charged.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Swap {
    /// What the input vault receives, the fees on the input in it.
    pub input: u64,
    /// What the output vault sends.
    pub output: u64,
    /// The trade fee, in atoms of the input.
    pub trade_fee: u64,
    /// The creator's fee: in atoms of the input where it is taken there
    /// ([`Swap::creator_on_input`]), of the output otherwise.
    pub creator_fee: u64,
    pub creator_on_input: bool,
    /// The protocol's and the fund's shares of the trade fee, in atoms of
    /// the input: with the creator's fee, what the pool owes more after
    /// the swap.
    pub protocol_fee: u64,
    pub fund_fee: u64,
}

impl Swap {
    /// **What the swap is charged in atoms of its input**: the trade fee,
    /// and the creator's where it is taken there.
    pub const fn input_fee(&self) -> u64 {
        // Both are parts of `input`: no overflow.
        if self.creator_on_input {
            self.trade_fee + self.creator_fee
        } else {
            self.trade_fee
        }
    }

    /// What the swap is charged in atoms of its output: the creator's fee
    /// where it is taken there, nothing otherwise.
    pub const fn output_fee(&self) -> u64 {
        if self.creator_on_input {
            0
        } else {
            self.creator_fee
        }
    }
}

/// `⌈amount · rate / 10⁶⌉`: a fee, rounded up. A u64 times a u64 is under
/// a u128.
fn fee_up(amount: u128, rate: u64) -> Option<u128> {
    Some(amount.checked_mul(u128::from(rate))?.div_ceil(WHOLE))
}

/// `⌊amount · rate / 10⁶⌋`: a share of a fee, rounded down.
fn share_down(amount: u128, rate: u64) -> Option<u128> {
    Some(amount.checked_mul(u128::from(rate))? / WHOLE)
}

/// The creator's part of one fee charged for the trade and the creator
/// together: `⌊fee · c / (t + c)⌋`. `None` where the two rates are zero:
/// the program divides by their sum.
fn creators_part(fee: u128, rates: &Rates, both: u64) -> Option<u128> {
    fee.checked_mul(u128::from(rates.creator))?
        .checked_div(u128::from(both))
}

/// **The least amount of which a fee at `rate` leaves `after`**: `⌈after
/// · 10⁶ / (10⁶ − rate)⌉`, and `after` itself at no rate. `None` for a
/// rate of the whole or more.
fn before_fee(after: u128, rate: u64) -> Option<u128> {
    if rate == 0 {
        return Some(after);
    }
    let kept = WHOLE
        .checked_sub(u128::from(rate))
        .filter(|kept| *kept > 0)?;
    Some(after.checked_mul(WHOLE)?.div_ceil(kept))
}

/// The swap's fees and amounts, each of which the program keeps in a u64.
fn swap(
    input: u128,
    output: u128,
    trade_fee: u128,
    creator_fee: u128,
    rates: &Rates,
) -> Option<Swap> {
    let small = |n: u128| u64::try_from(n).ok();
    Some(Swap {
        input: small(input)?,
        output: small(output)?,
        trade_fee: small(trade_fee)?,
        creator_fee: small(creator_fee)?,
        creator_on_input: rates.creator_on_input,
        protocol_fee: small(share_down(trade_fee, rates.protocol)?)?,
        fund_fee: small(share_down(trade_fee, rates.fund)?)?,
    })
}

/// **`amount_in` reaches the input vault**: what the output vault sends
/// for it, and the fees. `None` where the program has no answer: fees of
/// the whole input or more, rates of nothing where the creator's fee is
/// on the input, a pool with nothing to swap into.
pub fn exact_in(amount_in: u64, reserve_in: u64, reserve_out: u64, rates: &Rates) -> Option<Swap> {
    let amount = u128::from(amount_in);
    let (reserve_in, reserve_out) = (u128::from(reserve_in), u128::from(reserve_out));
    let curve = |net: u128| (net * reserve_out).checked_div(reserve_in + net);
    if rates.creator_on_input {
        let both = rates.on_input()?;
        let fee = fee_up(amount, both)?;
        let creator_fee = creators_part(fee, rates, both)?;
        let net = amount.checked_sub(fee)?;
        swap(amount, curve(net)?, fee - creator_fee, creator_fee, rates)
    } else {
        let trade_fee = fee_up(amount, rates.trade)?;
        let net = amount.checked_sub(trade_fee)?;
        let given = curve(net)?;
        let creator_fee = fee_up(given, rates.creator)?;
        swap(
            amount,
            given.checked_sub(creator_fee)?,
            trade_fee,
            creator_fee,
            rates,
        )
    }
}

/// **`amount_out` leaves the output vault**: what the input vault takes
/// for it, the fees in it, and the fees. `None` where the program has no
/// answer: an output of all the pool holds or more, a cost past a u64,
/// fees of the whole or more, rates of nothing where the creator's fee is
/// on the input.
pub fn exact_out(
    amount_out: u64,
    reserve_in: u64,
    reserve_out: u64,
    rates: &Rates,
) -> Option<Swap> {
    let amount = u128::from(amount_out);
    let (reserve_in, reserve_out) = (u128::from(reserve_in), u128::from(reserve_out));
    // What the curve gives: the output, and the creator's fee where it is
    // taken there.
    let given = before_fee(amount, rates.on_output())?;
    let left = reserve_out.checked_sub(given).filter(|left| *left > 0)?;
    // Under a u128: `given` is under the reserve.
    let owed = (reserve_in * given).div_ceil(left);
    let both = rates.on_input()?;
    let taken = before_fee(owed, both)?;
    let fee = taken - owed;
    if rates.creator_on_input {
        let creator_fee = creators_part(fee, rates, both)?;
        swap(taken, amount, fee - creator_fee, creator_fee, rates)
    } else {
        swap(taken, amount, fee, given - amount, rates)
    }
}

/// The quotient as a u64, [`u64::MAX`] past one, and one more where it
/// rounds up and left a remainder.
fn rounded(numerator: &U256, denominator: &U256, round_up: bool) -> Option<u64> {
    let (quotient, remainder) = numerator.div_rem(denominator)?;
    let floor = quotient
        .try_u128()
        .and_then(|q| u64::try_from(q).ok())
        .unwrap_or(u64::MAX);
    Some(if round_up && !remainder.is_zero() {
        floor.saturating_add(1)
    } else {
        floor
    })
}

/// **`amount` at the pool's price before a swap moves it**, the fees
/// taken: the rate is `R_out · (10⁶ − r) · (10⁶ − c) / (R_in · 10⁶ ·
/// 10⁶)`, with `r` the rate charged on the input and `c` the one charged
/// on the output: what [`exact_in`] pays for an atom as its amount goes to
/// nothing.
///
/// - `exact_in`: what `amount` of the input is worth, `⌈amount · rate⌉`;
/// - otherwise: what `amount` of the output costs, `⌊amount / rate⌋`.
///
/// One division of the whole products, in 256 bits, rounded once,
/// [`u64::MAX`] past a u64. The fees are the rates themselves: the atoms
/// [`exact_in`] rounds them up by are a swap's, not the price's. `None`
/// where there is no rate: a reserve of zero on either side, a fee of the
/// whole or more on either side, and rates of nothing where the creator's
/// fee is on the input, on which the program swaps nothing.
pub fn at_spot(
    amount: u64,
    reserve_in: u64,
    reserve_out: u64,
    rates: &Rates,
    exact_in: bool,
) -> Option<u64> {
    let (kept_in, kept_out) = rates.kept()?;
    if reserve_in == 0 || reserve_out == 0 {
        return None;
    }
    let amount = u128::from(amount);
    let (reserve_in, reserve_out) = (u128::from(reserve_in), u128::from(reserve_out));
    // Each factor is a u64 times a million at most: under a u128.
    if exact_in {
        rounded(
            &U256::mul(amount * kept_in, reserve_out * kept_out),
            &U256::mul(reserve_in * WHOLE, WHOLE),
            true,
        )
    } else {
        rounded(
            &U256::mul(amount * WHOLE, reserve_in * WHOLE),
            &U256::mul(reserve_out * kept_in, kept_out),
            false,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A trade fee alone, as on a pool that takes no creator's fee and
    /// states its side as either token's.
    const fn plain(trade: u64) -> Rates {
        Rates {
            trade,
            creator: 0,
            creator_on_input: true,
            protocol: 120_000,
            fund: 40_000,
        }
    }

    const fn with_creator(trade: u64, creator: u64, creator_on_input: bool) -> Rates {
        Rates {
            creator,
            creator_on_input,
            ..plain(trade)
        }
    }

    fn fees(swap: Swap) -> (u64, u64) {
        (swap.trade_fee, swap.creator_fee)
    }

    #[test]
    fn the_trade_fee_is_the_rate_of_the_input_rounded_up() {
        let reserve = 10u64.pow(15);
        for (trade, amount, charged) in [
            (2_500u64, 1_000_000_000u64, 2_500_000u64),
            (2_500, 1_000_000_001, 2_500_001),
            (100, 1_000_000_000, 100_000),
            (40_000, 1_000_000_000, 40_000_000),
            (0, 1_000_000_000, 0),
            // A fee under one atom is one atom.
            (2_500, 1, 1),
            (2_500, 399, 1),
            (2_500, 400, 1),
            (2_500, 401, 2),
            (1, 1, 1),
        ] {
            for on_input in [true, false] {
                let rates = Rates {
                    creator_on_input: on_input,
                    ..plain(trade)
                };
                // No rate at all, with the creator's fee on the input, is
                // no swap: the program divides by the sum of the two.
                let priced = exact_in(amount, reserve, reserve, &rates);
                if trade == 0 && on_input {
                    assert_eq!(priced, None);
                    continue;
                }
                assert_eq!(
                    priced.map(fees),
                    Some((charged, 0)),
                    "{trade} of {amount}, {on_input}"
                );
            }
        }
    }

    /// One fee for the trade and the creator, rounded up once, and the
    /// creator's part of it rounded down: two fees rounded up apart would
    /// charge an atom more.
    #[test]
    fn a_creators_fee_on_the_input_is_part_of_one_fee() {
        let (reserve_in, reserve_out) = (10u64.pow(12), 10u64.pow(15));
        let rates = with_creator(2_500, 10_000, true);
        // ⌈1,000,001 · 12,500 / 10⁶⌉ = 12,501, of which ⌊12,501 · 10,000
        // / 12,500⌋ = 10,000 are the creator's.
        let priced = exact_in(1_000_001, reserve_in, reserve_out, &rates).unwrap();
        assert_eq!(fees(priced), (2_501, 10_000));
        assert_eq!(priced.input_fee(), 12_501);
        assert_eq!(priced.output_fee(), 0);
        // Net of it: 987,500 · 10¹⁵ / (10¹² + 987,500) = 987,499,024.84…
        assert_eq!((priced.input, priced.output), (1_000_001, 987_499_024));
        // The protocol's and the fund's shares are of the trade fee, each
        // rounded down: 2,501 · 0.12 = 300.12, 2,501 · 0.04 = 100.04.
        assert_eq!((priced.protocol_fee, priced.fund_fee), (300, 100));
        // Two fees rounded up apart are 2,501 and 10,001: an atom more.
        let apart = 1_000_001u64 * 2_500 / 1_000_000 + 1 + 1_000_001 * 10_000 / 1_000_000 + 1;
        assert_eq!(apart, 12_502);
        // The creator's part where the sum does not divide the fee:
        // ⌈999 · 7,500 / 10⁶⌉ = 8, ⌊8 · 5,000 / 7,500⌋ = 5.
        let priced = exact_in(
            999,
            reserve_in,
            reserve_out,
            &with_creator(2_500, 5_000, true),
        );
        assert_eq!(priced.map(fees), Some((3, 5)));
    }

    /// The creator's fee on the output is of what the curve gives, rounded
    /// up, and comes off it; the trade fee is of the input alone.
    #[test]
    fn a_creators_fee_on_the_output_comes_off_what_the_curve_gives() {
        let (reserve_in, reserve_out) = (10u64.pow(12), 10u64.pow(15));
        let rates = with_creator(2_500, 10_000, false);
        let priced = exact_in(1_000_001, reserve_in, reserve_out, &rates).unwrap();
        // ⌈1,000,001 · 2,500 / 10⁶⌉ = 2,501; 997,500 · 10¹⁵ / (10¹² +
        // 997,500) = 997,499,004.99…; ⌈997,499,004 · 0.01⌉ = 9,974,991.
        assert_eq!(fees(priced), (2_501, 9_974_991));
        assert_eq!(priced.output, 997_499_004 - 9_974_991);
        assert_eq!(
            (priced.input_fee(), priced.output_fee()),
            (2_501, 9_974_991)
        );
        // Rounded down it would be 9,974,990: the pool pays an atom less.
        assert_eq!(997_499_004u64 * 10_000 / 1_000_000, 9_974_990);
        // With no creator's rate the side changes nothing.
        let none = exact_in(
            1_000_001,
            reserve_in,
            reserve_out,
            &with_creator(2_500, 0, false),
        );
        assert_eq!(
            none.map(|p| (p.output, fees(p))),
            Some((997_499_004, (2_501, 0)))
        );
    }

    #[test]
    fn an_exact_input_is_paid_the_product_rounded_down() {
        let free = Rates {
            creator_on_input: false,
            ..plain(0)
        };
        // 1,000 in on reserves of 1,000 and 2,000, no fee: 1,000 · 2,000 /
        // 2,000.
        assert_eq!(
            exact_in(1_000, 1_000, 2_000, &free).map(|p| p.output),
            Some(1_000)
        );
        // 100 in at 2,500 per million: 1 of fee, 99 · 2,000 / 1,099 =
        // 180.16.
        assert_eq!(
            exact_in(100, 1_000, 2_000, &plain(2_500)).map(|p| (p.output, p.trade_fee)),
            Some((180, 1))
        );
        // The other way: 99 · 1,000 / 2,099 = 47.16.
        assert_eq!(
            exact_in(100, 2_000, 1_000, &plain(2_500)).map(|p| p.output),
            Some(47)
        );
        // One atom is all fee, and pays nothing; nothing in pays nothing.
        assert_eq!(
            exact_in(1, 1_000, 2_000, &plain(2_500)).map(|p| (p.output, p.trade_fee)),
            Some((0, 1))
        );
        assert_eq!(
            exact_in(0, 1_000, 2_000, &plain(2_500)).map(|p| (p.output, p.trade_fee)),
            Some((0, 0))
        );
        // The largest input there is, on the largest reserves: under what
        // the pool holds.
        assert_eq!(
            exact_in(u64::MAX, u64::MAX, u64::MAX, &free).map(|p| p.output),
            Some(u64::MAX / 2)
        );
        // Nothing to swap into and nothing in: no number.
        assert_eq!(exact_in(0, 0, 2_000, &free), None);
        assert_eq!(exact_in(5, 0, 2_000, &free).map(|p| p.output), Some(2_000));
        assert_eq!(exact_in(5, 1_000, 0, &free).map(|p| p.output), Some(0));
    }

    /// With the output pinned every division rounds up, and the input is
    /// the least whose exact-in pays the output: an atom less pays less.
    #[test]
    fn an_exact_output_takes_the_least_input_that_pays_it() {
        // 180 out of 2,000 for 1,000: 1,000 · 180 / 1,820 = 98.9, 99
        // owed; 99 · 10⁶ / 997,500 = 99.2, 100 with the fee.
        assert_eq!(
            exact_out(180, 1_000, 2_000, &plain(2_500)).map(|p| (p.input, p.trade_fee)),
            Some((100, 1))
        );
        let (reserve_in, reserve_out) = (145_054_289_195_308u64, 14_799_704_121_587u64);
        for rates in [
            plain(2_500),
            plain(100),
            plain(40_000),
            with_creator(2_500, 10_000, true),
            with_creator(7_500, 5_000, true),
            with_creator(2_500, 10_000, false),
            with_creator(2_500, 500, false),
            with_creator(0, 10_000, false),
        ] {
            for want in [1u64, 7, 1_000_000, 5_000_000_007, 1_000_000_000_000] {
                let priced = exact_out(want, reserve_in, reserve_out, &rates).unwrap();
                assert_eq!(priced.output, want);
                let pays = |input: u64| {
                    exact_in(input, reserve_in, reserve_out, &rates)
                        .unwrap()
                        .output
                };
                assert!(pays(priced.input) >= want, "{rates:?}, {want}");
                assert!(pays(priced.input - 1) < want, "{rates:?}, {want}");
                // The fees are the ones the same input is charged pinned.
                let forward = exact_in(priced.input, reserve_in, reserve_out, &rates).unwrap();
                assert_eq!(forward.input_fee(), priced.input_fee(), "{rates:?}, {want}");
                assert_eq!(
                    forward.creator_on_input, priced.creator_on_input,
                    "{rates:?}"
                );
            }
        }
    }

    /// The numbers of a pinned output, step by step.
    #[test]
    fn an_exact_output_rounds_every_step_up() {
        let (reserve_in, reserve_out) = (5_000_000_000u64, 7_000_000_000_000u64);
        // ⌈5·10⁹ · 10⁹ / (7·10¹² − 10⁹)⌉ = 714,388; ⌈714,388 · 10⁶ /
        // 997,500⌉ = 716,179.
        let priced = exact_out(1_000_000_000, reserve_in, reserve_out, &plain(2_500)).unwrap();
        assert_eq!((priced.input, priced.trade_fee), (716_179, 1_791));
        assert_eq!((priced.protocol_fee, priced.fund_fee), (214, 71));
        // The creator's fee on the output: the curve gives ⌈10⁹ · 10⁶ /
        // 990,000⌉ = 1,010,101,011, of which 10,101,011 are the creator's.
        let rates = with_creator(2_500, 10_000, false);
        let priced = exact_out(1_000_000_000, reserve_in, reserve_out, &rates).unwrap();
        assert_eq!(fees(priced).1, 10_101_011);
        let owed = (5_000_000_000u128 * 1_010_101_011).div_ceil(7_000_000_000_000 - 1_010_101_011);
        let taken = (owed * 1_000_000).div_ceil(997_500);
        assert_eq!(u128::from(priced.input), taken);
        assert_eq!(u128::from(priced.trade_fee), taken - owed);
        // The creator's fee on the input: one fee for both, split after.
        let rates = with_creator(2_500, 10_000, true);
        let priced = exact_out(1_000_000_000, reserve_in, reserve_out, &rates).unwrap();
        // ⌈714,388 · 10⁶ / 987,500⌉ = 723,431; a fee of 9,043, of which
        // ⌊9,043 · 0.8⌋ = 7,234 are the creator's.
        assert_eq!(priced.input, 723_431);
        assert_eq!(fees(priced), (1_809, 7_234));
        // A rate of one per million is a rate. On the input: a billion
        // out of two for one is a billion owed, ⌈10⁹ · 10⁶ / 999,999⌉ =
        // 1,000,001,001 taken. On the output: ⌈3,000,000 · 10⁶ / 999,999⌉
        // = 3,000,004 given, four of them the creator's.
        assert_eq!(
            exact_out(1_000_000_000, 1_000_000_000, 2_000_000_000, &plain(1))
                .map(|p| (p.input, p.trade_fee)),
            Some((1_000_001_001, 1_001))
        );
        assert_eq!(
            exact_out(
                3_000_000,
                1_000_000_000,
                1_000_000_000,
                &with_creator(0, 1, false)
            )
            .map(|p| (p.input, p.creator_fee)),
            Some((3_009_032, 4))
        );
        // A cost under one atom is one atom: the curve's division rounds
        // up whatever its quotient.
        assert_eq!(
            exact_out(1, 1_000, 1_000_000_000, &plain(2_500)).map(|p| (p.input, p.trade_fee)),
            Some((2, 1))
        );
        let free = Rates {
            creator_on_input: false,
            ..plain(0)
        };
        assert_eq!(
            exact_out(1, 1_000, 1_000_000_000, &free).map(|p| (p.input, p.trade_fee)),
            Some((1, 0))
        );
        assert_eq!(exact_out(1, 1, u64::MAX, &free).map(|p| p.input), Some(1));
    }

    #[test]
    fn an_output_of_all_the_pool_holds_or_past_a_balance_has_no_price() {
        let rates = plain(2_500);
        let free = Rates {
            creator_on_input: false,
            ..plain(0)
        };
        // All the pool holds, and more, has no price; all but an atom
        // has.
        assert_eq!(exact_out(2_000, 1_000, 2_000, &rates), None);
        assert_eq!(exact_out(2_001, 1_000, 2_000, &rates), None);
        assert_eq!(exact_out(u64::MAX, 1_000, 2_000, &rates), None);
        assert_eq!(
            exact_out(1_999, 1_000, 2_000, &free).map(|p| p.input),
            Some(1_999_000)
        );
        // The creator's fee on the output is taken out of the pool too:
        // 1,980 out at 1 % is 2,000 given, all there is; 1,979 is 1,999.
        let creator = with_creator(0, 10_000, false);
        assert_eq!(exact_out(1_980, 1_000, 2_000, &creator), None);
        assert_eq!(
            exact_out(1_979, 1_000, 2_000, &creator).map(|p| (p.input, p.creator_fee)),
            Some((1_999_000, 20))
        );
        // A cost past a balance has none.
        assert_eq!(exact_out(u64::MAX - 1, u64::MAX, u64::MAX, &rates), None);
        assert_eq!(
            exact_out(u64::MAX / 2, u64::MAX, u64::MAX, &free).map(|p| p.input),
            Some(u64::MAX - 1)
        );
        assert_eq!(exact_out(u64::MAX / 2 + 1, u64::MAX, u64::MAX, &free), None);
        assert_eq!(
            exact_out(0, 1_000, 2_000, &rates).map(|p| (p.input, p.trade_fee)),
            Some((0, 0))
        );
    }

    /// Rates at their edges: the whole of a swap or more is no swap, on
    /// either side; all but a millionth is one.
    #[test]
    fn a_fee_of_the_whole_or_more_has_no_price() {
        for whole in [
            plain(1_000_000),
            plain(1_000_001),
            plain(u64::MAX),
            with_creator(500_000, 500_000, true),
            with_creator(1, u64::MAX, true),
            with_creator(u64::MAX, 1, true),
            with_creator(2_500, 1_000_001, false),
            with_creator(2_500, u64::MAX, false),
        ] {
            assert_eq!(
                exact_in(1_000_000, 1_000, 2_000, &whole).filter(|p| p.output > 0),
                None,
                "{whole:?}"
            );
            assert_eq!(exact_out(100, 1_000, 2_000, &whole), None, "{whole:?}");
            assert_eq!(at_spot(100, 1_000, 2_000, &whole, true), None, "{whole:?}");
            assert_eq!(at_spot(100, 1_000, 2_000, &whole, false), None);
        }
        // A creator's fee of the whole output takes all the curve gives,
        // and pinned has no input that pays an atom.
        let all_out = with_creator(2_500, 1_000_000, false);
        assert_eq!(
            exact_in(1_000_000, 1_000, 2_000, &all_out).map(|p| p.output),
            Some(0)
        );
        assert_eq!(exact_out(1, 1_000, 2_000, &all_out), None);
        // All but a millionth of the input: a million in leave one atom
        // to price.
        let most = plain(999_999);
        assert_eq!(
            exact_in(1_000_000, 1_000, 2_000, &most).map(|p| (p.output, p.trade_fee)),
            Some((1, 999_999))
        );
        assert_eq!(
            exact_out(1, 1_000, 2_000, &most).map(|p| (p.input, p.trade_fee)),
            Some((1_000_000, 999_999))
        );
        // No rate at all with the creator's fee on the input: the program
        // divides by the sum of the two.
        for mode in [plain(0), with_creator(0, 0, true)] {
            assert_eq!(exact_in(1_000, 1_000, 2_000, &mode), None);
            assert_eq!(exact_out(100, 1_000, 2_000, &mode), None);
            assert_eq!(at_spot(100, 1_000, 2_000, &mode, true), None);
        }
        // And on the output it is a swap with no fee.
        let free = with_creator(0, 0, false);
        assert_eq!(
            exact_in(1_000, 1_000, 2_000, &free).map(|p| (p.output, fees(p))),
            Some((1_000, (0, 0)))
        );
    }

    /// A share of the trade fee the program cannot keep in a u64, or
    /// cannot compute, is no swap.
    #[test]
    fn a_share_of_the_trade_fee_past_an_amount_has_no_price() {
        let reserve = 10u64.pow(18);
        let amount = 10u64.pow(18);
        for (protocol, fund) in [(u64::MAX, 0), (0, u64::MAX), (u64::MAX, u64::MAX)] {
            let rates = Rates {
                protocol,
                fund,
                ..plain(2_500)
            };
            assert_eq!(exact_in(amount, reserve, reserve, &rates), None);
            // A fee small enough has a share that fits.
            assert!(exact_in(1_000, reserve, reserve, &rates).is_some());
        }
        // The whole trade fee to each: the shares are the fee.
        let all = Rates {
            protocol: 1_000_000,
            fund: 1_000_000,
            ..plain(2_500)
        };
        let priced = exact_in(amount, reserve, reserve, &all).unwrap();
        assert_eq!(
            (priced.protocol_fee, priced.fund_fee),
            (priced.trade_fee, priced.trade_fee)
        );
    }

    #[test]
    fn the_spot_rate_is_the_two_reserves_and_the_fees() {
        let rates = plain(2_500);
        // 2 of the output for 1 of the input, less 2,500 per million.
        assert_eq!(at_spot(400, 1_000, 2_000, &rates, true), Some(798));
        assert_eq!(at_spot(100, 1_000, 2_000, &rates, true), Some(200));
        assert_eq!(at_spot(1, 1_000, 2_000, &rates, true), Some(2));
        // And back: ⌊798 / 1.995⌋ = 400, ⌊797 / 1.995⌋ = 399.
        assert_eq!(at_spot(798, 1_000, 2_000, &rates, false), Some(400));
        assert_eq!(at_spot(797, 1_000, 2_000, &rates, false), Some(399));
        assert_eq!(at_spot(1, 1_000, 2_000, &rates, false), Some(0));
        // The other way the rate is the other way up.
        assert_eq!(at_spot(400, 2_000, 1_000, &rates, true), Some(200));
        assert_eq!(at_spot(400, 2_000, 1_000, &rates, false), Some(802));
        // The creator's fee on the input adds to the trade fee: 12,500
        // per million; on the output it is taken of what is left.
        let on_input = with_creator(2_500, 10_000, true);
        assert_eq!(
            at_spot(1_000_000, 1_000, 2_000, &on_input, true),
            Some(1_975_000)
        );
        let on_output = with_creator(2_500, 10_000, false);
        // 2 · 0.9975 · 0.99 = 1.97505.
        assert_eq!(
            at_spot(1_000_000, 1_000, 2_000, &on_output, true),
            Some(1_975_050)
        );
        assert_eq!(
            at_spot(1_975_050, 1_000, 2_000, &on_output, false),
            Some(1_000_000)
        );
        assert_eq!(
            at_spot(1_975_049, 1_000, 2_000, &on_output, false),
            Some(999_999)
        );
        // No reserve on a side: no rate.
        for (reserve_in, reserve_out) in [(0, 2_000), (1_000, 0), (0, 0)] {
            for exact_in in [true, false] {
                assert_eq!(at_spot(1, reserve_in, reserve_out, &rates, exact_in), None);
            }
        }
        // An answer past a u64 is the most one holds.
        let free = with_creator(0, 0, false);
        assert_eq!(at_spot(2, 1, u64::MAX, &free, true), Some(u64::MAX));
        assert_eq!(at_spot(1, 1, u64::MAX, &free, true), Some(u64::MAX));
        assert_eq!(at_spot(u64::MAX, 1, u64::MAX, &free, false), Some(1));
        assert_eq!(
            at_spot(u64::MAX, u64::MAX, 1, &plain(999_999), false),
            Some(u64::MAX)
        );
        assert_eq!(
            at_spot(u64::MAX, u64::MAX, u64::MAX, &free, true),
            Some(u64::MAX)
        );
    }

    /// The rate is what an exact-in quote pays for an atom as its amount
    /// goes to nothing. No quote pays more than its amount is worth at
    /// the rate, and what it pays less is the amount's own share of the
    /// reserve it moves, `in / (R_in + in)` of the answer, and the atoms a
    /// swap rounds: as the amount shrinks only those atoms are left. A
    /// rate that left a fee out would be over every small quote by that
    /// fee. Pinned, an output costs no less than at the rate.
    #[test]
    fn a_quote_comes_to_the_spot_answer_as_its_amount_shrinks() {
        let (reserve_in, reserve_out) = (3_000_000_000_000_000u64, 7_000_000_000_000_000u64);
        // The atoms a swap rounds: a fee rounded up is under an atom of
        // the input, worth under three of the output here, and the curve,
        // the creator's fee and the answer round an atom each.
        let atoms = u128::from(reserve_out / reserve_in) + 1 + 3;
        for rates in [
            plain(2_500),
            plain(40_000),
            with_creator(2_500, 10_000, true),
            with_creator(2_500, 10_000, false),
            with_creator(0, 500, false),
        ] {
            let mut nearest = u128::MAX;
            for amount in [
                1_000_000_000_000_000u64,
                10_000_000_000_000,
                100_000_000_000,
                1_000_000_000,
                10_000_000,
                100_000,
                1_000,
            ] {
                let paid = exact_in(amount, reserve_in, reserve_out, &rates)
                    .unwrap()
                    .output;
                let worth = at_spot(amount, reserve_in, reserve_out, &rates, true).unwrap();
                assert!(paid <= worth, "{rates:?}, {amount}");
                let short = u128::from(worth - paid);
                let moved = (u128::from(worth) * u128::from(amount))
                    .div_ceil(u128::from(reserve_in) + u128::from(amount));
                assert!(
                    short <= moved + atoms,
                    "{rates:?}, {amount}: {short} short, {moved} moved"
                );
                nearest = nearest.min(short);
                // Pinned, the same output costs no less than at the rate.
                let taken = exact_out(paid, reserve_in, reserve_out, &rates)
                    .unwrap()
                    .input;
                let cost = at_spot(paid, reserve_in, reserve_out, &rates, false).unwrap();
                assert!(taken >= cost, "{rates:?}, {amount}");
            }
            // At the small amounts the quote is the answer but for those
            // atoms; at the largest it is a quarter under it.
            assert!(nearest <= atoms, "{rates:?}: {nearest}");
            let large = 1_000_000_000_000_000u64;
            let paid = exact_in(large, reserve_in, reserve_out, &rates)
                .unwrap()
                .output;
            let worth = at_spot(large, reserve_in, reserve_out, &rates, true).unwrap();
            assert!(worth - paid > worth / 5, "{rates:?}");
        }
    }

    /// One rate, rounded once: twice the amount is twice the answer, an
    /// atom of rounding apart, and an answer taken back is the amount.
    #[test]
    fn the_spot_answer_is_one_rate_rounded_once() {
        let (reserve_in, reserve_out) = (145_054_289_195_308u64, 14_799_704_121_587u64);
        for rates in [plain(2_500), with_creator(7_500, 5_000, false)] {
            for amount in [1u64, 3, 1_000, 999_983, 123_456_789_012] {
                for exact_in in [true, false] {
                    let one = at_spot(amount, reserve_in, reserve_out, &rates, exact_in).unwrap();
                    let two =
                        at_spot(2 * amount, reserve_in, reserve_out, &rates, exact_in).unwrap();
                    assert!(two.abs_diff(2 * one) <= 1, "{amount}, {exact_in}");
                }
                // What an amount is worth costs that amount or an atom
                // less, both rounded toward the trader.
                let worth = at_spot(amount, reserve_in, reserve_out, &rates, true).unwrap();
                let back = at_spot(worth, reserve_in, reserve_out, &rates, false).unwrap();
                assert!(back >= amount && back - amount <= 10, "{amount}: {back}");
            }
        }
    }
}
