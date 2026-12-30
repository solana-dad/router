//! **What the fills say of each venue** ([`Verdicts`]): its figures, and
//! one of four words ([`Verdict`]): `nodata`, `green`, `probation`, `red`.
//!
//! Each fill judged is told once ([`Verdicts::observe`]) with what it
//! measured ([`Measured`]) on each axis ([`crate::bars::Axis`]):
//!
//! - a bar of the **model** passed turns the venue **red** at once, the
//!   first fill that passes it as much as any after: an absolute bar, a
//!   venue's history buys it nothing, and a venue whose program runs a
//!   build its module was not proved on is held to the same one mismatch;
//! - a **wire** fault of a build (the program took more than the build
//!   named, or less than [`PARTIAL_FLOOR_BPS`] of it where the build did
//!   not let it) turns it red the same way;
//! - the **drift** of a build is counted and said, and **never turns a
//!   venue red**: it measures how far the state moved between a quote and
//!   its fill, which no module can be faulted for. It breaks a streak of
//!   clean fills, as any bar passed does.
//!
//! **A red recovers in fills**: [`RECOVER_CLEAN`] fills in a row with no
//! bar passed turn it green again, its history kept. It is counted in
//! fills, never in time: a clock would clear a red on a venue that showed
//! nothing in the meantime, which is the wrong way back.
//!
//! **A red that starves is let back on probation.** The fills of a venue
//! that trades come from the chain whether or not the router routes it;
//! one whose fills all go unjudged shows nothing that would clear it. Once
//! the check has judged [`READMIT_FILLS`] fills of other venues since the
//! red venue's last fill of its own, or the router refused
//! [`READMIT_REFUSED`] requests while it held a venue out, the venue is let
//! back in on **probation**: still not proved, its bar still named, and
//! back to green only by the same [`RECOVER_CLEAN`] clean fills. A
//! probation that ends in a new red doubles what the next one costs, up to
//! [`READMIT_DOUBLINGS`] times: the door never closes, and never becomes
//! the way through. Neither count is a clock: a router nobody asks and the
//! chain does not trade readmits nothing.
//!
//! **A red of a hole in the feed waits for a fill to show the venue right**
//! ([`Verdicts::doubted`]). Every bar it passed was at a fill whose state
//! before may lack a write the feed lost, and had not said yet: which says
//! nothing sure of the module, nor for it. No debt paid elsewhere lets the
//! venue back; the first fill of its own judged with no bar passed does, on
//! probation. One that passes a bar on a state that is whole is a red as any.
//! A venue nobody trades then is a red as any too, once its caller says so.
//!
//! A venue told nothing is `nodata`, which is not green.

use dad_venue::info::Kind;

use crate::bars::{drift_breach, model_breach, signed_bps, Axis, Bars, Breach};

/// **Fills in a row with no bar passed that clear a red.**
pub const RECOVER_CLEAN: u64 = 20;

/// **Fills of other venues judged since a red venue's own last fill**
/// that let it back on probation, before any doubling.
pub const READMIT_FILLS: u64 = 4;

/// **Requests the router refused while it held a venue out** that let a
/// starving red venue back on probation, before any doubling: twice the
/// fills, as a refusal says there was demand, not that the venue quotes
/// right.
pub const READMIT_REFUSED: u64 = 8;

/// **How many times what a readmission costs doubles**, at most: 4, 8,
/// 16, 32, 64, 128 fills elsewhere.
pub const READMIT_DOUBLINGS: u32 = 5;

/// **What a build's leg may take of what it named and still be a fill**:
/// 90 %. Under it the program read another amount than the one written,
/// a fault of the wire, not a partial fill.
pub const PARTIAL_FLOOR_BPS: u64 = 9_000;

/// **What a venue's fills say**, in one word ([`Verdict::label`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    /// Nothing judged: not green.
    NoData,
    Green,
    /// Back in routes with the bar it passed still to answer for: neither
    /// red (it is routed) nor green (it proved nothing yet).
    Probation(Breach),
    Red(Breach),
}

