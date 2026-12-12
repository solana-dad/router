//! **The bars a venue's quotes are judged against** ([`Bars`]): absolute,
//! by the kind of venue, written before any fill is read.
//!
//! A quote is judged against a fill on the same state, to the atom: the
//! module's [`Pool::quote`](dad_venue::Pool::quote) on the state before the
//! fill's transaction, for the fill's own amount, against what the trader
//! received (or gave). What is left is arithmetic, and it is judged on
//! three bars, each in basis points of the truth, truncated toward zero:
//!
//! - **model**: the difference, either sign;
//! - **over**: a quote over the truth, the side on which a swap reverts,
//!   never wider than the model's bar;
//! - **drift**: a build's quote against the same amount quoted again on
//!   the state of now, the same model: how far the state moved, not the
//!   arithmetic. It is counted and said, and never turns a venue red.
//!
//! **A floor in base units** sits under the model's bars: a difference of
//! at most [`FLOOR_UNITS`] atoms is the unit, not the model. On an output
//! of 9,058 atoms two atoms are 2 bps, and a bar of 0 bps would read a
//! rounding as a defect; four atoms are within the slippage a client asks
//! for (50 bps covers four atoms of any output from 800 on), and a fault
//! of the model in proportion to the amount passes them as the amount
//! grows. Four is the count of the roundings of the shortest chain of a
//! venue's arithmetic (a fee in, a root, a delta, a fee out); a chain that
//! walks rounds more, and the floor is a bound below for it.
//!
//! **No bar is on a fee.** A venue that charges 9 % and fills what its
//! module quotes is as right as one that charges nothing: the bars measure
//! the module against the program, never the price against a market.
//!
//! | Kind | model | over | drift |
//! |---|---|---|---|
//! | `Curve`, `Vaults` | 1 | 0 | 50 |
//! | `Walk` | 5 | 1 | 100 |
//! | `Observed` | 100 | 25 | 300 |
//!
//! A curve or a pool of two vaults holds its whole state in its accounts,
//! in integers: the number must agree to the unit, and an over-quote of a
//! whole basis point is a fault, not a margin. A walk rounds at each step.
//! A venue priced from what it was seen to fill is itself a model.

use dad_venue::info::Kind;

/// **The stamp of the bars**, as `/venues` writes it (`barsSince`) and as
/// every bar passed ends (`bars since …`), byte for byte as clients have
/// always read it. A bar that changes, or a bar added, gives it a new
/// value; these bars are the numbers it has always named.
pub const BARS_SINCE: &str = "2026-09-21";

/// **The floor under the model's bars**, in base units of the side
/// compared.
pub const FLOOR_UNITS: u64 = 4;

/// **The bars of a kind of venue**, in basis points.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Bars {
    /// |quoted - truth|, either sign.
    pub model_bps: u32,
    /// quoted - truth, over the truth: the side that reverts. Never wider
    /// than `model_bps`.
    pub over_bps: u32,
    /// |quoted then - quoted now|, the same model.
    pub drift_bps: u32,
    /// The floor under the model's bars, in base units.
    pub floor_units: u64,
}

impl Bars {
    /// The bars of venues of `kind`.
    pub const fn of(kind: Kind) -> Bars {
        match kind {
            Kind::Curve | Kind::Vaults => Bars {
                model_bps: 1,
                over_bps: 0,
                drift_bps: 50,
                floor_units: FLOOR_UNITS,
            },
            Kind::Walk => Bars {
                model_bps: 5,
                over_bps: 1,
                drift_bps: 100,
                floor_units: FLOOR_UNITS,
            },
            Kind::Observed => Bars {
                model_bps: 100,
                over_bps: 25,
                drift_bps: 300,
                floor_units: FLOOR_UNITS,
            },
        }
    }
}

/// **`(quoted - truth) / truth` in basis points**, truncated toward zero
/// (an over-quote of a few atoms on a large amount is 0 bps: the
/// rounding). `None` where the truth is zero: no ratio.
pub fn signed_bps(quoted: u64, truth: u64) -> Option<i64> {
    if truth == 0 {
        return None;
    }
    let d = (i128::from(quoted) - i128::from(truth)) * 10_000 / i128::from(truth);
    Some(d.clamp(i128::from(i64::MIN), i128::from(i64::MAX)) as i64)
}

/// **Which axis a bar was passed on.**
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Axis {
    /// The module against the program, on the same state.
    Model,
    /// A build's quote against the same amount quoted now.
    Drift,
    /// What the program took against what a build named: a build's
    /// instruction read with another amount than the one written.
    Wire,
}

impl Axis {
    pub const fn label(self) -> &'static str {
        match self {
            Axis::Model => "model",
            Axis::Drift => "drift",
            Axis::Wire => "wire",
        }
    }
}

