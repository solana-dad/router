//! **What a swap on a pool pays**: the program's arithmetic, on numbers.
//!
//! A pool is a constant product of the reserves its account tracks, with
//! one more thing in front of it: a **virtual limit order** at the price of
//! its snapshot. The first swap or deposit of each leader window
//! ([`crate::program::LEADER_SLOT_WINDOW`] slots) takes a snapshot of the
//! reserves; within the window, a swap against the way the price has moved
//! since the snapshot first fills at the snapshot's price, as much as brings
//! the pool's price back to it, and only then trades on the curve. That
//! order is never better than the curve for the taker: it is the price the
//! pool had before the swaps that moved it.
//!
//! The fee is in the quote token, in basis points, rounded down: taken off
//! a buy's input and off a sale's output (off each of the order's part and
//! the curve's), and on a pinned output added as `x · 10⁴ / (10⁴ − fee)`
//! rounded down. It is not added to the reserves.
//!
//! [`Amm`] is the program's `Amm` (`crates/plasma_state/src/amm.rs`)
//! function by function, with each place the program stops a swap: a
//! difference of one atom is a wrong module. Nothing here reads an
//! account.

use dad_num::rate::at_ratio;

use crate::program::LEADER_SLOT_WINDOW;

/// The basis points of a whole.
pub const BPS: u128 = 10_000;

/// **Why the program stops a swap**, where it does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stop {
    /// The pool has no LP shares (`UninitializedPool`).
    Uninitialized,
    /// The swap takes or gives more than the pool or the program's
    /// integers hold: an output at or past a reserve, a reserve past a
    /// u64, a fee the accounts of the fees cannot add.
    TooLarge,
    /// The program divides by nothing: a snapshot of no reserve on the
    /// side its order is sized on.
    NoDivisor,
}

/// What a swap moves: what the trader gives or receives of each token,
/// and the fee in the quote token.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Swap {
    pub base: u64,
    pub quote: u64,
    pub fee: u64,
}

/// **The first slot of the window of `slot`**: what the program compares
/// with the snapshot's slot.
pub const fn window(slot: u64) -> u64 {
    (slot / LEADER_SLOT_WINDOW) * LEADER_SLOT_WINDOW
}

fn down(v: u128) -> Result<u64, Stop> {
    u64::try_from(v).map_err(|_| Stop::TooLarge)
}

/// **The pool's numbers**: what its account holds that a swap reads and
/// writes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Amm {
    pub fee_bps: u32,
    pub protocol_pct: u32,
    pub total_lp_shares: u64,
    pub slot_snapshot: u64,
    pub base_snapshot: u64,
    pub quote_snapshot: u64,
    pub base: u64,
    pub quote: u64,
    pub lp_fees: u64,
    pub protocol_fees: u64,
    /// The shares of the three protocol fee recipients.
    pub fee_shares: [u64; 3],
}

/// The virtual order on one side: its size in each token.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Order {
    pub base: u128,
    pub quote: u128,
}

impl Amm {
    /// `true` for a fee the program can take and still price a pinned
    /// output: less than the whole.
    pub const fn fee_is_part(&self) -> bool {
        (self.fee_bps as u128) < BPS
    }

    /// `true` where the program's split of a fee holds: the protocol's
    /// part at most the whole.
    pub const fn split_holds(&self) -> bool {
        self.protocol_pct <= 100
    }

    /// `true` where the program can share the protocol's fees after a
    /// swap: the recipients' shares sum to something a u64 holds and not
    /// to nothing. Otherwise it fails every swap.
    pub fn shares_hold(&self) -> bool {
        let total: u128 = self.fee_shares.iter().map(|s| u128::from(*s)).sum();
        total != 0 && total <= u128::from(u64::MAX)
    }

    /// **The pool as a swap at `slot` sees it**: with the snapshot taken
    /// again where `slot` is in a later window than the snapshot's
    /// (`maybe_update_snapshot`).
    pub fn at_slot(&self, slot: u64) -> Amm {
        let mut amm = *self;
        let window = window(slot);
        if window > amm.slot_snapshot {
            amm.slot_snapshot = window;
            amm.base_snapshot = amm.base;
            amm.quote_snapshot = amm.quote;
        }
        amm
    }

