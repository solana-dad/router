//! **What the self-check counts by venue, and its alarms** ([`Venues`]).
//!
//! Each trade looked at is counted by its venue and outcome, in two series
//! that say what they count ([`Venue`]): every trade a pool the router
//! publishes answered, sampled or not; and every trade of the sample,
//! whatever answered it, which is the chain's share. The trades of the
//! sample, but those of a pool forgotten (which a request reads again), of
//! an account being fetched ([`Outcome::Fetching`]) or of a pool its own
//! account says stopped ([`Outcome::Stopped`]: nobody trades it now, and a
//! curve a buy completes is looked at in the trades of its last slots
//! once it is) or of one their own transaction left with nothing
//! ([`Outcome::Emptied`]: there is nothing to quote), are kept for each venue, the last [`WINDOW`]:
//!
//! - **`unroutable:<venue>`**: more than one in a hundred of them is a
//!   trade the router cannot route ([`Venues::unroutable`]), that is more
//!   than [`WINDOW`] / 100 of the last [`WINDOW`]. It is a warning, never a
//!   red: a red would stop every quote for a fault of one venue;
//! - **`selfcheck_blind:<venue>`**: a transaction wrote a pool of the venue
//!   (a read of it, the store's at the start or a repair's, is none)
//!   [`BLIND_SLOTS`] slots or more after the check last saw a trade of it
//!   (or after it began, where it saw none), and no trade of it seen in
//!   the [`BLIND_GRACE`] slots of the head since that write: its pools
//!   move and no trade of them reaches the check ([`Venues::blind`]); or,
//!   of the venue's
//!   last [`FILL_WINDOW`] trades on pools whose state before is kept
//!   ([`FILL_LEAST`] at least), fewer than [`FILL_LEAST`] were judged, at
//!   a share that would leave fewer than [`FILL_LEAST`] of a full window
//!   ([`Venues::abstaining`]): its fills move and the check cannot judge
//!   them. A fill not judged for what the chain did ([`STRUCTURAL`]:
//!   another writer of the pool in the slot, no fill, a swap the module
//!   does not price by design) is not one of those trades: a venue whose
//!   maker writes its pools every slot is judged on the rest.
//!
//! A venue its module never routes by design ([`Venues::decline`]: a
//! program that refuses the `swap` program as its caller, a swap that
//! carries a handle issued off chain) is counted, and raises neither.
//!
//! The share of a venue's last trades it cannot route is in basis points
//! ([`Venues::share_bps`]), over the trades kept.

use std::collections::{BTreeMap, VecDeque};

use crate::routable::{Looked, Outcome};

/// **The last trades of the sample kept for each venue.**
pub const WINDOW: usize = 1_000;

/// **More than this many of them unroutable is the alarm**: one in a
/// hundred of [`WINDOW`].
pub const UNROUTABLE_MOST: usize = WINDOW / 100;

/// **Slots of a venue's pools written with no trade of it seen** that
/// make the check blind to it.
pub const BLIND_SLOTS: u64 = 1_024;

/// **Slots of the head a write past [`BLIND_SLOTS`] waits for its trade**
/// before the check is blind: the feed brings a pool's write before the
/// trade that made it reaches the check, and the first trade of a quiet
/// venue would make it blind for the moment between. About 25 seconds.
pub const BLIND_GRACE: u64 = 64;

/// **The last trades of a venue on pools whose state before is kept**,
/// judged or not, kept for each venue.
pub const FILL_WINDOW: usize = 1_000;

/// **Fills not judged for what the chain did, not for what the check
/// lacks**: another writer of the pool in the slot, a trade with no fill,
/// the pool traded twice in the transaction, the slot not confirmed, no
/// state kept (a pool the router does not keep there), a pool the feed
/// does not follow, another call on the
/// pool beside the swap, a swap the module does not price by design, a
/// swap the program stopped short of the amount it named, one paid into an
/// account the transaction closed. Kept
/// out of a venue's [`FILL_WINDOW`]: a busy venue whose pools its maker
/// writes every slot is not blind for them.
pub const STRUCTURAL: [&str; 11] = [
    "other_writer",
    "no_fill",
    "twice",
    "unconfirmed",
    "not_kept",
    "unfollowed",
    "other_call",
    "unquoted_call",
    "unquoted_route",
    "short",
    "unsaid",
];