impl Verdict {
    /// Its word, as `/venues` and the metrics say it.
    pub const fn label(self) -> &'static str {
        match self {
            Verdict::NoData => "nodata",
            Verdict::Green => "green",
            Verdict::Probation(_) => "probation",
            Verdict::Red(_) => "red",
        }
    }

    /// Every word, in order.
    pub const LABELS: [&'static str; 4] = ["nodata", "green", "probation", "red"];

    /// The bar it answers for, where it is red or on probation.
    pub const fn breach(self) -> Option<Breach> {
        match self {
            Verdict::Probation(b) | Verdict::Red(b) => Some(b),
            Verdict::NoData | Verdict::Green => None,
        }
    }
}

/// **What a build's leg took**, against what its instruction named.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Wire {
    /// What the build named as the leg's input.
    pub named: u64,
    /// What the program took.
    pub took: u64,
    /// The build let the leg take less than it named (a curve bought to
    /// its end): less is then a partial fill, never a fault.
    pub takes_at_most: bool,
}

/// **What one fill measured**, each axis where it was measured.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Measured {
    /// The module's quote on the state before the fill, and the truth,
    /// in the sense in which a quote over the truth promises more than
    /// the program gives.
    pub model: Option<(u64, u64)>,
    /// A build's quote then, and the same amount quoted now.
    pub drift: Option<(u64, u64)>,
    /// A build's leg whose input its instruction named.
    pub wire: Option<Wire>,
}

impl Measured {
    pub fn is_empty(&self) -> bool {
        self.model.is_none() && self.drift.is_none() && self.wire.is_none()
    }
}

/// **One venue's figures.**
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Stats {
    /// Fills judged.
    pub fills: u64,
    /// Of a build's legs, those that took less than named and not under
    /// the floor.
    pub partial: u64,
    pub wire_breaches: u64,
    /// Fills judged on the model's axis, and of them those to the atom.
    pub model_n: u64,
    pub exact_n: u64,
    pub model_abs_max_bps: u64,
    /// The largest over-quote seen; 0 where none.
    pub model_over_max_bps: u64,
    pub model_last_bps: i64,
    pub drift_n: u64,
    pub drift_abs_max_bps: u64,
    /// Bars passed, every axis.
    pub breaches: u64,
    /// The last bar passed that turned it red: what it answers for.
    pub breach: Option<Breach>,
    /// Fills in a row with no bar passed, since the last that passed one.
    pub clean_streak: u64,
    /// Every bar passed since it was last clear was at a fill whose state
    /// before a hole in the feed may have left short.
    pub of_a_hole: bool,
    /// Back in routes with `breach` still to answer for.
    pub on_probation: bool,
    /// Probations given, ever.
    pub readmissions: u64,
    /// Probations in a row that ended in a new red: the exponent of what
    /// the next one costs. Cleared only by a return to green.
    pub failed_probations: u64,
    /// All fills judged, and the refusals, at the venue's last fill while
    /// red (or its red): what was done elsewhere since is the debt paid.
    all_fills_at_breach: u64,
    refused_at_breach: u64,
}

/// **Every venue's figures and verdict**, by the venue's place in the
/// registry.
#[derive(Debug, Clone)]
pub struct Verdicts {
    venues: Vec<Stats>,
    bars: Vec<Bars>,
    /// Fills judged, every venue.
    fills: u64,
    /// Requests refused while a venue was held out.
    refused: u64,
}

impl Verdicts {
    /// The verdicts of venues of `kinds`, each by its place.
    pub fn new(kinds: &[Kind]) -> Verdicts {
        Verdicts {
            venues: vec![Stats::default(); kinds.len()],
            bars: kinds.iter().map(|k| Bars::of(*k)).collect(),
            fills: 0,
            refused: 0,
        }
    }

    /// The bars of the venue at `place`.
    pub fn bars(&self, place: usize) -> Option<Bars> {
        self.bars.get(place).copied()
    }

    /// The figures of the venue at `place`.
    pub fn stats(&self, place: usize) -> Stats {
        self.venues.get(place).copied().unwrap_or_default()
    }

    /// **What the fills say of the venue at `place`.**
    pub fn verdict(&self, place: usize) -> Verdict {
        let s = self.stats(place);
        match s.breach {
            Some(b) if s.on_probation => Verdict::Probation(b),
            Some(b) => Verdict::Red(b),
            None if s.fills == 0 => Verdict::NoData,
            None => Verdict::Green,
        }
    }

