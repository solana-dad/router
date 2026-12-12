//! **The build's extras**: a source of the pools of coins never seen, an
//! observer of what the router answered, a policy that sets a fee, a
//! dialect that writes one venue's label and one sentence its own way,
//! and a journal that counts each record it takes.
//! Each is a value of the public trait it implements, made here.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use dad_api::{Code, Dialect, English};
use dad_assembler::Fee;
use dad_cold::ColdSource;
use dad_router::{Behind, Journal, Observer, Policy, Record};
use dad_search::route::{Answer, Ask, NoAnswer};
use dad_source::{PoolNote, Reading};
use dad_venue::{Address, Info};

use crate::thirteen;

/// **A book of pools**: the notes the build knows of, answered by mint;
/// each mint it is asked of, kept in order.
pub struct Book {
    notes: Vec<PoolNote>,
    asked: Arc<Mutex<Vec<Address>>>,
}

impl Book {
    /// The book of `notes`, telling `asked` of each mint it is asked of.
    pub fn new(notes: Vec<PoolNote>, asked: Arc<Mutex<Vec<Address>>>) -> Book {
        Book { notes, asked }
    }
}

impl ColdSource for Book {
    fn pools_of<'a>(&'a self, mint: &'a Address) -> Reading<'a, Vec<PoolNote>> {
        self.asked
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(*mint);
        let found = self
            .notes
            .iter()
            .filter(|n| n.mints.contains(mint))
            .cloned()
            .collect();
        Box::pin(async move { Ok(found) })
    }
}

/// **What the observer was told**: the quotes answered with a route, and
/// those answered with none.
#[derive(Debug, Default)]
pub struct Told {
    pub routed: AtomicU64,
    pub refused: AtomicU64,
}

/// **An observer** that counts what it is told.
pub struct Counting(pub Arc<Told>);

impl Observer for Counting {
    fn quoted(&self, _ask: &Ask, answer: Result<&Answer, &NoAnswer>) {
        let count = match answer {
            Ok(_) => &self.0.routed,
            Err(_) => &self.0.refused,
        };
        count.fetch_add(1, Ordering::Relaxed);
    }
}

/// **The build's fee**: [`FEE_BPS`] of the input of a quote that buys
/// `coin` and names no fee of its own, to `wallet`.
pub struct CoinFee {
    pub coin: Address,
    pub wallet: Address,
}

/// What the build's fee takes.
pub const FEE_BPS: u16 = 20;

impl Policy for CoinFee {
    fn fee(&self, ask: &Ask) -> Option<Fee> {
        (ask.output == self.coin).then_some(Fee {
            wallet: self.wallet,
            bps: FEE_BPS,
            on_input: true,
            priced: None,
        })
    }
}

/// **The build's sentences**: its own module's label, and the sentence of
/// a request that does not read; everything else the repository's
/// English.
#[derive(Debug, Clone, Copy, Default)]
pub struct Plain;

/// The label the dialect writes for venue number 13.
pub const LABEL: &str = "Lucky Thirteen";
/// What it writes before the detail of a request that does not read
/// ([`Code::BadRequest`]), where the repository writes the detail alone.
pub const UNREAD: &str = "unreadable request: ";

impl Dialect for Plain {
    fn venue_label(&self, info: &Info) -> &'static str {
        if info.program == thirteen::PROGRAM {
            LABEL
        } else {
            info.label
        }
    }

    fn sentence(&self, code: Code, detail: &str) -> String {
        match code {
            Code::BadRequest => format!("{UNREAD}{detail}"),
            _ => English.sentence(code, detail),
        }
    }
}

/// **The build's journal**: it takes every record, and counts them.
pub struct Kept(pub Arc<AtomicU64>);

impl Journal for Kept {
    fn keep(&self, _: &Record) -> Result<(), Behind> {
        self.0.fetch_add(1, Ordering::Relaxed);
        Ok(())
    }
}