    /// **The virtual order a buy fills first** (`buy`, the ask) or a sale
    /// (the bid): sized so that the pool's price after it is the
    /// snapshot's, rounded down (`get_limit_order_size_in_base_and_quote`).
    pub fn order(&self, buy: bool) -> Result<Order, Stop> {
        let (qs, bs) = (
            u128::from(self.quote_snapshot),
            u128::from(self.base_snapshot),
        );
        let (qr, br) = (u128::from(self.quote), u128::from(self.base));
        if buy {
            if qs * br > bs * qr {
                let quote = (qs * br - bs * qr)
                    .checked_div(2 * bs)
                    .ok_or(Stop::NoDivisor)?;
                let base = (quote * bs).checked_div(qs).ok_or(Stop::NoDivisor)?;
                return Ok(Order { base, quote });
            }
        } else if bs * qr > qs * br {
            let base = (bs * qr - qs * br)
                .checked_div(2 * qs)
                .ok_or(Stop::NoDivisor)?;
            let quote = (base * qs).checked_div(bs).ok_or(Stop::NoDivisor)?;
            return Ok(Order { base, quote });
        }
        Ok(Order::default())
    }

    /// What `amount` of one token fills of the order in the other, at the
    /// snapshot's price (`get_complementary_limit_order_size`): rounded up
    /// where the trader pays it, down where the trader receives it.
    fn complementary(&self, amount: u128, buy: bool, base_in: bool) -> Result<u128, Stop> {
        if amount == 0 {
            return Ok(0);
        }
        let (qs, bs) = (
            u128::from(self.quote_snapshot),
            u128::from(self.base_snapshot),
        );
        let (times, over, up) = match (buy, base_in) {
            (true, true) => (qs, bs, true),
            (true, false) => (bs, qs, false),
            (false, true) => (qs, bs, false),
            (false, false) => (bs, qs, true),
        };
        let product = amount.checked_mul(times).ok_or(Stop::TooLarge)?;
        if up {
            Ok((product
                .saturating_sub(1)
                .checked_div(over)
                .ok_or(Stop::NoDivisor)?)
            .saturating_add(1))
        } else {
            product.checked_div(over).ok_or(Stop::NoDivisor)
        }
    }

    /// The product less one, as the program takes it.
    fn k(&self) -> u128 {
        (u128::from(self.base) * u128::from(self.quote)).saturating_sub(1)
    }

    fn base_out_for_quote_in(&self, quote_in: u128) -> Result<u128, Stop> {
        let left = self
            .k()
            .checked_div(u128::from(self.quote) + quote_in)
            .ok_or(Stop::NoDivisor)?
            .saturating_add(1);
        u128::from(self.base)
            .checked_sub(left)
            .ok_or(Stop::TooLarge)
    }

    fn quote_in_for_base_out(&self, base_out: u128) -> Result<u128, Stop> {
        let base = u128::from(self.base);
        if base_out >= base {
            return Err(Stop::TooLarge);
        }
        (self.k() / (base - base_out))
            .saturating_add(1)
            .checked_sub(u128::from(self.quote))
            .ok_or(Stop::TooLarge)
    }

    fn quote_out_for_base_in(&self, base_in: u128) -> Result<u128, Stop> {
        let left = self
            .k()
            .checked_div(u128::from(self.base) + base_in)
            .ok_or(Stop::NoDivisor)?
            .saturating_add(1);
        u128::from(self.quote)
            .checked_sub(left)
            .ok_or(Stop::TooLarge)
    }

    fn base_in_for_quote_out(&self, quote_out: u128) -> Result<u128, Stop> {
        let quote = u128::from(self.quote);
        if quote_out >= quote {
            return Err(Stop::TooLarge);
        }
        (self.k() / (quote - quote_out))
            .saturating_add(1)
            .checked_sub(u128::from(self.base))
            .ok_or(Stop::TooLarge)
    }

    fn after_buy(&mut self, quote_in: u128, base_out: u128) -> Result<(), Stop> {
        self.base = self
            .base
            .checked_sub(down(base_out)?)
            .ok_or(Stop::TooLarge)?;
        self.quote = self
            .quote
            .checked_add(down(quote_in)?)
            .ok_or(Stop::TooLarge)?;
        Ok(())
    }

    fn after_sell(&mut self, base_in: u128, quote_out: u128) -> Result<(), Stop> {
        self.base = self
            .base
            .checked_add(down(base_in)?)
            .ok_or(Stop::TooLarge)?;
        self.quote = self
            .quote
            .checked_sub(down(quote_out)?)
            .ok_or(Stop::TooLarge)?;
        Ok(())
    }

    fn fee_down(&self, amount: u128) -> u128 {
        amount * u128::from(self.fee_bps) / BPS
    }