    /// The venues red now (not on probation), by place, with their bars.
    pub fn red(&self) -> Vec<(usize, Breach)> {
        self.with(|s| !s.on_probation)
    }

    /// The venues on probation, by place, with their bars.
    pub fn probation(&self) -> Vec<(usize, Breach)> {
        self.with(|s| s.on_probation)
    }

    fn with(&self, keep: impl Fn(&Stats) -> bool) -> Vec<(usize, Breach)> {
        self.venues
            .iter()
            .enumerate()
            .filter(|(_, s)| keep(s))
            .filter_map(|(at, s)| s.breach.map(|b| (at, b)))
            .collect()
    }

    /// **A fill of the venue at `place` was judged**: each axis it
    /// measured against its bar, the venue's figures and verdict, and what
    /// every starving red venue is owed. The bars passed, in the order of
    /// the axes: wire, model, drift.
    pub fn observe(&mut self, place: usize, m: &Measured) -> Vec<Breach> {
        let mut out = Vec::new();
        let Some(bars) = self.bars(place) else {
            return out;
        };
        if m.is_empty() {
            return out;
        }
        self.fills += 1;
        let (fills, refused) = (self.fills, self.refused);
        let s = &mut self.venues[place];
        s.fills += 1;
        let wire = m.wire.and_then(|w| wire_breach(w, s));
        if let Some(b) = wire {
            s.wire_breaches += 1;
            out.push(b);
            red(s, b, fills, refused);
        } else {
            if let Some((quoted, truth)) = m.model {
                if let Some(bps) = signed_bps(quoted, truth) {
                    s.model_n += 1;
                    s.exact_n += u64::from(quoted == truth);
                    s.model_abs_max_bps = s.model_abs_max_bps.max(bps.unsigned_abs());
                    if bps > 0 {
                        s.model_over_max_bps = s.model_over_max_bps.max(bps.unsigned_abs());
                    }
                    s.model_last_bps = bps;
                }
                if let Some(b) = model_breach(&bars, quoted, truth) {
                    out.push(b);
                    red(s, b, fills, refused);
                }
            }
            if let Some((then, now)) = m.drift {
                if let Some(bps) = signed_bps(then, now) {
                    s.drift_n += 1;
                    s.drift_abs_max_bps = s.drift_abs_max_bps.max(bps.unsigned_abs());
                }
                // Said, and the streak broken: never a red.
                out.extend(drift_breach(&bars, then, now));
            }
        }
        s.breaches += out.len() as u64;
        if out.is_empty() {
            s.clean_streak += 1;
            if s.of_a_hole && m.model.is_some() {
                readmitted(s);
                s.clean_streak = 1;
            }
            if s.breach.is_some() && s.clean_streak >= RECOVER_CLEAN {
                s.breach = None;
                s.on_probation = false;
                s.failed_probations = 0;
            }
        } else {
            s.clean_streak = 0;
        }
        // A red venue's own fill: what it owes is counted from here.
        if s.breach.is_some() && !s.on_probation {
            s.all_fills_at_breach = fills;
            s.refused_at_breach = refused;
        }
        self.readmit();
        out
    }

    /// **The router refused a request while it held a venue out**: the
    /// starving red venues that this pays the debt of are let back on
    /// probation. How many were.
    pub fn refused(&mut self) -> usize {
        self.refused += 1;
        let before = self.venues.iter().filter(|s| s.on_probation).count();
        self.readmit();
        self.venues
            .iter()
            .filter(|s| s.on_probation)
            .count()
            .saturating_sub(before)
    }

