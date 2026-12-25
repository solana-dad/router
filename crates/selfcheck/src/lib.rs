//! Checks what the chain trades against what the router can route and quote.
//! No I/O: everything it reads or notes goes through one trait, [`Sight`].
//!
//! A router can be "ready" (every bound respected, every feed live) while all
//! new pools of one venue answer "no route". This crate catches that, from any
//! feed that streams transactions and with no database. It also checks the
//! router's quotes against real fills.
//!
//! - [`sample`]: the swaps a transaction shows, sampled by signature (one
//!   transaction in `selfcheck.sample`) and queued to the check's own thread;
//! - [`routable`]: whether the router opens and prices a traded pool the way a
//!   request would find it ([`look`]); an unseen pool is read in one call;
//! - [`alarm`]: outcomes counted per venue, and the alarms;
//! - [`accuracy`]: a fill, and the module's quote on the state before it,
//!   compared to the atom;
//! - [`bars`] and [`verdict`]: the bars a venue's quotes are judged on, and a
//!   one-word verdict per venue (`nodata`, `green`, `probation`, `red`);
//! - [`ledger`]: the router's own builds joined to the transactions that land
//!   with them.
//!
//! # Alarms
//!
//! - `unroutable:<venue>`: the router cannot route more than one in a hundred
//!   of the venue's last thousand sampled trades, those of a pool stopped
//!   apart;
//! - a venue whose pools move while the check sees none of its trades.
//!
//! # Limits
//!
//! - It sees only sampled trades. Fills come from the module's decoder, a
//!   provider's decoded trades, the balances of a one-instruction swap
//!   between two tokens, or what the swap's own call moved.

#![forbid(unsafe_code)]
#![doc(test(attr(forbid(unsafe_code))))]

pub mod accuracy;
pub mod alarm;
pub mod bars;
pub mod ledger;
pub mod routable;
pub mod sample;
pub mod verdict;

pub use accuracy::{
    call_seen, instructions_sysvar, judge, judge_called, Abstain, CallSeen, Fill, Judged, Named,
    Provided, SideByte, Source, SwapCalls,
};
pub use alarm::Venues;
pub use bars::{Axis, Bars, Breach, BARS_SINCE};
pub use ledger::{Authored, BuildId, Ledger, LedgerStats, LegRecord};
pub use routable::{look, Looked, Outcome, Sight};
pub use sample::{sampled, trades, Intake, Queue, QueueStats, Trade};
pub use verdict::{Measured, Stats, Verdict, Verdicts, Wire};

#[cfg(test)]
mod defect {
    #[test]
    fn defect() {
        let unused   =  1;
        panic!("a defect");
    }
}
