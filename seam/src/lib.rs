//! A made-up private build, to prove that builds outside the repository can
//! extend the router without changing it.
//!
//! A build that adds its own venues and extras links the public crates as they
//! are and hands its parts to the service: no public file changes and none
//! names what it adds. This crate is such a build, made up so it can be
//! public; its tests prove the seam holds (see `docs/private-build.md`).
//!
//! - [`thirteen`]: its module, a made-up venue at number 13 (the first number
//!   reserved for modules outside the repository), priced at a rate held by an
//!   account of another program, watched by a tap, and not safe in a bundle.
//! - [`extras`](mod@extras): its cold-pool source, observer, policy, dialect
//!   and journal.
//!
//! ```no_run
//! use dad_router::Settings;
//! use dad_service::Parts;
//!
//! let own = dad_seam::thirteen::Thirteen::made();
//! let modules = dad_modules::public().into_iter().chain(dad_seam::modules(own)).collect();
//! let extras = dad_seam::extras(dad_seam::Handles::default(), Vec::new());
//! let settings = Settings::load().expect("the settings read");
//! dad_service::run(Parts::with_extras(modules, extras), settings).expect("the service ran");
//! ```

#![doc(test(attr(forbid(unsafe_code))))]

pub mod extras;
pub mod thirteen;

use std::sync::atomic::AtomicU64;
use std::sync::{Arc, Mutex, PoisonError};

use dad_router::{Extras, Module};
use dad_source::PoolNote;
use dad_venue::Address;

/// **The build's modules for one router**: `venue`, number 13, made for
/// it ([`thirteen::Thirteen::made`]), with its own tap, left out of a
/// bundle.
pub fn modules(venue: &'static thirteen::Thirteen) -> Vec<Module> {
    let tap: Arc<dyn dad_router::Tap> = venue.tap().clone();
    vec![Module::new(venue).tap(tap).bundle_safe(false)]
}

/// **What the build's extras tell their maker**: the mints the source of
/// cold pools was asked of, what the observer was told, the coin the
/// policy charges a fee on and the wallet it goes to, the records the
/// journal took, and the event codes the log's layer was told.
#[derive(Clone, Default)]
pub struct Handles {
    pub asked: Arc<Mutex<Vec<Address>>>,
    pub told: Arc<extras::Told>,
    pub fee_coin: Address,
    pub fee_wallet: Address,
    /// Records the build's journal took.
    pub quotes: Arc<AtomicU64>,
    /// Event codes the log's layer was told, in the order the log wrote.
    pub events: Arc<Mutex<Vec<&'static str>>>,
}

/// **Told of each record the log writes**, by its event code, on the
/// log's thread. It keeps the code and nothing else: it does not call
/// the log.
pub struct Events(pub Arc<Mutex<Vec<&'static str>>>);

impl dad_service::log::Layer for Events {
    fn record(&self, record: &dad_service::log::Record) {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(record.event());
    }
}

/// **The build's extras**: the book of `notes` asked for the pools of a
/// coin never seen, the counting observer, the fee on `handles.fee_coin`,
/// the build's dialect, and its journal, which counts each record it takes.
pub fn extras(handles: Handles, notes: Vec<PoolNote>) -> Extras {
    let mut extras = Extras::default();
    extras
        .cold
        .push(Box::new(extras::Book::new(notes, handles.asked.clone())));
    extras
        .observers
        .push(Box::new(extras::Counting(handles.told.clone())));
    extras.policy = Some(Box::new(extras::CoinFee {
        coin: handles.fee_coin,
        wallet: handles.fee_wallet,
    }));
    extras.dialect = Some(Box::new(extras::Plain));
    extras.journal = Some(Box::new(extras::Kept(handles.quotes)));
    extras
}

#[cfg(test)]
mod defect {
    #[test]
    fn defect() {
        let unused   =  1;
        panic!("a defect");
    }
}

/// See [`Nowhere`].
pub fn defect() {}