/// **A bar passed**: the axis, what was measured and the bar.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Breach {
    pub axis: Axis,
    pub measured_bps: i64,
    pub bar_bps: u32,
}

impl Breach {
    /// **What an operator reads**: the venue, the axis, the measure and
    /// the bar (`Kit Vaults: model +95 bps over the 0 bps bar (bars since …)`).
    pub fn said(&self, venue: &str) -> String {
        format!(
            "{venue}: {} {:+} bps over the {} bps bar (bars since {BARS_SINCE})",
            self.axis.label(),
            self.measured_bps,
            self.bar_bps
        )
    }
}

/// **The model's bars on one comparison**: `quoted` against `truth`, in
/// the sense in which a quote over the truth promises the trader more
/// than the program gives. `None` within the bars or the floor.
pub fn model_breach(bars: &Bars, quoted: u64, truth: u64) -> Option<Breach> {
    let bps = signed_bps(quoted, truth)?;
    if quoted.abs_diff(truth) <= bars.floor_units {
        return None;
    }
    if bps > i64::from(bars.over_bps) {
        return Some(Breach {
            axis: Axis::Model,
            measured_bps: bps,
            bar_bps: bars.over_bps,
        });
    }
    (bps.unsigned_abs() > u64::from(bars.model_bps)).then_some(Breach {
        axis: Axis::Model,
        measured_bps: bps,
        bar_bps: bars.model_bps,
    })
}

/// **The drift's bar on a build**: what it quoted then against the same
/// amount quoted now. `None` within it.
pub fn drift_breach(bars: &Bars, then: u64, now: u64) -> Option<Breach> {
    let bps = signed_bps(then, now)?;
    (bps.unsigned_abs() > u64::from(bars.drift_bps)).then_some(Breach {
        axis: Axis::Drift,
        measured_bps: bps,
        bar_bps: bars.drift_bps,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_kind_has_bars_and_over_is_never_wider_than_the_model() {
        for kind in [Kind::Curve, Kind::Vaults, Kind::Walk, Kind::Observed] {
            let b = Bars::of(kind);
            assert!(b.over_bps <= b.model_bps, "{kind:?}");
            assert!(b.model_bps < b.drift_bps, "{kind:?}");
            assert_eq!(b.floor_units, FLOOR_UNITS);
        }
    }

    #[test]
    fn basis_points_are_signed_and_truncated_toward_zero() {
        assert_eq!(signed_bps(10_001, 10_000), Some(1));
        assert_eq!(signed_bps(9_999, 10_000), Some(-1));
        assert_eq!(signed_bps(1_000_000_050, 1_000_000_000), Some(0));
        assert_eq!(signed_bps(5, 0), None);
    }

    /// A few atoms on a small output are the unit: under the floor, no
    /// bar; one atom past it on the same output, the over bar of 0 bps.
    #[test]
    fn a_few_base_units_are_the_unit_and_one_more_is_the_model() {
        let b = Bars::of(Kind::Vaults);
        assert_eq!(model_breach(&b, 9_058, 9_056), None);
        assert_eq!(model_breach(&b, 9_060, 9_056), None);
        let over = model_breach(&b, 9_061, 9_056).expect("five atoms over");
        assert_eq!(
            (over.axis, over.measured_bps, over.bar_bps),
            (Axis::Model, 5, 0)
        );
    }

    /// Under the truth by more than a basis point passes the model's bar,
    /// not the over bar; at a basis point it is the rounding.
    #[test]
    fn an_under_quote_passes_the_model_bar_and_one_bp_is_the_rounding() {
        let b = Bars::of(Kind::Vaults);
        assert_eq!(model_breach(&b, 999_900, 1_000_000), None);
        let under = model_breach(&b, 999_800, 1_000_000).expect("2 bps under");
        assert_eq!((under.measured_bps, under.bar_bps), (-2, 1));
    }

    #[test]
    fn drift_is_judged_on_its_own_bar() {
        let b = Bars::of(Kind::Curve);
        assert_eq!(drift_breach(&b, 1_004_900, 1_000_000), None);
        let d = drift_breach(&b, 1_005_100, 1_000_000).expect("51 bps");
        assert_eq!((d.axis, d.measured_bps, d.bar_bps), (Axis::Drift, 51, 50));
    }

    #[test]
    fn a_breach_names_its_venue_axis_measure_and_bar() {
        let b = Breach {
            axis: Axis::Model,
            measured_bps: 95,
            bar_bps: 0,
        };
        assert_eq!(
            b.said("Kit Vaults"),
            format!("Kit Vaults: model +95 bps over the 0 bps bar (bars since {BARS_SINCE})")
        );
    }
}
