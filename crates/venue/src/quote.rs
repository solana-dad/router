//! **A quote: what a swap pays on a pool, from the state a caller holds.**
//!
//! The amounts of a [`Query`] and of a [`Quoted`] are the TRADER's: what
//! leaves the trader's source account and what arrives in the destination
//! account, Token-2022 transfer fees included. That is the boundary the
//! program's guarantees are written on and the one a proof measures, so it
//! is the only one a module speaks.
//!
//! A quote is integer arithmetic, rounded where the program rounds. It
//! promises nothing about the future: the state moves with every trade, and
//! the trader's slippage covers the time between a quote and its
//! transaction. What a quote never does is make up an input it does not
//! hold.

use solana_address::Address;

use crate::account::{Accounts, Clock};

/// Which amount the trader pins.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Mode {
    /// The input is exact; the output is quoted. The venue's ordinary swap.
    ExactIn,
    /// The output is exact; the input is quoted. **The venue's
    /// pinned-output instruction**, in a query as in a leg: it exists where
    /// the venue pins that side ([`Info::pins`](crate::Info::pins)), and a
    /// query is priced where the module also computes what that
    /// instruction takes
    /// ([`Info::quotes_exact_out`](crate::Info::quotes_exact_out), which a
    /// pool can narrow: [`Pool::quotes_exact_out`](crate::Pool::quotes_exact_out)).
    ///
    /// On a side with no such instruction there is no exact-out swap to
    /// price or to build. A caller that must deliver an exact output there
    /// searches for the smallest input whose [`Mode::ExactIn`] quote reaches
    /// it, and sends an exact-in leg.
    ExactOut,
}

/// **How far a leg may walk.** A pool that prices by walking tick or bin
/// arrays names those arrays as accounts of its instruction, and how many
/// fit depends on the transaction around the leg: one leg alone carries
/// more of them than three in a row. The caller that knows the route says
/// how many; a quote walks exactly the arrays the leg built for the same
/// `Walk` will name, never more (it would promise a price the chain does not
/// pay) and never fewer (it would refuse depth the transaction has).
///
/// A venue that does not walk ignores it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Walk(pub u8);

impl Walk {
    /// As many arrays as the venue ever names.
    pub const WIDEST: Walk = Walk(u8::MAX);
}

impl Default for Walk {
    fn default() -> Self {
        Walk::WIDEST
    }
}

/// One quote on a pool.
#[derive(Clone, Copy)]
pub struct Query<'a> {
    /// What the caller holds besides the pool itself.
    pub accounts: &'a dyn Accounts,
    pub clock: &'a Clock,
    /// The mint the trader gives.
    pub input: Address,
    /// [`Mode::ExactIn`]: what the trader gives. [`Mode::ExactOut`]: what
    /// the trader wants.
    pub amount: u64,
    pub mode: Mode,
    pub walk: Walk,
}

/// What a swap pays on the state quoted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Quoted {
    /// [`Mode::ExactIn`]: what the trader receives. [`Mode::ExactOut`]: what
    /// the trader gives.
    pub amount: u64,
    /// What the venue charged on this swap (its trade, protocol and creator
    /// fees together), in atoms of `fee_mint`.
    pub fee_amount: u64,
    pub fee_mint: Address,
    /// The turns of the swap loop on a pool that walks: what the leg's
    /// compute is declared on. `None` elsewhere.
    pub walk_steps: Option<u16>,
}