/// **The fewest of them kept** before more than half not judged is said:
/// a venue with a few trades says nothing of a share.
pub const FILL_LEAST: usize = 64;

/// One venue's counts.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Venue {
    /// The trades of the sample, by the label of their outcome: one
    /// transaction in `selfcheck.sample`, whatever answered it.
    pub sampled: BTreeMap<&'static str, u64>,
    /// Every trade a pool the router publishes answered, sampled or not,
    /// by the label of its outcome.
    pub published: BTreeMap<&'static str, u64>,
    /// The last trades of the sample, whether each was unroutable, and
    /// the label of each.
    last: VecDeque<Outcome>,
    unroutable: usize,
    /// The slot of the last trade seen, and of the last write of a pool.
    pub traded: Option<u64>,
    pub written: Option<u64>,
    /// The slot of the first write [`BLIND_SLOTS`] or more past the last
    /// trade seen, while no trade since says otherwise.
    unseen: Option<u64>,
    /// Of the last trades on pools whose state before is kept, whether
    /// each was judged; and how many of them were not.
    fills: VecDeque<bool>,
    abstained: usize,
    /// A venue its module never routes, by design: counted, never alarmed
    /// of ([`Venues::decline`]).
    declined: bool,
}

/// **Each venue's counts and alarms**, by the venue's place in the
/// registry.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Venues {
    venues: Vec<Venue>,
    /// The slot the check began at: the head when it first looked, else
    /// its first trade or write.
    began: Option<u64>,
}

impl Venues {
    /// Counts for `n` venues.
    pub fn new(n: usize) -> Venues {
        Venues {
            venues: vec![Venue::default(); n],
            began: None,
        }
    }

    /// **The venue at `place` is one its module never routes**, by
    /// design: its trades are counted, and neither alarm is raised of it.
    pub fn decline(&mut self, place: usize) {
        if let Some(v) = self.venues.get_mut(place) {
            v.declined = true;
        }
    }

    /// **The check looks at the chain from `head`**: where it began, if it
    /// had not.
    pub fn begin(&mut self, head: u64) {
        if head > 0 {
            self.began.get_or_insert(head);
        }
    }

    /// The slot it began at.
    pub fn began(&self) -> Option<u64> {
        self.began
    }

    fn at(&mut self, place: usize, slot: u64) -> Option<&mut Venue> {
        self.began.get_or_insert(slot);
        self.venues.get_mut(place)
    }

    /// **A trade of the venue at `place` was seen** at `slot`, looked at
    /// or not.
    pub fn traded(&mut self, place: usize, slot: u64) {
        let began = self.began.unwrap_or(slot);
        if let Some(v) = self.at(place, slot) {
            v.traded = Some(v.traded.map_or(slot, |s| s.max(slot)));
            if !v.unseen_since(began) {
                v.unseen = None;
            }
        }
    }

    /// **A pool of the venue at `place` was written** at `slot`.
    pub fn written(&mut self, place: usize, slot: u64) {
        let began = self.began.unwrap_or(slot);
        if let Some(v) = self.at(place, slot) {
            v.written = Some(v.written.map_or(slot, |s| s.max(slot)));
            if v.unseen.is_none() && v.unseen_since(began) {
                v.unseen = Some(slot);
            }
        }
    }

