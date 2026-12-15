//! **The work of a search, counted**: every call of a module's arithmetic
//! a search makes, a quote ([`Pool::quote`](dad_venue::Pool::quote)) or a
//! spot answer ([`Pool::at_spot`](dad_venue::Pool::at_spot)), is one unit,
//! and an answer says how many it spent ([`super::Spent::quotes`]). A price the
//! search already holds for the ask costs nothing.
//!
//! The cap is the ask's ([`Ask::work`]), and it is held from the second
//! tier on:
//!
//! - **one step is never cut**: every pool of the pair is priced, so that
//!   the direct price is exact. A pair of `n` pools costs `n` units, and
//!   `2 n` between two hubs where at least three of them price, as each
//!   one's spot answer is then read for the outlier check
//!   ([`super::outlier`]). What it spent is counted: a pair of more pools
//!   than the cap leaves the later tiers nothing;
//! - **a later tier prices while the work lasts**: at the cap no more pool
//!   is priced, and the search goes on with what it priced, marked cut
//!   ([`Cut::Work`]);
//! - **a split's look has an allowance of its own**
//!   ([`super::split_use::SPLIT_WORK`]): a search that spent the cap
//!   still prices the shares of a split, its cut said as it was;
//! - **the guard is never cut**, nor the outlier check of a leg between two
//!   hubs: the spot answers each reads are counted, and always read, as no
//!   route is served without them. A leg between two hubs the cap cut
//!   before all its pools were priced is not used.
//!
//! The ask's deadline ([`Ask::until`]) is read between two tiers: past it
//! the search stops looking, marked cut ([`Cut::Deadline`]).
//!
//! A leg whose route cannot reach the other end is not priced, and costs
//! nothing ([`super::reach`]). Nor does a ceiling, what a pool can pay at
//! most ([`super::every`]): it prices nothing. An ask refused with no route to explain
//! why is looked at a second time, every first leg priced, for the words
//! of its refusal: each look is held to the cap by itself.
//!
//! **A search that is cut answers on the prices it holds at the cap**:
//! which routes it saw depends on the order its legs were priced in, and
//! on which were priced at all. The same ask at a larger work may be
//! answered with another route, a better amount or a worse one, or
//! another refusal ([`super::reach`]).

use std::time::Instant;

use super::{Ask, Cut};

/// **What a search spent, and whether it may spend more.**
#[derive(Debug, Clone, Copy)]
pub(super) struct Work {
    spent: u32,
    cap: u32,
    until: Option<Instant>,
    cut: Option<Cut>,
}

impl Work {
    pub(super) fn new(ask: &Ask) -> Work {
        Work {
            spent: 0,
            cap: ask.work,
            until: ask.until,
            cut: None,
        }
    }

    /// One unit spent that is never refused: a pool of one step, or a spot
    /// answer the guard reads.
    pub(super) fn spend(&mut self) {
        self.spent = self.spent.saturating_add(1);
    }

    /// **One unit, where the work lasts**: `false`, and the search cut,
    /// once it spent the cap or was cut before.
    pub(super) fn take(&mut self) -> bool {
        if self.cut == Some(Cut::Deadline) {
            return false;
        }
        if self.spent >= self.cap {
            self.cut.get_or_insert(Cut::Work);
            return false;
        }
        self.spend();
        true
    }

    /// **`more` units of its own for a look after the search**, however
    /// much the search spent: the cap raised to them where it was lower,
    /// the cut of the search kept as it was said. Nothing past the
    /// deadline.
    pub(super) fn allow(&mut self, more: u32) {
        self.cap = self.cap.max(self.spent.saturating_add(more));
    }

    /// **Whether the search stops looking**, read between two tiers: it was
    /// cut, or the deadline passed.
    pub(super) fn stopped(&mut self) -> bool {
        if self.cut.is_none() && self.until.is_some_and(|until| Instant::now() >= until) {
            self.cut = Some(Cut::Deadline);
        }
        self.cut.is_some()
    }

    /// **Whether the ask's deadline passed**, the search then cut by it:
    /// what stops a look the work does not hold ([`super::every`]).
    pub(super) fn late(&mut self) -> bool {
        if self.until.is_some_and(|until| Instant::now() >= until) {
            self.cut.get_or_insert(Cut::Deadline);
            return true;
        }
        false
    }

    pub(super) fn spent(&self) -> u32 {
        self.spent
    }

    /// **At most `more` units more**: the cap lowered to them where it was
    /// higher. What a look before the search is held to.
    pub(super) fn limit(&mut self, more: u32) {
        self.cap = self.cap.min(self.spent.saturating_add(more));
    }

    pub(super) fn cut(&self) -> Option<Cut> {
        self.cut
    }
}

#[cfg(test)]
mod tests {
    use super::super::quote::kit::{self, ask, mint, pools, Kit};
    use super::super::NoAnswer;

    const E12: u64 = 1_000_000_000_000;

    /// **The cap is the most units a later tier spends**: a route of two
    /// steps through a hub costs two quotes; a work of one prices the first
    /// leg and not the second, and no route is served; a work of two
    /// serves it.
    #[test]
    fn a_later_tier_prices_no_more_than_the_cap() {
        let [s, ..] = kit::hubs();
        let (a, b) = (mint("a"), mint("b"));
        let mut kit = Kit::default();
        let first = kit.pool(a, s, [E12, E12], 30);
        let second = kit.pool(s, b, [E12, E12], 30);
        let market = kit.market();
        let mut asked = ask(a, b, 1_000_000, 2);
        asked.work = 1;
        assert_eq!(kit::quote(&market, &asked), Err(NoAnswer::WorkSpent));
        asked.work = 2;
        let answer = kit::quote(&market, &asked).unwrap();
        assert_eq!(pools(&answer), [first, second]);
    }
}
