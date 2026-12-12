//! **What an amount is worth on a pool before a swap moves it.**

use dad_num::cl::{MAX_TICK, MIN_TICK};
use dad_num::laid::Next as Laid;
use dad_venue::{Mode, Query, Refusal};

use dad_token::TransferFee;

use super::{arrives, Clmm, Stop};
use crate::accounts::PoolState;
use crate::price::{Next, Spot, Start};

impl Clmm {
    /// **What `q.amount` is worth at the price the pool's next atom trades
    /// at** ([`dad_venue::Pool::at_spot`]): the swap loop walked by a swap
    /// of no size ([`Spot`]) over the arrays a quote of that direction
    /// walks, to the first turn that would trade.
    ///
    /// It reads what a quote reads before its walk (each mint under
    /// Token-2022, the fee config, the bitmap extension), then the tick
    /// arrays of the walk one at a time, and no further than the one the
    /// next atom trades in: the first, on a pool with liquidity at its
    /// price. It is refused as a quote is for the pool's state: no price,
    /// swaps disabled, not open yet, a fee mode the module does not know,
    /// a mint that does not move whole, an account of the walk not held
    /// or absent. Where the arrays `q.walk` allows hold no range with
    /// liquidity and no orders that way, there is no depth. What a mint
    /// withholds on a transfer is taken exactly at the amount each side
    /// moves ([`net`]).
    ///
    /// Both modes are answered, also where the pool takes its fee from the
    /// output and no pinned swap is priced: the rate is the same.
    pub(super) fn spot(&self, q: &Query<'_>) -> Result<u64, Refusal> {
        if q.amount == 0 {
            return Err(Refusal::Degenerate("zero amount"));
        }
        // What the pool's own account says, before any other is read.
        let state = &self.state;
        if state.tick_spacing == 0 || state.sqrt_price == 0 {
            return Err(Refusal::Degenerate("the pool has no price"));
        }
        if !(MIN_TICK..=MAX_TICK).contains(&state.tick_current) {
            return Err(Refusal::Degenerate("the pool's tick is outside the scale"));
        }
        if state.status & PoolState::SWAP_DISABLED != 0 {
            return Err(Refusal::Inactive("swaps are disabled on the pool"));
        }
        let zero_for_one = self.zero_for_one(&q.input)?;
        let now = q.clock.unix_timestamp.max(0) as u64;
        if now <= state.open_time {
            return Err(Refusal::Inactive("the pool is not open yet"));
        }
        let fee_on_input = self.fee_on_input(zero_for_one).ok_or(Refusal::Unsupported(
            "a pool whose fee mode this module does not know",
        ))?;

        let read = self.worked.read(q.accounts);
        let (trade_fee_rate, fee_in, fee_out) =
            self.rates(read, q.accounts, zero_for_one, q.clock.epoch)?;
        let exact_in = q.mode == Mode::ExactIn;
        let priced = |next: Next| {
            net(
                |amount| next.at(amount, zero_for_one, exact_in),
                q.amount,
                exact_in,
                fee_in.as_ref(),
                fee_out.as_ref(),
            )
        };

        let laid = self.laid_of(read, q, zero_for_one, now);
        match laid.map_or(Laid::On, |walk| walk.next(state.sqrt_price)) {
            Laid::At { sqrt_price, rate } => {
                return priced(Next::Range { sqrt_price, rate }).ok_or(Refusal::NoDepth);
            }
            Laid::NoDepth => return Err(Refusal::NoDepth),
            Laid::On => {}
        }
        let mut spot = Spot::new(&Start {
            tick_spacing: state.tick_spacing,
            liquidity: state.liquidity,
            sqrt_price: state.sqrt_price,
            tick_current: state.tick_current,
            dynamic_fee: state.dynamic_fee,
            trade_fee_rate,
            zero_for_one,
            fee_on_input,
            exact_in: true,
            amount: q.amount,
            now,
        })
        .ok_or(Refusal::NoDepth)?;
        let mut found = None;
        // An array the walk comes to and the caller does not hold, or the
        // chain does not have.
        let mut missing = None;
        let stop = self.each_tick_of(read, zero_for_one, q.walk, &mut missing, |tick, sqrt| {
            found = spot.cross_at(tick, sqrt)?;
            Ok(found.is_none() && !spot.done())
        })?;
        let Some(next) = found else {
            // The walk needed an account the caller does not hold, or the
            // chain does not have: its name, not a judgement of the pool.
            // Otherwise the arrays ended with nothing to trade.
            return Err(missing
                .or(match stop {
                    Stop::Missing(refusal) => Some(refusal),
                    Stop::End => None,
                })
                .unwrap_or(Refusal::NoDepth));
        };
        priced(next).ok_or(Refusal::NoDepth)
    }
}

/// **What `at` prices across mints that withhold on a transfer**, each
/// taken exactly at the amount it moves. With `exact_in`: of `amount`
/// sent, what arrives is priced, and of what the pool sends, what the
/// output's mint leaves is the answer, the most a u64 holds where what it
/// sends is past one; `None` where the token program has no answer.
/// Otherwise: the least the pool sends that leaves `amount`, and the
/// least sent in that leaves the pool its cost; past a u64 either is the
/// most one holds, and the rate is asked all the same, so that the amount
/// is not why there is no answer.
fn net(
    at: impl Fn(u64) -> Option<u64>,
    amount: u64,
    exact_in: bool,
    input: Option<&TransferFee>,
    output: Option<&TransferFee>,
) -> Option<u64> {
    let least_sent = |fee: Option<&TransferFee>, amount: u64| match fee {
        Some(fee) => fee.pre_fee_amount(amount),
        None => Some(amount),
    };
    if exact_in {
        let worth = at(arrives(input, amount)?)?;
        // Past a u64 the answer is the most one holds, whatever the mint
        // would withhold of it: less is a number, and is not.
        if worth == u64::MAX {
            return Some(worth);
        }
        arrives(output, worth)
    } else {
        let sent = least_sent(output, amount);
        let cost = at(sent.unwrap_or(amount))?;
        Some(
            sent.and_then(|_| least_sent(input, cost))
                .unwrap_or(u64::MAX),
        )
    }
}
