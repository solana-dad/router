//! **The priority fee a build declares**, from the three fields that can
//! name it, and the tip one of them can carry.
//!
//! A number the client wrote wins over a delegation, in today's order:
//!
//! 1. `transactionsFeeLamports`, the older name of the total;
//! 2. `prioritizationFeeLamports` as a number;
//! 3. `computeUnitPriceMicroLamports`, a price a unit the client chose;
//! 4. `"auto"`, or `{"priorityLevelWithMaxLamports": {"maxLamports": n}}`:
//!    the chain's price, at most `n` lamports;
//! 5. nothing.
//!
//! A zero written is a zero wanted: it is not replaced by the chain's
//! price. The price a unit is charged on the compute limit the build
//! declares, at least a lamport and at most what the client allowed.
//!
//! `{"jitoTipLamports": n}` and `{"jitoTipLamportsWithPayer": {"lamports":
//! n}}` name a tip instead, and no priority fee.

use dad_assembler::Priority;

use crate::shapes::PriorityFee;

/// **What `prioritizationFeeLamports` asks of the priority fee.**
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Asked {
    /// Nothing, or a form that names no fee: none. Not the chain's price:
    /// who asks for nothing delegates nothing.
    #[default]
    None,
    /// A total in lamports, as the client wrote it.
    Exact(u64),
    /// The chain's price, at most this many lamports.
    Auto { most: u64 },
}

/// **What a build request asks of the priority fee**, from its three
/// fields.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct PriorityAsk {
    /// `transactionsFeeLamports`.
    pub total: Option<u64>,
    /// `prioritizationFeeLamports`.
    pub asked: Asked,
    /// `computeUnitPriceMicroLamports`.
    pub per_unit: Option<u64>,
}

/// **Where a price a unit comes from**, the word `costs` says it with.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Source {
    /// The client wrote it.
    Client,
    /// The chain's recent price, within the router's bounds.
    Chain,
    /// The router's least: the chain said nothing, or nothing but zeros.
    Floor,
    /// The router's most: the chain's price was above it.
    Ceiling,
    /// No priority fee.
    None,
}

impl Source {
    pub const fn label(self) -> &'static str {
        match self {
            Source::Client => "client",
            Source::Chain => "chain",
            Source::Floor => "floor",
            Source::Ceiling => "ceiling",
            Source::None => "none",
        }
    }
}

/// **The chain's price a unit, as the caller read it**, in micro-lamports,
/// and which of [`Source::Chain`], [`Source::Floor`] or
/// [`Source::Ceiling`] it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Market {
    pub micro_lamports: u64,
    pub source: Source,
}

/// **The three fields read**, and the tip in lamports a tip form names
/// (`jitoTipLamports`, `jitoTipLamportsWithPayer`), more than nothing.
pub fn read(
    prioritization: Option<PriorityFee>,
    transactions_fee_lamports: Option<u64>,
    compute_unit_price_micro_lamports: Option<u64>,
) -> (PriorityAsk, Option<u64>) {
    let (asked, tip) = match prioritization {
        None | Some(PriorityFee::Unread) => (Asked::None, None),
        Some(PriorityFee::Lamports(n)) => (Asked::Exact(n), None),
        Some(PriorityFee::Auto) => (Asked::Auto { most: u64::MAX }, None),
        Some(PriorityFee::AutoAtMost(most)) => (Asked::Auto { most }, None),
        Some(PriorityFee::Tip(n) | PriorityFee::TipWithPayer(n)) => (Asked::None, Some(n)),
    };
    (
        PriorityAsk {
            total: transactions_fee_lamports,
            asked,
            per_unit: compute_unit_price_micro_lamports,
        },
        tip.filter(|lamports| *lamports > 0),
    )
}

/// **The priority fee to build with, and where its price comes from**,
/// in the order of the [module](self).
pub fn resolve(ask: &PriorityAsk, market: Market) -> (Priority, Source) {
    let written = match (ask.total, ask.asked) {
        (Some(n), _) if n > 0 => Some(n),
        (None, Asked::Exact(n)) if n > 0 => Some(n),
        _ => None,
    };
    if let Some(lamports) = written {
        return (Priority::Total(lamports), Source::Client);
    }
    if let Some(micro_lamports) = ask.per_unit.filter(|micro| *micro > 0) {
        return (
            Priority::PerUnit {
                micro_lamports,
                most: u64::MAX,
            },
            Source::Client,
        );
    }
    if ask.total == Some(0) || ask.asked == Asked::Exact(0) {
        return (Priority::None, Source::None);
    }
    match ask.asked {
        Asked::Auto { most } => (
            Priority::PerUnit {
                micro_lamports: market.micro_lamports,
                most,
            },
            market.source,
        ),
        Asked::None | Asked::Exact(_) => (Priority::None, Source::None),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MARKET: Market = Market {
        micro_lamports: 7_000,
        source: Source::Chain,
    };

    fn resolved(
        prioritization: Option<PriorityFee>,
        total: Option<u64>,
        per_unit: Option<u64>,
    ) -> (Priority, &'static str) {
        let (ask, _) = read(prioritization, total, per_unit);
        let (priority, source) = resolve(&ask, MARKET);
        (priority, source.label())
    }

    /// Each rung of the order, and a zero written as a zero.
    #[test]
    fn a_number_written_wins_over_a_delegation() {
        let auto = Some(PriorityFee::Auto);
        assert_eq!(
            resolved(auto, Some(900), Some(5)),
            (Priority::Total(900), "client")
        );
        assert_eq!(
            resolved(Some(PriorityFee::Lamports(800)), None, Some(5)),
            (Priority::Total(800), "client")
        );
        // The older name wins even where it is zero and the other is not.
        assert_eq!(
            resolved(Some(PriorityFee::Lamports(800)), Some(0), None),
            (Priority::None, "none")
        );
        assert_eq!(
            resolved(auto, None, Some(5)),
            (
                Priority::PerUnit {
                    micro_lamports: 5,
                    most: u64::MAX
                },
                "client"
            )
        );
        assert_eq!(
            resolved(auto, None, None),
            (
                Priority::PerUnit {
                    micro_lamports: 7_000,
                    most: u64::MAX
                },
                "chain"
            )
        );
        assert_eq!(
            resolved(Some(PriorityFee::AutoAtMost(300)), None, Some(0)),
            (
                Priority::PerUnit {
                    micro_lamports: 7_000,
                    most: 300
                },
                "chain"
            )
        );
        assert_eq!(resolved(auto, Some(0), None), (Priority::None, "none"));
        assert_eq!(
            resolved(Some(PriorityFee::Lamports(0)), None, None),
            (Priority::None, "none")
        );
        assert_eq!(resolved(None, None, None), (Priority::None, "none"));
        assert_eq!(
            resolved(Some(PriorityFee::Unread), None, None),
            (Priority::None, "none")
        );
        // A tip names no priority fee.
        let (ask, tip) = read(Some(PriorityFee::Tip(10_000)), None, None);
        assert_eq!((ask.asked, tip), (Asked::None, Some(10_000)));
        let (_, tip) = read(Some(PriorityFee::TipWithPayer(0)), None, None);
        assert_eq!(tip, None);
    }
}