    /// The venues red for a hole in the feed alone, by place.
    pub fn of_a_hole(&self) -> impl Iterator<Item = usize> + '_ {
        (self.venues.iter().enumerate()).filter_map(|(at, s)| s.of_a_hole.then_some(at))
    }

    /// **Whether the red of the venue at `place` is a hole's**: every bar it
    /// passed since it was last clear was at a fill whose state before may
    /// lack a write the feed lost. No longer one, it is a red as any, its
    /// debt counted from now. One found so on probation is out again, unless
    /// a fill of its own showed it right: what let it back was a debt paid
    /// elsewhere, before the hole was told.
    pub fn doubted(&mut self, place: usize, of_a_hole: bool) {
        let (fills, refused) = (self.fills, self.refused);
        let Some(s) = self.venues.get_mut(place) else {
            return;
        };
        let shown = s.on_probation && (!of_a_hole || s.clean_streak != 0);
        if s.breach.is_none() || shown || s.of_a_hole == of_a_hole {
            return;
        }
        s.on_probation = false;
        s.of_a_hole = of_a_hole;
        s.all_fills_at_breach = fills;
        s.refused_at_breach = refused;
    }

    /// Every red venue whose debt is paid, in fills elsewhere or in
    /// requests refused, let back on probation; one red for a hole alone
    /// waits for its own fill.
    fn readmit(&mut self) {
        let (fills, refused) = (self.fills, self.refused);
        for s in &mut self.venues {
            if s.breach.is_none() || s.on_probation || s.of_a_hole {
                continue;
            }
            let doublings = s.failed_probations.min(u64::from(READMIT_DOUBLINGS));
            let in_fills =
                fills.saturating_sub(s.all_fills_at_breach) >= READMIT_FILLS << doublings;
            let in_refusals =
                refused.saturating_sub(s.refused_at_breach) >= READMIT_REFUSED << doublings;
            if in_fills || in_refusals {
                readmitted(s);
            }
        }
    }
}

/// The wire's bar on a build's leg: more than named, or less than the
/// floor where the build did not let it take less; a leg that took less
/// above the floor is partial.
fn wire_breach(w: Wire, s: &mut Stats) -> Option<Breach> {
    let under_floor = !w.takes_at_most
        && w.named > 0
        && u128::from(w.took) * 10_000 < u128::from(w.named) * u128::from(PARTIAL_FLOOR_BPS);
    // An excess under a basis point is the rounding of the amount, not
    // another amount read.
    if w.took > w.named || under_floor {
        return signed_bps(w.took, w.named)
            .filter(|bps| *bps != 0)
            .map(|bps| Breach {
                axis: Axis::Wire,
                measured_bps: bps,
                bar_bps: 0,
            });
    }
    if w.took < w.named {
        s.partial += 1;
    }
    None
}

/// The red venue is back on probation.
fn readmitted(s: &mut Stats) {
    s.of_a_hole = false;
    s.on_probation = true;
    s.clean_streak = 0;
    s.readmissions += 1;
}

/// The venue turns red on `b`: a probation that ends so costs the next
/// one twice; the debt is counted from now. The module's, until its caller
/// says the fill may be a hole's.
fn red(s: &mut Stats, b: Breach, fills: u64, refused: u64) {
    s.of_a_hole = false;
    if s.on_probation {
        s.on_probation = false;
        s.failed_probations += 1;
    }
    s.breach = Some(b);
    s.clean_streak = 0;
    s.all_fills_at_breach = fills;
    s.refused_at_breach = refused;
}

#[cfg(test)]
mod tests {
    use super::*;

    const V: usize = 0;
    const OTHER: usize = 1;

    fn verdicts() -> Verdicts {
        Verdicts::new(&[Kind::Vaults, Kind::Vaults])
    }

    fn clean() -> Measured {
        Measured {
            model: Some((1_000_000, 1_000_000)),
            ..Measured::default()
        }
    }

    /// 95 bps over the truth.
    fn over() -> Measured {
        Measured {
            model: Some((1_009_500, 1_000_000)),
            ..Measured::default()
        }
    }

    #[test]
    fn nothing_judged_is_nodata_and_a_clean_fill_is_green() {
        let mut v = verdicts();
        assert_eq!(v.verdict(V), Verdict::NoData);
        assert!(v.observe(V, &Measured::default()).is_empty());
        assert_eq!(v.verdict(V), Verdict::NoData, "nothing measured is no fill");
        assert!(v.observe(V, &clean()).is_empty());
        assert_eq!(v.verdict(V), Verdict::Green);
        assert_eq!((v.stats(V).model_n, v.stats(V).exact_n), (1, 1));
    }

