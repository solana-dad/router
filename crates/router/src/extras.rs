//! **What a build adds beside its modules**: more sources of the pools of
//! a coin never seen, observers, one policy, its sentences.

use std::fmt;

use dad_api::{Code, Dialect};
use dad_assembler::Fee;
use dad_budget::PartSpec;
use dad_cold::ColdSource;
use dad_search::route::{Answer, Ask, NoAnswer};
use dad_venue::{Address, Mode};

use crate::Record;

/// **Told what the router answered**, off the threads that answer: a
/// build's own records, its billing. Each method does nothing unless the
/// observer says otherwise, so that one added later changes no observer.
pub trait Observer: Send + Sync {
    /// A quote was answered: a request's, or a build's. A live quote priced
    /// again is told by [`Observer::recorded`] alone.
    fn quoted(&self, ask: &Ask, answer: Result<&Answer, &NoAnswer>) {
        let _ = (ask, answer);
    }

    /// The record of every quote answered, a live one's too: its id, the
    /// call it is of, the newest slot held and the time it took, beside its
    /// ask and its answer.
    fn recorded(&self, record: &Record) {
        let _ = record;
    }

    /// A build was answered: made, or refused and why. One cut at its
    /// caller's deadline is not told.
    fn built(&self, build: &BuildRecord) {
        let _ = build;
    }

    /// The self-check looked at a trade of the chain, and what it said of
    /// the router's own quote of it.
    fn judged(&self, trade: &TradeRecord) {
        let _ = trade;
    }
}

/// **The record of a build**, as [`Observer::built`] is told it.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct BuildRecord {
    /// The quote it was built from; none where it was refused.
    pub quote_id: Option<u64>,
    /// Whether the transaction's bytes were asked for.
    pub serialized: bool,
    pub made: Result<Made, Code>,
    /// The newest slot the router held when it answered.
    pub head: u64,
    pub micros: u64,
}

/// **What a build made**, in numbers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct Made {
    /// The transaction's size, where its bytes were asked for.
    pub bytes: Option<u64>,
    /// The accounts its instructions name, programs too, each once.
    pub accounts: u64,
    pub compute_units: u32,
}

/// **The record of a trade the self-check looked at**, as
/// [`Observer::judged`] is told it: one a pool of a transaction.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct TradeRecord {
    /// As [`crate::venues::Violation::signature`] writes it.
    pub signature: String,
    pub slot: u64,
    /// The venue's name ([`dad_venue::Info::name`]).
    pub venue: &'static str,
    pub pool: Address,
    /// What the trader gave and received, each a mint and an amount; none
    /// where no one fill was read.
    pub fill: Option<[(Address, u64); 2]>,
    /// The side the trade was judged with pinned, and what the router
    /// quotes for it on the other, where it was judged.
    pub quoted: Option<(Mode, u64)>,
    /// What the router promises over what the chain gave, in basis points:
    /// more promised is positive, whichever side is pinned.
    pub bps: Option<i64>,
    /// `exact`, `within` its venue's bar, `breach`, or why it was not
    /// judged: the words of `selfcheck_fills_total`.
    pub verdict: &'static str,
}

/// **The one hook a build has on a request's path.** Each method answers
/// what the repository's router does unless the policy says otherwise.
pub trait Policy: Send + Sync {
    /// The integrator's fee of a request that names none: none.
    fn fee(&self, ask: &Ask) -> Option<Fee> {
        let _ = ask;
        None
    }
}

/// **The extras of a build.** The repository's router has none. A build
/// makes them from [`Extras::default`] and sets what it adds, so that an
/// extra added later changes no build.
#[derive(Default)]
#[non_exhaustive]
pub struct Extras {
    /// Asked for the pools of a coin never seen, after the directory and
    /// the provider, in this order.
    pub cold: Vec<Box<dyn ColdSource>>,
    pub observers: Vec<Box<dyn Observer>>,
    pub policy: Option<Box<dyn Policy>>,
    /// The sentences answers are written in; `None`: the repository's
    /// English.
    pub dialect: Option<Box<dyn Dialect>>,
    /// The build's journal ([`crate::Journal`]), the first to be offered
    /// every record when set. The service appends the log's ring with
    /// [`Extras::chain_journal`], even when the build set none.
    pub journal: Option<Box<dyn crate::Journal>>,
    journals_after: Vec<Box<dyn crate::Journal>>,
    /// The parts of the ledger the build's own structures are (the
    /// service's log, a build's caches), declared in the router's ledger
    /// beside its own and found there by name.
    pub parts: Vec<PartSpec>,
}

impl Extras {
    /// **Appends a journal** after the build's own. Before a quote is
    /// served, each must take its record. If one has no room, the router
    /// retries it without offering the record to the earlier ones again.
    pub fn chain_journal(&mut self, journal: Box<dyn crate::Journal>) {
        self.journals_after.push(journal);
    }

    pub(crate) fn journals(&self) -> impl Iterator<Item = &dyn crate::Journal> + Clone {
        self.journal
            .iter()
            .chain(&self.journals_after)
            .map(Box::as_ref)
    }
}

impl fmt::Debug for Extras {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Extras")
            .field("cold", &self.cold.len())
            .field("observers", &self.observers.len())
            .field("policy", &self.policy.is_some())
            .field("dialect", &self.dialect.is_some())
            .field("journal", &self.journal.is_some())
            .field("journals_after", &self.journals_after.len())
            .field(
                "parts",
                &self.parts.iter().map(|p| p.name).collect::<Vec<_>>(),
            )
            .finish()
    }
}
