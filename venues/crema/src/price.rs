//! **The swap loop**: one turn from the price to each initialized tick the
//! walk comes to, the fee taken from the input of each turn, and the
//! liquidity that starts or ends there. The arithmetic of a turn is
//! [`dad_num::cl`]'s.

use dad_num::cl::{
    apply_delta, swap_step_exact_in, swap_step_exact_out, FEE_DEN, MAX_TICK, MIN_SQRT_PRICE,
};
use dad_num::rate::{a_for_b_at_sqrt_price, b_for_a_at_sqrt_price};

use crate::accounts::Tick;

/// `√P` at the highest tick: the price limit of a swap of token B.
pub const MAX_SQRT_PRICE: u128 = 79_226_673_515_401_279_992_447_579_055;

/// The price limit a leg names: the end of the scale on its way.
pub const fn limit(a_to_b: bool) -> u128 {
    if a_to_b {
        MIN_SQRT_PRICE
    } else {
        MAX_SQRT_PRICE
    }
}

/// **A swap under way**: fed the initialized ticks in its order, until it
/// is done.
#[derive(Debug, Clone, Copy)]
pub struct Swap {
    a_to_b: bool,
    exact_in: bool,
    fee_rate: u32,
    sqrt_price: u128,
    liquidity: u128,
    /// The input left, or the output still owed.
    left: u64,
    /// What the other side comes to so far, the fee included where it is
    /// the input.
    other: u64,
    fee: u64,
    turns: u16,
}

/// What a finished swap came to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Done {
    /// The output of an exact input; the input of an exact output, its fee
    /// included.
    pub amount: u64,
    pub fee: u64,
    pub turns: u16,
}

/// The program stops: a sum past its integers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Overflow;

impl Swap {
    pub fn new(
        sqrt_price: u128,
        liquidity: u128,
        fee_rate: u16,
        a_to_b: bool,
        exact_in: bool,
        amount: u64,
    ) -> Swap {
        Swap {
            a_to_b,
            exact_in,
            fee_rate: u32::from(fee_rate),
            sqrt_price,
            liquidity,
            left: amount,
            other: 0,
            fee: 0,
            turns: 0,
        }
    }

    /// **One turn, toward `tick`**: `Some` where the swap ends on the way
    /// or at it.
    pub fn turn(&mut self, tick: &Tick) -> Result<Option<Done>, Overflow> {
        let step = if self.exact_in {
            swap_step_exact_in
        } else {
            swap_step_exact_out
        }(
            self.left,
            self.fee_rate,
            self.liquidity,
            self.sqrt_price,
            tick.sqrt_price,
            self.a_to_b,
        )
        .ok_or(Overflow)?;
        let given = step.amount_in.checked_add(step.fee).ok_or(Overflow)?;
        let (taken, made) = if self.exact_in {
            (given, step.amount_out)
        } else {
            (step.amount_out, given)
        };
        self.left = self.left.checked_sub(taken).ok_or(Overflow)?;
        self.other = self.other.checked_add(made).ok_or(Overflow)?;
        self.fee = self.fee.checked_add(step.fee).ok_or(Overflow)?;
        self.turns = self.turns.saturating_add(1);
        self.sqrt_price = step.next_sqrt_price;
        if self.left == 0 {
            return Ok(Some(Done {
                amount: self.other,
                fee: self.fee,
                turns: self.turns,
            }));
        }
        self.cross(tick);
        Ok(None)
    }

    /// The liquidity past `tick`, on the swap's way.
    fn cross(&mut self, tick: &Tick) {
        let net = if self.a_to_b {
            tick.net.saturating_neg()
        } else {
            tick.net
        };
        self.liquidity = apply_delta(self.liquidity, net);
        self.sqrt_price = tick.sqrt_price;
    }

    /// **The `√P` the next atom trades at**, or the walk past `tick` where
    /// there is no liquidity before it.
    pub fn trades_before(&mut self, tick: &Tick) -> Option<u128> {
        if self.liquidity != 0 && self.sqrt_price != tick.sqrt_price {
            return Some(self.sqrt_price);
        }
        self.cross(tick);
        None
    }
}

/// **What `amount` is worth at `√P`, less the fee**: the output of an exact
/// input, rounded up; the input of an exact output, rounded down.
/// [`u64::MAX`] past a u64, `None` on a price or a fee no pool has.
pub fn at_spot(
    amount: u64,
    sqrt_price: u128,
    fee_rate: u16,
    a_to_b: bool,
    exact_in: bool,
) -> Option<u64> {
    let whole = FEE_DEN as u64;
    let kept = whole.checked_sub(u64::from(fee_rate))?;
    match (exact_in, a_to_b) {
        (true, true) => b_for_a_at_sqrt_price(amount, sqrt_price, kept, whole, true),
        (true, false) => a_for_b_at_sqrt_price(amount, sqrt_price, kept, whole, true),
        (false, true) => a_for_b_at_sqrt_price(amount, sqrt_price, whole, kept, false),
        (false, false) => b_for_a_at_sqrt_price(amount, sqrt_price, whole, kept, false),
    }
}

/// The highest place a tick can have at `tick_spacing`.
pub const fn places(tick_spacing: u16) -> u32 {
    2 * (MAX_TICK / tick_spacing as i32) as u32
}

#[cfg(test)]
mod tests {
    use super::*;
    use dad_num::cl::Q64;

    const TICKS: [Tick; 2] = [
        Tick {
            index: 100,
            sqrt_price: 18_539_204_128_674_405_812,
            net: -4_000_000_000,
        },
        Tick {
            index: 200,
            sqrt_price: 18_632_128_970_990_498_066,
            net: 0,
        },
    ];

    fn run(amount: u64, exact_in: bool) -> Result<Option<Done>, Overflow> {
        let mut swap = Swap::new(Q64, 5_000_000_000, 2_000, false, exact_in, amount);
        for tick in &TICKS {
            if let Some(done) = swap.turn(tick)? {
                return Ok(Some(done));
            }
        }
        Ok(None)
    }

    /// A swap that ends in its first turn, one that goes past a tick and
    /// trades there on what is left, and one past the last.
    #[test]
    fn a_walk_takes_its_ticks_one_after_the_other() {
        let near = run(1_000_000, true).unwrap().unwrap();
        assert_eq!((near.turns, near.fee), (1, 2_000));
        let far = run(27_000_000, true).unwrap().unwrap();
        assert_eq!(far.turns, 2);
        assert_eq!(run(200_000_000, true), Ok(None));
        // What it pays costs no more, pinned the other way.
        let back = run(far.amount, false).unwrap().unwrap();
        assert!(back.amount <= 27_000_000, "{back:?}");
        for done in [near, far] {
            assert!(done.amount < 27_000_000);
        }
    }

    /// The spot answer is never under what a swap pays, and an exact
    /// output never costs less than it.
    #[test]
    fn no_swap_beats_the_spot_answer() {
        for amount in [1u64, 7, 1_000, 999_999, 30_000_000] {
            if let Ok(Some(done)) = run(amount, true) {
                assert!(done.amount <= at_spot(amount, Q64, 2_000, false, true).unwrap());
            }
            if let Ok(Some(done)) = run(amount, false) {
                assert!(done.amount >= at_spot(amount, Q64, 2_000, false, false).unwrap());
            }
        }
    }
}