    /// **One mismatch** is red at once, its bar named.
    #[test]
    fn one_mismatch_turns_a_venue_red_at_once() {
        let mut v = verdicts();
        for _ in 0..100 {
            v.observe(V, &clean());
        }
        let out = v.observe(V, &over());
        assert_eq!(out.len(), 1);
        let Verdict::Red(b) = v.verdict(V) else {
            panic!("red: {:?}", v.verdict(V));
        };
        assert_eq!((b.axis, b.measured_bps, b.bar_bps), (Axis::Model, 95, 0));
        assert_eq!(v.red(), vec![(V, b)]);
    }

    /// **A red recovers in fills**: twenty clean in a row, and a new
    /// mismatch on the way starts the count again.
    #[test]
    fn a_red_recovers_after_clean_fills_and_a_new_mismatch_restarts_the_count() {
        let mut v = verdicts();
        v.observe(V, &over());
        for _ in 0..RECOVER_CLEAN - 1 {
            v.observe(V, &clean());
        }
        assert_eq!(v.verdict(V).label(), "red");
        v.observe(V, &over());
        for _ in 0..RECOVER_CLEAN - 1 {
            v.observe(V, &clean());
        }
        assert_eq!(v.verdict(V).label(), "red", "the count began again");
        v.observe(V, &clean());
        assert_eq!(v.verdict(V), Verdict::Green);
        assert_eq!(v.stats(V).model_over_max_bps, 95, "the history is kept");
    }

