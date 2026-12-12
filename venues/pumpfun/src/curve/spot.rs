//! **What an amount is worth on a curve before a trade moves it.**

use dad_venue::{Mode, Query, Refusal};

use super::{Curve, Migration};
use crate::price;

impl Curve {
    /// **What `q.amount` is worth at the curve's price before a trade
    /// moves it** ([`dad_venue::Pool::at_spot`]): the virtual reserves and
    /// the fees a trade on this curve is charged, as [`price::at_spot`]
    /// applies them.
    ///
    /// It reads what a quote of a trade the curve fills reads, in a
    /// quote's order: the quote's mint where it lives under Token-2022,
    /// the fee program's config, and the program's `Global` where a trade
    /// at the query's slot may pay the creation-slot tax, which is then
    /// in the rates. It is refused as a quote is for the
    /// curve's state: a complete curve, a curve with no virtual reserves,
    /// a quote mint that does not move whole, a fee config that does not
    /// read or names a share nobody is paid. A sale is answered both
    /// ways, though the program pins no output of one.
    pub(super) fn spot(&self, q: &Query<'_>) -> Result<u64, Refusal> {
        if q.amount == 0 {
            return Err(Refusal::Degenerate("zero amount"));
        }
        let buy = if q.input == self.quote.mint {
            true
        } else if q.input == self.base.mint {
            false
        } else {
            return Err(Refusal::NotThePool);
        };
        // What the curve's own account says, before any other is read.
        if self.reserves.complete {
            return Err(Refusal::Inactive("the curve is complete"));
        }
        if self.reserves.virtual_token == 0 || self.reserves.virtual_quote == 0 {
            return Err(Refusal::Degenerate("the curve has no virtual reserves"));
        }
        let read = self.worked.read(q.accounts);
        let fees = self.charged(read, q.clock, None)?;
        let after = Migration { curve: self, read };
        price::at_spot(
            &self.reserves,
            fees,
            buy,
            q.amount,
            q.mode == Mode::ExactIn,
            &after,
        )
    }
}