    fn before_fee(&self, amount: u128) -> Result<u128, Stop> {
        (amount * BPS)
            .checked_div(BPS - u128::from(self.fee_bps))
            .ok_or(Stop::NoDivisor)
    }

    /// The product may only grow (`InvariantViolation`).
    fn grew(&self, before: u128) -> Result<(), Stop> {
        if u128::from(self.base) * u128::from(self.quote) < before {
            return Err(Stop::TooLarge);
        }
        Ok(())
    }

    /// The fee split between the LPs and the protocol, added to what each
    /// has accumulated, and the protocol's shared among its recipients
    /// (`apply_fees`, `update_protocol_fee_recipients_post_swap`): where
    /// an account of it overflows, the program fails the swap.
    fn charge(&mut self, fee: u128) -> Result<(), Stop> {
        let total = down(fee)?;
        let protocol = total
            .checked_mul(u64::from(self.protocol_pct))
            .ok_or(Stop::TooLarge)?
            / 100;
        let lp = total.checked_sub(protocol).ok_or(Stop::TooLarge)?;
        self.lp_fees = self.lp_fees.checked_add(lp).ok_or(Stop::TooLarge)?;
        self.protocol_fees = self
            .protocol_fees
            .checked_add(protocol)
            .ok_or(Stop::TooLarge)?;
        let shares: u128 = self.fee_shares.iter().map(|s| u128::from(*s)).sum();
        let shares = u64::try_from(shares).map_err(|_| Stop::TooLarge)?;
        for share in self.fee_shares {
            self.protocol_fees
                .checked_mul(share)
                .and_then(|v| v.checked_div(shares))
                .ok_or(Stop::TooLarge)?;
        }
        Ok(())
    }

    fn initialized(&self) -> Result<(), Stop> {
        if self.total_lp_shares == 0 {
            return Err(Stop::Uninitialized);
        }
        Ok(())
    }

    /// **`quote_in` of the quote for the base** (`buy_exact_in`) at `slot`.
    pub fn buy_exact_in(&self, slot: u64, quote_in: u64) -> Result<Swap, Stop> {
        self.initialized()?;
        let mut amm = self.at_slot(slot);
        if quote_in == 0 {
            return Ok(Swap {
                base: 0,
                quote: 0,
                fee: 0,
            });
        }
        let fee = amm.fee_down(u128::from(quote_in));
        let post_fee = u128::from(quote_in) - fee;
        let k_start = u128::from(amm.quote) * u128::from(amm.base);
        let ask = amm.order(true)?;
        let base_out = if ask.quote >= post_fee {
            let base = amm.complementary(post_fee, true, false)?;
            amm.after_buy(post_fee, base)?;
            base
        } else {
            amm.after_buy(ask.quote, ask.base)?;
            let through_pool = post_fee - ask.quote;
            let base = amm.base_out_for_quote_in(through_pool)?;
            amm.after_buy(through_pool, base)?;
            ask.base + base
        };
        let base = down(base_out)?;
        amm.grew(k_start)?;
        amm.charge(fee)?;
        Ok(Swap {
            base,
            quote: quote_in,
            fee: down(fee)?,
        })
    }

    /// **`base_out` of the base for the quote** (`buy_exact_out`) at
    /// `slot`.
    pub fn buy_exact_out(&self, slot: u64, base_out: u64) -> Result<Swap, Stop> {
        self.initialized()?;
        if self.base < base_out {
            return Err(Stop::TooLarge);
        }
        let mut amm = self.at_slot(slot);
        if base_out == 0 {
            return Ok(Swap {
                base: 0,
                quote: 0,
                fee: 0,
            });
        }
        let wanted = u128::from(base_out);
        let k_start = u128::from(amm.quote) * u128::from(amm.base);
        let ask = amm.order(true)?;
        let post_fee = if ask.base >= wanted {
            let quote = amm.complementary(wanted, true, true)?;
            amm.after_buy(quote, wanted)?;
            quote
        } else {
            amm.after_buy(ask.quote, ask.base)?;
            let through_pool = wanted - ask.base;
            let quote = amm.quote_in_for_base_out(through_pool)?;
            amm.after_buy(quote, through_pool)?;
            ask.quote + quote
        };
        let quote_in = amm.before_fee(post_fee)?;
        let fee = quote_in - post_fee;
        let quote = down(quote_in)?;
        amm.grew(k_start)?;
        amm.charge(fee)?;
        Ok(Swap {
            base: base_out,
            quote,
            fee: down(fee)?,
        })
    }