    /// **Drift never turns a venue red**: said, the streak broken, the
    /// verdict unmoved.
    #[test]
    fn drift_is_said_and_never_turns_a_venue_red() {
        let mut v = verdicts();
        v.observe(V, &clean());
        let out = v.observe(
            V,
            &Measured {
                model: Some((1_000_000, 1_000_000)),
                drift: Some((1_100_000, 1_000_000)),
                wire: None,
            },
        );
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].axis, Axis::Drift);
        assert_eq!(v.verdict(V), Verdict::Green);
        assert!(v.red().is_empty());
        assert_eq!(v.stats(V).clean_streak, 0);
        assert_eq!(v.stats(V).drift_abs_max_bps, 1_000);
    }

    #[test]
    fn a_wire_fault_is_red_and_a_partial_fill_is_not() {
        let mut v = verdicts();
        let took = |took, takes_at_most| Measured {
            model: Some((1, 1)),
            drift: None,
            wire: Some(Wire {
                named: 1_000,
                took,
                takes_at_most,
            }),
        };
        assert!(v.observe(V, &took(950, false)).is_empty());
        assert_eq!(v.stats(V).partial, 1);
        assert!(v.observe(V, &took(500, true)).is_empty(), "let take less");
        assert_eq!(v.verdict(V), Verdict::Green);
        let out = v.observe(V, &took(1_001, false));
        assert_eq!((out[0].axis, out[0].measured_bps), (Axis::Wire, 10));
        assert_eq!(v.verdict(V).label(), "red");
        let mut w = verdicts();
        let out = w.observe(V, &took(800, false));
        assert_eq!((out[0].axis, out[0].measured_bps), (Axis::Wire, -2_000));
        // An atom over a large amount is under a basis point: rounding.
        let mut r = verdicts();
        let rounding = Measured {
            model: None,
            drift: None,
            wire: Some(Wire {
                named: 1_000_000_000,
                took: 1_000_000_001,
                takes_at_most: false,
            }),
        };
        assert!(r.observe(V, &rounding).is_empty());
        assert_eq!(r.verdict(V), Verdict::Green);
    }

    /// A red venue let back in shows `probation`, its bar
    /// still named, neither red nor green; and it earns green only by the
    /// same clean fills.
    #[test]
    fn a_starved_red_venue_is_on_probation_and_says_so() {
        let mut v = verdicts();
        v.observe(OTHER, &clean());
        v.observe(V, &over());
        for _ in 0..READMIT_FILLS - 1 {
            v.observe(OTHER, &clean());
        }
        assert_eq!(v.verdict(V).label(), "red");
        v.observe(OTHER, &clean());
        let Verdict::Probation(b) = v.verdict(V) else {
            panic!("on probation: {:?}", v.verdict(V));
        };
        assert_eq!(v.verdict(V).label(), "probation");
        assert_eq!(b.measured_bps, 95);
        assert!(v.red().is_empty(), "not held out");
        assert_eq!(v.probation(), vec![(V, b)]);
        for _ in 0..RECOVER_CLEAN - 1 {
            v.observe(V, &clean());
        }
        assert_eq!(v.verdict(V).label(), "probation");
        v.observe(V, &clean());
        assert_eq!(v.verdict(V), Verdict::Green);
        assert_eq!(v.stats(V).readmissions, 1);
    }

    /// A red venue that keeps being filled pays no debt: its own fills
    /// count it again from each, and it comes back through clean fills
    /// alone.
    #[test]
    fn a_red_venue_still_filled_is_never_readmitted_by_others_fills() {
        let mut v = verdicts();
        v.observe(V, &over());
        for _ in 0..10 {
            for _ in 0..READMIT_FILLS - 1 {
                v.observe(OTHER, &clean());
            }
            v.observe(V, &over());
        }
        assert_eq!(v.verdict(V).label(), "red");
        assert_eq!(v.stats(V).readmissions, 0);
    }

    /// A probation that fails doubles the next; requests refused open the
    /// door at twice the fills; a router nobody asks and the chain does
    /// not fill readmits nothing.
    #[test]
    fn a_failed_probation_doubles_the_next_and_refusals_open_the_door() {
        let mut v = verdicts();
        v.observe(V, &over());
        assert_eq!(v.refused(), 0);
        for _ in 0..READMIT_REFUSED - 2 {
            v.refused();
        }
        assert_eq!(v.verdict(V).label(), "red");
        assert_eq!(v.refused(), 1);
        assert_eq!(v.verdict(V).label(), "probation");
        v.observe(V, &over());
        assert_eq!(v.verdict(V).label(), "red");
        assert_eq!(v.stats(V).failed_probations, 1);
        for _ in 0..(READMIT_FILLS << 1) - 1 {
            v.observe(OTHER, &clean());
        }
        assert_eq!(v.verdict(V).label(), "red", "the second costs twice");
        v.observe(OTHER, &clean());
        assert_eq!(v.verdict(V).label(), "probation");
        let idle = verdicts();
        assert_eq!(idle.verdict(V), Verdict::NoData);
    }

    /// **A red of a hole is let back by its own clean fill alone**, on
    /// probation, and by the same clean fills as any to green: not by what is
    /// judged elsewhere, nor by requests refused. Once it is not a hole's any
    /// more, by a bar passed again or by its caller's word, it is a red as
    /// any, what it owes counted from there.
    #[test]
    fn a_red_of_a_hole_waits_for_a_clean_fill_of_its_own() {
        let doubted = || {
            let mut v = verdicts();
            v.observe(V, &over());
            v.doubted(V, true);
            for _ in 0..4 * READMIT_REFUSED {
                v.observe(OTHER, &clean());
                assert_eq!(v.refused(), 0);
            }
            assert_eq!(v.verdict(V).label(), "red");
            assert_eq!(v.of_a_hole().collect::<Vec<_>>(), [V]);
            v
        };
        let mut v = doubted();
        v.observe(V, &clean());
        assert_eq!(v.verdict(V).label(), "probation");
        assert_eq!(v.of_a_hole().count(), 0);
        for _ in 1..RECOVER_CLEAN {
            assert_eq!(v.verdict(V).label(), "probation");
            v.observe(V, &clean());
        }
        assert_eq!(v.verdict(V), Verdict::Green);

        let (mut again, mut said) = (doubted(), doubted());
        again.observe(V, &over());
        said.doubted(V, false);
        for mut v in [again, said] {
            assert_eq!(v.of_a_hole().count(), 0);
            for _ in 1..READMIT_REFUSED {
                assert_eq!(v.refused(), 0);
            }
            assert_eq!(v.refused(), 1);
        }
        let mut v = verdicts();
        v.doubted(V, true);
        assert_eq!(v.of_a_hole().count(), 0, "not red");

        // Let back by requests before the hole was told, it is out again;
        // not once a fill of its own showed it right.
        for own in [0, 1] {
            let mut v = verdicts();
            v.observe(V, &over());
            for _ in 0..READMIT_REFUSED {
                v.refused();
            }
            assert_eq!(v.verdict(V).label(), "probation");
            for _ in 0..own {
                v.observe(V, &clean());
            }
            v.doubted(V, true);
            assert_eq!(v.of_a_hole().count(), 1 - own);
        }
    }
}
