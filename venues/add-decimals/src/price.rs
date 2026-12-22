//! **What a trade pays**: a wrapped token is `1 / multiplier` of the one it
//! wraps, both ways, with no fee.

/// Which way a trade goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Way {
    /// Gives the underlying token, mints the wrapped one.
    Wrap,
    /// Burns the wrapped token, gives the underlying one back.
    Unwrap,
}

/// What a trade takes and pays.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Traded {
    /// What leaves the trader: all of the amount to wrap, and to unwrap
    /// the most of it that is whole atoms of the underlying token.
    pub takes: u64,
    pub out: u64,
}

/// **A trade of `amount`**, as the program works it out. `None` where the
/// wrapped amount is past a `u64`, which the program refuses.
pub fn traded(way: Way, multiplier: u64, amount: u64) -> Option<Traded> {
    match way {
        Way::Wrap => Some(Traded {
            takes: amount,
            out: amount.checked_mul(multiplier)?,
        }),
        Way::Unwrap => {
            let out = amount.checked_div(multiplier)?;
            Some(Traded {
                takes: out.checked_mul(multiplier)?,
                out,
            })
        }
    }
}

/// **What `amount` is worth at the rate**: of the input, what it pays,
/// rounded up; of the output (`exact_in` false), what it costs, rounded
/// down. [`u64::MAX`] is that much at least.
pub fn at_spot(way: Way, multiplier: u64, amount: u64, exact_in: bool) -> u64 {
    let multiplied = (way == Way::Wrap) == exact_in;
    if multiplied {
        amount.saturating_mul(multiplier)
    } else if exact_in {
        amount.div_ceil(multiplier)
    } else {
        amount / multiplier
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Wrapping multiplies; unwrapping divides, and takes what it pays
    /// for and no more.
    #[test]
    fn a_trade_is_the_multiplier_both_ways() {
        let trade = |way, amount| traded(way, 1_000, amount).map(|t| (t.takes, t.out));
        assert_eq!(trade(Way::Wrap, 7), Some((7, 7_000)));
        assert_eq!(trade(Way::Unwrap, 7_999), Some((7_000, 7)));
        assert_eq!(trade(Way::Unwrap, 999), Some((0, 0)));
        assert_eq!(
            trade(Way::Wrap, u64::MAX / 1_000),
            Some((18_446_744_073_709_551, 18_446_744_073_709_551_000))
        );
        assert_eq!(trade(Way::Wrap, u64::MAX / 1_000 + 1), None);
    }

    /// The rate, rounded against the trade either way.
    #[test]
    fn the_rate_is_rounded_outward() {
        assert_eq!(at_spot(Way::Wrap, 1_000, 7, true), 7_000);
        assert_eq!(at_spot(Way::Wrap, 1_000, 7_999, false), 7);
        assert_eq!(at_spot(Way::Unwrap, 1_000, 7_001, true), 8);
        assert_eq!(at_spot(Way::Unwrap, 1_000, 8, false), 8_000);
        assert_eq!(at_spot(Way::Wrap, 1_000, u64::MAX, true), u64::MAX);
    }
}