    /// **A trade was looked at**: counted in each series it is of, and
    /// kept where it is of the sample and not forgotten.
    pub fn looked(&mut self, place: usize, looked: Looked, sampled: bool) {
        let Some(v) = self.venues.get_mut(place) else {
            return;
        };
        let outcome = looked.outcome;
        if looked.published {
            *v.published.entry(outcome.label()).or_default() += 1;
        }
        if !sampled {
            return;
        }
        *v.sampled.entry(outcome.label()).or_default() += 1;
        if matches!(
            outcome,
            Outcome::Forgotten | Outcome::Fetching | Outcome::Stopped | Outcome::Emptied
        ) {
            return;
        }
        if v.last.len() == WINDOW {
            if let Some(old) = v.last.pop_front() {
                v.unroutable -= usize::from(old.unroutable());
            }
        }
        v.unroutable += usize::from(outcome.unroutable());
        v.last.push_back(outcome);
    }

    /// **A trade of the venue at `place` on a pool whose state before is
    /// kept was judged, or not**: kept among its last [`FILL_WINDOW`].
    pub fn filled(&mut self, place: usize, judged: bool) {
        let Some(v) = self.venues.get_mut(place) else {
            return;
        };
        if v.fills.len() == FILL_WINDOW {
            if let Some(old) = v.fills.pop_front() {
                v.abstained -= usize::from(!old);
            }
        }
        v.abstained += usize::from(!judged);
        v.fills.push_back(judged);
    }

    /// **Whether the check cannot judge the venue's fills**: of its last
    /// trades kept, [`FILL_LEAST`] at least, fewer than [`FILL_LEAST`] were
    /// judged, at a share that would leave fewer than [`FILL_LEAST`] of a
    /// full [`FILL_WINDOW`]. How many were not, of how many.
    pub fn abstaining(&self, place: usize) -> Option<(usize, usize)> {
        let v = self.venues.get(place).filter(|v| !v.declined)?;
        let kept = v.fills.len();
        let judged = kept - v.abstained;
        (kept >= FILL_LEAST && judged < FILL_LEAST && judged * FILL_WINDOW < FILL_LEAST * kept)
            .then_some((v.abstained, kept))
    }

    /// The trades of the venue at `place` kept for its fills, judged or
    /// not ([`FILL_WINDOW`] at the most).
    pub fn kept_fills(&self, place: usize) -> usize {
        self.venues.get(place).map_or(0, |v| v.fills.len())
    }

    /// The counts of the venue at `place`.
    pub fn venue(&self, place: usize) -> Option<&Venue> {
        self.venues.get(place)
    }

    /// **Whether the venue's trades are unroutable**: more than
    /// [`UNROUTABLE_MOST`] of its last [`WINDOW`] trades of the sample.
    pub fn unroutable(&self, place: usize) -> bool {
        self.venues
            .get(place)
            .is_some_and(|v| !v.declined && v.unroutable > UNROUTABLE_MOST)
    }

    /// The share of the venue's last trades kept it cannot route, in
    /// basis points; 0 with none kept.
    pub fn share_bps(&self, place: usize) -> u64 {
        self.venues.get(place).map_or(0, |v| {
            (v.unroutable as u64 * 10_000)
                .checked_div(v.last.len() as u64)
                .unwrap_or(0)
        })
    }

    /// **The outcomes of the venue's last trades kept that are
    /// unroutable**, by label: what the alarm's line says.
    pub fn reasons(&self, place: usize) -> BTreeMap<&'static str, u64> {
        let mut out = BTreeMap::new();
        if let Some(v) = self.venues.get(place) {
            for o in v.last.iter().filter(|o| o.unroutable()) {
                *out.entry(o.label()).or_default() += 1;
            }
        }
        out
    }

    /// **Whether the check is blind to the venue at `head`**: a pool of it
    /// written [`BLIND_SLOTS`] or more after its last trade seen, or after
    /// the check began, [`BLIND_GRACE`] slots or more before `head`, and no
    /// trade of it seen since that says otherwise.
    pub fn blind(&self, place: usize, head: u64) -> bool {
        let (Some(v), Some(began)) = (self.venues.get(place), self.began) else {
            return false;
        };
        !v.declined
            && v.unseen_since(began)
            && v.unseen
                .is_some_and(|w| head >= w.saturating_add(BLIND_GRACE))
    }
}

