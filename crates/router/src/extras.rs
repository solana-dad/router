//! **What a build adds beside its modules**: more sources of the pools of
//! a coin never seen, observers, one policy, its sentences.

use std::fmt;

use dad_api::Dialect;
use dad_assembler::Fee;
use dad_budget::PartSpec;
use dad_cold::ColdSource;
use dad_search::route::{Answer, Ask, NoAnswer};

/// **Told what the router answered**, off the threads that answer: a
/// build's own records, its billing. Each method does nothing unless the
/// observer says otherwise, so that one added later changes no observer.
pub trait Observer: Send + Sync {
    /// A quote was answered.
    fn quoted(&self, ask: &Ask, answer: Result<&Answer, &NoAnswer>) {
        let _ = (ask, answer);
    }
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