    /// **`base_in` of the base for the quote** (`sell_exact_in`) at
    /// `slot`.
    pub fn sell_exact_in(&self, slot: u64, base_in: u64) -> Result<Swap, Stop> {
        self.initialized()?;
        let mut amm = self.at_slot(slot);
        if base_in == 0 {
            return Ok(Swap {
                base: 0,
                quote: 0,
                fee: 0,
            });
        }
        let given = u128::from(base_in);
        let k_start = u128::from(amm.quote) * u128::from(amm.base);
        if amm.base.checked_add(base_in).is_none() {
            return Err(Stop::TooLarge);
        }
        let bid = amm.order(false)?;
        let mut fee = 0;
        let quote_out = if bid.base >= given {
            let quote = amm.complementary(given, false, true)?;
            fee += amm.fee_down(quote);
            amm.after_sell(given, quote)?;
            quote - fee
        } else {
            fee += amm.fee_down(bid.quote);
            amm.after_sell(bid.base, bid.quote)?;
            let through_bid = bid.quote - fee;
            let through_pool = given - bid.base;
            let quote = amm.quote_out_for_base_in(through_pool)?;
            amm.after_sell(through_pool, quote)?;
            let pool_fee = amm.fee_down(quote);
            fee += pool_fee;
            through_bid + (quote - pool_fee)
        };
        let quote = down(quote_out)?;
        amm.grew(k_start)?;
        amm.charge(fee)?;
        Ok(Swap {
            base: base_in,
            quote,
            fee: down(fee)?,
        })
    }

    /// **`quote_out` of the quote for the base** (`sell_exact_out`) at
    /// `slot`.
    pub fn sell_exact_out(&self, slot: u64, quote_out: u64) -> Result<Swap, Stop> {
        self.initialized()?;
        let mut amm = self.at_slot(slot);
        if quote_out == 0 {
            return Ok(Swap {
                base: 0,
                quote: 0,
                fee: 0,
            });
        }
        let wanted = u128::from(quote_out);
        let pre_fee = amm.before_fee(wanted)?;
        let fee = pre_fee - wanted;
        if amm.quote < quote_out {
            return Err(Stop::TooLarge);
        }
        let k_start = u128::from(amm.quote) * u128::from(amm.base);
        let bid = amm.order(false)?;
        let base_in = if bid.quote >= pre_fee {
            let base = amm.complementary(pre_fee, false, false)?;
            amm.after_sell(base, pre_fee)?;
            base
        } else {
            amm.after_sell(bid.base, bid.quote)?;
            let through_pool = pre_fee - bid.quote;
            let base = amm.base_in_for_quote_out(through_pool)?;
            amm.after_sell(base, through_pool)?;
            bid.base + base
        };
        let base = down(base_in)?;
        amm.grew(k_start)?;
        amm.charge(fee)?;
        Ok(Swap {
            base,
            quote: quote_out,
            fee: down(fee)?,
        })
    }

    /// **The rate an atom trades at before a swap moves the pool**, the
    /// fee left out: `(numerator, denominator)`, of the output per atom of
    /// the input, a buy's base per quote or a sale's quote per base. It is
    /// the better of the order's price, where there is an order that way,
    /// and the curve's where the order leaves it: no atom of a swap is
    /// paid more. `None` where the program would divide by nothing.
    pub fn rate(&self, buy: bool) -> Result<(u128, u128), Stop> {
        let order = self.order(buy)?;
        let (qs, bs) = (
            u128::from(self.quote_snapshot),
            u128::from(self.base_snapshot),
        );
        let (qr, br) = (u128::from(self.quote), u128::from(self.base));
        let (curve, at_order) = if buy {
            (
                (br.saturating_sub(order.base), qr + order.quote),
                (order.quote > 0).then_some((bs, qs)),
            )
        } else {
            (
                (qr.saturating_sub(order.quote), br + order.base),
                (order.base > 0).then_some((qs, bs)),
            )
        };
        Ok(match at_order {
            // `a/b > c/d`: products of two u64 at most, in u128.
            Some((n, d)) if n * curve.1 > curve.0 * d => (n, d),
            _ => curve,
        })
    }
}