impl Venue {
    /// Whether a pool of it was written [`BLIND_SLOTS`] or more after its
    /// last trade seen, or after `began`.
    fn unseen_since(&self, began: u64) -> bool {
        let since = self.traded.unwrap_or(began).max(began);
        self.written
            .is_some_and(|w| w >= since.saturating_add(BLIND_SLOTS))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn deep(outcome: Outcome) -> Looked {
        Looked {
            outcome,
            published: false,
        }
    }

    /// **The alarm is more than one in a hundred of the last thousand of
    /// the sample**: ten unroutable is not, eleven is; the forgotten, the
    /// fetching, the stopped, the emptied and the trades out of the sample
    /// are counted and kept apart; a thousand routable trades after them put it out.
    #[test]
    fn the_alarm_is_more_than_one_in_a_hundred_of_the_last_thousand() {
        let mut v = Venues::new(2);
        for _ in 0..10 {
            v.looked(0, deep(Outcome::UnknownPool), true);
        }
        for _ in 0..500 {
            v.looked(0, deep(Outcome::Forgotten), true);
            v.looked(0, deep(Outcome::Fetching), true);
            v.looked(0, deep(Outcome::Stopped), true);
            v.looked(0, deep(Outcome::Emptied), true);
            v.looked(0, deep(Outcome::Missing), false);
        }
        assert!(
            !v.unroutable(0),
            "ten, and the forgotten, fetching, stopped and emptied apart"
        );
        v.looked(0, deep(Outcome::Refused("refused:degenerate")), true);
        assert!(v.unroutable(0));
        assert!(!v.unroutable(1), "a venue's own");
        assert_eq!(v.share_bps(0), 10_000);
        let reasons = v.reasons(0);
        assert_eq!(reasons.get("unknown_pool"), Some(&10));
        assert_eq!(reasons.get("refused:degenerate"), Some(&1));
        let counted = &v.venue(0).unwrap().sampled;
        assert_eq!(counted.get("forgotten"), Some(&500));
        assert_eq!(counted.get("stopped"), Some(&500));
        assert_eq!(counted.get("emptied"), Some(&500));
        assert_eq!(counted.get("missing"), None, "out of the sample");
        v.looked(
            0,
            Looked {
                outcome: Outcome::NotHeld,
                published: true,
            },
            false,
        );
        assert_eq!(v.venue(0).unwrap().published.get("not_held"), Some(&1));
        assert_eq!(v.venue(0).unwrap().sampled.get("not_held"), None);
        for _ in 0..WINDOW {
            v.looked(0, deep(Outcome::Routable), true);
        }
        assert!(!v.unroutable(0));
        assert_eq!(v.share_bps(0), 0);
    }

    /// **Blind: a venue's pools written 1,024 slots past its last trade
    /// seen**, or past the start where none was, once the head is
    /// [`BLIND_GRACE`] slots past that write with no trade of it seen.
    #[test]
    fn a_venue_whose_pools_move_with_no_trade_seen_is_blind() {
        let mut v = Venues::new(2);
        let late = 100 + BLIND_SLOTS + BLIND_GRACE;
        v.written(0, 100);
        v.written(0, 100 + BLIND_SLOTS - 1);
        assert!(!v.blind(0, late));
        v.written(0, 100 + BLIND_SLOTS);
        assert!(!v.blind(0, late - 1), "its trade may come yet");
        assert!(v.blind(0, late), "none seen since the start");
        v.traded(0, 2_000);
        assert!(!v.blind(0, 3_000 + BLIND_SLOTS));
        v.written(0, 2_000 + BLIND_SLOTS);
        v.written(0, 2_000 + BLIND_SLOTS + 10);
        assert!(
            v.blind(0, 2_000 + BLIND_SLOTS + BLIND_GRACE),
            "from its first write past"
        );
        assert!(!v.blind(1, u64::MAX), "no pool of it written");
    }

    /// **The first trade of a quiet venue, its write come first, does not
    /// make the check blind**: the trade reaches it within
    /// [`BLIND_GRACE`] slots of the head; a trade older than the write
    /// does not put it out.
    ///
    /// Red (blind at the write): a venue quiet for seven minutes went
    /// blind and back within a second at each first trade.
    #[test]
    fn a_quiet_venues_write_before_its_trade_is_not_blind() {
        let mut v = Venues::new(1);
        v.begin(100);
        v.traded(0, 100);
        let w = 100 + BLIND_SLOTS + 500;
        v.written(0, w);
        assert!(!v.blind(0, w + 1));
        v.traded(0, w);
        assert!(!v.blind(0, w + BLIND_GRACE), "its trade came");
        v.written(0, w + BLIND_SLOTS);
        v.traded(0, w - 5);
        assert!(
            v.blind(0, w + BLIND_SLOTS + BLIND_GRACE),
            "a trade before it"
        );
    }

    /// **A venue its module declines raises no alarm**: every trade of it
    /// unroutable, its pools written with no trade seen, none of its
    /// fills judged; another venue alike raises all three.
    #[test]
    fn a_venue_its_module_declines_raises_no_alarm() {
        let mut v = Venues::new(2);
        v.decline(0);
        v.begin(1_000);
        for place in 0..2 {
            for _ in 0..=UNROUTABLE_MOST {
                v.looked(place, deep(Outcome::UnknownPool), true);
            }
            for _ in 0..FILL_LEAST {
                v.filled(place, false);
            }
            v.written(place, 1_000 + BLIND_SLOTS);
        }
        let head = 1_000 + BLIND_SLOTS + BLIND_GRACE;
        assert!(!v.unroutable(0) && !v.blind(0, head) && v.abstaining(0).is_none());
        assert!(v.unroutable(1) && v.blind(1, head) && v.abstaining(1).is_some());
        assert_eq!(v.share_bps(0), 10_000, "counted all the same");
    }

    /// **Blind: too few of a venue's last trades kept judged**, once
    /// there are enough of them: fewer than [`FILL_LEAST`], at a share
    /// that would leave fewer than that of a full window. A busy venue
    /// judged on a third of its trades (the rest sharing their slot with
    /// another writer) is not, nor one judged on one in eleven while its
    /// window fills (45 of 488); one judged on one in twenty is.
    #[test]
    fn a_venue_whose_fills_are_too_rarely_judged_is_blind() {
        let mut filling = Venues::new(2);
        for at in 0..488 {
            filling.filled(0, at % 11 == 0);
            filling.filled(1, at % 20 == 0);
        }
        assert_eq!(filling.abstaining(0), None, "45 judged of 488");
        assert!(filling.abstaining(1).is_some(), "25 judged of 488");
        let mut v = Venues::new(2);
        for _ in 0..FILL_LEAST - 1 {
            v.filled(0, false);
        }
        assert_eq!(v.abstaining(0), None, "too few");
        v.filled(0, false);
        assert_eq!(v.abstaining(0), Some((FILL_LEAST, FILL_LEAST)));
        for _ in 0..FILL_LEAST {
            v.filled(0, true);
        }
        assert_eq!(v.abstaining(0), None, "half is not fewer than half");
        // Many kept: two not judged for each judged is not blind.
        for _ in 0..FILL_WINDOW / 3 {
            v.filled(0, false);
            v.filled(0, false);
            v.filled(0, true);
        }
        assert_eq!(v.abstaining(0), None, "a third judged of many");
        // A few judged in the last thousand is.
        for _ in 0..FILL_WINDOW - (FILL_LEAST - 1) {
            v.filled(0, false);
        }
        assert!(v.abstaining(0).is_some());
        for _ in 0..FILL_WINDOW {
            v.filled(0, true);
        }
        assert_eq!(v.abstaining(0), None);
        assert_eq!(v.abstaining(1), None);
    }
}