/// **Why there is no number.** A closed list: callers count the labels.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refusal {
    /// An account the formula reads is not held by the caller. Worth asking
    /// again once it is.
    NotHeld(Address),
    /// An account the formula reads is not on chain.
    Absent(Address),
    /// The input mint is not one of the pool's.
    NotThePool,
    /// The pool does not trade now: its curve is complete, it migrated, it
    /// is disabled or not open yet.
    Inactive(&'static str),
    /// From a quote ([`Pool::quote`](crate::Pool::quote)): the pool cannot
    /// fill the amount. From a spot answer
    /// ([`Pool::at_spot`](crate::Pool::at_spot)): the pool has nothing to
    /// trade that way at any amount, and the amount is not why.
    NoDepth,
    /// A shape the module does not quote: a [`Mode::ExactOut`] query where
    /// [`Pool::quotes_exact_out`](crate::Pool::quotes_exact_out) is false, a
    /// curve type it does not know, a mint whose transfers it does not
    /// price.
    Unsupported(&'static str),
    /// A state or an account that does not read as the venue's, or a
    /// query that is no swap: an amount of zero. Zero is answered before
    /// anything else is looked at, the mode included.
    Degenerate(&'static str),
}

impl Refusal {
    pub const LABELS: [&'static str; 7] = [
        "not_held",
        "absent",
        "not_the_pool",
        "inactive",
        "no_depth",
        "unsupported",
        "degenerate",
    ];

    pub fn label(&self) -> &'static str {
        match self {
            Refusal::NotHeld(_) => "not_held",
            Refusal::Absent(_) => "absent",
            Refusal::NotThePool => "not_the_pool",
            Refusal::Inactive(_) => "inactive",
            Refusal::NoDepth => "no_depth",
            Refusal::Unsupported(_) => "unsupported",
            Refusal::Degenerate(_) => "degenerate",
        }
    }

    /// The detail for a human: the account or the rule.
    pub fn detail(&self) -> String {
        match self {
            Refusal::NotHeld(k) => format!("{k} is not held"),
            Refusal::Absent(k) => format!("{k} is not on chain"),
            Refusal::NotThePool => "the input mint is not one of the pool's".to_string(),
            Refusal::Inactive(why) | Refusal::Unsupported(why) | Refusal::Degenerate(why) => {
                (*why).to_string()
            }
            Refusal::NoDepth => {
                "the pool cannot fill this amount, or has nothing to trade that way".to_string()
            }
        }
    }
}

impl std::fmt::Display for Refusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.label(), self.detail())
    }
}

impl std::error::Error for Refusal {}

#[cfg(test)]
mod tests {
    use super::*;

    /// Where a refusal's label sits in [`Refusal::LABELS`]. The `match` has
    /// no wildcard: a variant added without a place here does not compile.
    fn place(r: &Refusal) -> usize {
        match r {
            Refusal::NotHeld(_) => 0,
            Refusal::Absent(_) => 1,
            Refusal::NotThePool => 2,
            Refusal::Inactive(_) => 3,
            Refusal::NoDepth => 4,
            Refusal::Unsupported(_) => 5,
            Refusal::Degenerate(_) => 6,
        }
    }

    /// The list of labels and the labels the variants answer are one list,
    /// with no label twice and none left over.
    #[test]
    fn the_labels_are_the_variants_one_each() {
        let k = Address::default();
        let every = [
            Refusal::NotHeld(k),
            Refusal::Absent(k),
            Refusal::NotThePool,
            Refusal::Inactive("x"),
            Refusal::NoDepth,
            Refusal::Unsupported("x"),
            Refusal::Degenerate("x"),
        ];
        let mut seen = [false; Refusal::LABELS.len()];
        for r in &every {
            assert_eq!(Refusal::LABELS[place(r)], r.label(), "{r}");
            seen[place(r)] = true;
        }
        assert!(seen.iter().all(|&s| s), "a label no variant answers");
        let mut unique = Refusal::LABELS.to_vec();
        unique.sort_unstable();
        unique.dedup();
        assert_eq!(unique.len(), Refusal::LABELS.len());
    }

    #[test]
    fn a_refusal_reads_as_its_label_and_its_detail() {
        assert_eq!(
            Refusal::Inactive("the curve is complete").to_string(),
            "inactive: the curve is complete"
        );
        let k = Address::new_from_array([3; 32]);
        assert_eq!(
            Refusal::NotHeld(k).to_string(),
            format!("not_held: {k} is not held")
        );
    }

    #[test]
    fn a_walk_is_the_widest_unless_the_caller_says() {
        assert_eq!(Walk::default(), Walk::WIDEST);
    }
}