/// **`amount` at the spot rate `n / d` with a fee of `fee_bps`**: of the
/// input (`exact_in`), what it is worth after the fee, `⌈amount · n · (10⁴
/// − f) / (d · 10⁴)⌉`; of the output, what it costs before it,
/// `⌊amount · d · 10⁴ / (n · (10⁴ − f))⌋`. [`u64::MAX`] past a u64; `None`
/// for a rate of nothing either way.
pub fn at_spot(amount: u64, (n, d): (u128, u128), fee_bps: u32, exact_in: bool) -> Option<u64> {
    let kept = BPS.checked_sub(u128::from(fee_bps))?;
    if n == 0 || d == 0 || kept == 0 {
        return None;
    }
    let amount = u128::from(amount);
    if exact_in {
        at_ratio(amount * kept, n, d, BPS, true)
    } else {
        at_ratio(amount * BPS, d, n, kept, false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A pool of the shape of the deepest on mainnet: 30 basis points, all
    /// of it the protocol's, one recipient.
    fn amm(base: u64, quote: u64) -> Amm {
        Amm {
            fee_bps: 30,
            protocol_pct: 100,
            total_lp_shares: 1,
            slot_snapshot: 100,
            base_snapshot: base,
            quote_snapshot: quote,
            base,
            quote,
            lp_fees: 0,
            protocol_fees: 0,
            fee_shares: [100, 0, 0],
        }
    }

    /// Worked by hand on a pool at its snapshot: 10,000 in is 30 of fee,
    /// and 9,970 · 2,000,000 / 1,009,970 = 19,743.16 out.
    #[test]
    fn a_buy_at_the_snapshot_is_the_curve() {
        let swap = amm(2_000_000, 1_000_000).buy_exact_in(100, 10_000).unwrap();
        assert_eq!(
            swap,
            Swap {
                base: 19_743,
                quote: 10_000,
                fee: 30
            }
        );
    }

    /// A sale in the window of a buy fills the bid at the snapshot's price
    /// first, then the curve.
    #[test]
    fn a_sale_after_a_buy_fills_the_order_first() {
        let start = amm(2_000_000, 1_000_000);
        let mut moved = start;
        // A buy of 10,000 moved the reserves and kept the snapshot.
        moved.base -= 19_743;
        moved.quote += 9_970;
        let bid = moved.order(false).unwrap();
        assert!(bid.base > 0 && moved.order(true).unwrap() == Order::default());
        // The same slot's window: the snapshot holds.
        let small = moved.sell_exact_in(101, 100).unwrap();
        // 100 · 1,000,000 / 2,000,000 = 50, less 30 bps rounded down: 50.
        assert_eq!(small.quote, 50);
        // The next window: the snapshot is the reserves, and no order.
        let later = moved.at_slot(104);
        assert_eq!(later.order(false).unwrap(), Order::default());
    }

    /// No pinned output beyond the reserve; an uninitialized pool swaps
    /// nothing.
    #[test]
    fn the_program_stops_are_kept() {
        let pool = amm(1_000, 1_000);
        assert_eq!(pool.buy_exact_out(100, 1_001), Err(Stop::TooLarge));
        assert_eq!(pool.sell_exact_out(100, 1_000), Err(Stop::TooLarge));
        let mut empty = pool;
        empty.total_lp_shares = 0;
        assert_eq!(empty.buy_exact_in(100, 1), Err(Stop::Uninitialized));
    }

    /// No swap is paid more than the spot answer for its amount but by the
    /// fee's rounding, on either side of either order.
    #[test]
    fn no_swap_beats_the_spot_answer_by_more_than_the_fee_rounding() {
        let start = amm(3_000_000_000, 1_000_000_000);
        let mut after_buy = start;
        after_buy.base -= 290_000_000;
        after_buy.quote += 100_000_000;
        let mut after_sale = start;
        after_sale.base += 300_000_000;
        after_sale.quote -= 90_000_000;
        for pool in [start, after_buy, after_sale] {
            for amount in [1, 7, 100, 10_000, 1_000_000, 50_000_000, 400_000_000] {
                let buy = pool.buy_exact_in(100, amount).unwrap();
                let spot = at_spot(amount, pool.rate(true).unwrap(), 30, true).unwrap();
                assert!(
                    buy.base <= spot + 3,
                    "buy {amount}: {} over {spot}",
                    buy.base
                );
                let sale = pool.sell_exact_in(100, amount).unwrap();
                let spot = at_spot(amount, pool.rate(false).unwrap(), 30, true).unwrap();
                assert!(
                    sale.quote <= spot + 1,
                    "sale {amount}: {} over {spot}",
                    sale.quote
                );
            }
        }
    }
}
