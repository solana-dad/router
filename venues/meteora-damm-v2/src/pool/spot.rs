//! **What an amount is worth on a pool before a swap moves it.**

use dad_token::fee::TransferFeeConfig;
use dad_venue::{Mode, Query, Refusal};

use super::DammV2Pool;
use crate::price::Swap;

impl DammV2Pool {
    /// **What `q.amount` is worth at the pool's price before a swap moves
    /// it** ([`dad_venue::Pool::at_spot`]): the swap resolved at the clock
    /// as a quote resolves it, its rate between the amounts the pool
    /// itself moves ([`Swap::at_spot`]), and what each mint withholds on
    /// a transfer **as it is charged at the amount**, by the schedule in
    /// force at the clock's epoch.
    ///
    /// - As an input: of `q.amount` sent, what arrives is priced at the
    ///   rate, and of what the pool sends for it, what is left is the
    ///   answer. An amount of which nothing arrives is worth nothing.
    /// - As an output: the least the pool can send for `q.amount` to be
    ///   left costs the pool its worth at the rate, and the answer is the
    ///   least sent in that leaves the pool that.
    ///
    /// A mint's fee has a maximum, and past it the share it takes falls
    /// with the amount: taken at the amount, the answer is never less
    /// than a swap of it would be paid at this price, whatever the
    /// maximum. An answer past a u64 at any step is [`u64::MAX`].
    ///
    /// It reads what a quote reads: a mint that can come to stop or tax a
    /// transfer, the input's first. It is refused as a quote is for the
    /// pool's state: disabled, not open yet, inside the rate limiter's
    /// window for a swap that gives token b, a fee that does not compute,
    /// a mint that is paused or does not move whole. A pool with no
    /// liquidity has no depth; nor has one across a mint of which no
    /// transfer of any amount leaves anything.
    pub(super) fn spot(&self, q: &Query<'_>) -> Result<u64, Refusal> {
        if q.amount == 0 {
            return Err(Refusal::Degenerate("zero amount"));
        }
        let a_to_b = self.a_to_b(&q.input)?;
        let swap = Swap::of(&self.state, &self.terms, &self.standing, a_to_b, q.clock)?;
        let fee_in = self.fee_of(q.accounts, a_to_b)?;
        let fee_out = self.fee_of(q.accounts, !a_to_b)?;
        let epoch = Some(q.clock.epoch);
        // What is left of an amount sent. A schedule a pool opens with
        // withholds the amount at most, and has a fee for every amount.
        let left = |fee: &Option<TransferFeeConfig>, sent: u64| match fee {
            Some(fee) => fee.after_fee_at(sent, epoch).unwrap_or(0),
            None => sent,
        };
        // The least sent that leaves an amount; none where it is past a
        // u64.
        let sent_for = |fee: &Option<TransferFeeConfig>, left: u64| match fee {
            Some(fee) => fee.pre_fee_amount_at(left, epoch),
            None => Some(left),
        };
        // A mint that leaves nothing of the largest transfer there is
        // leaves nothing of any: nothing trades across it.
        if left(&fee_in, u64::MAX) == 0 || left(&fee_out, u64::MAX) == 0 {
            return Err(Refusal::NoDepth);
        }
        let at_rate =
            |amount: u64, exact_in: bool| swap.at_spot(amount, exact_in).ok_or(Refusal::NoDepth);
        match q.mode {
            Mode::ExactIn => {
                let sent = at_rate(left(&fee_in, q.amount), true)?;
                Ok(if sent == u64::MAX {
                    sent
                } else {
                    left(&fee_out, sent)
                })
            }
            Mode::ExactOut => {
                // The rate is asked first: where nothing trades, the
                // amount is not why.
                let Some(sent) = sent_for(&fee_out, q.amount) else {
                    return at_rate(q.amount, false).map(|_| u64::MAX);
                };
                let takes = at_rate(sent, false)?;
                Ok(sent_for(&fee_in, takes).unwrap_or(u64::MAX))
            }
        }
    }
}
