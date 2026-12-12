//! **What a pool's status lets through to its module**, and what a search
//! with no clock answers.
//!
//! A pool the market holds is priced only where it trades on what is held
//! ([`Status::Trades`]) or up to what is held ([`Status::Narrowed`]). Every
//! other status is why it did not price, with its own word, and costs no
//! work:
//!
//! - **behind the gate** ([`Status::Gated`]): written before the last gap
//!   in what the market follows and not read since. It is
//!   [`Unpriced::Gated`], `reread_gate`, whatever slot its state is of:
//!   the slot says how old the state is, the gate whether it can be
//!   trusted;
//! - **stopped** by its own account: `inactive`, with the module's reason;
//! - **missing an account**: `not_held`, with the account, which a caller
//!   reads;
//! - **refused for an account not on chain** by its module: `absent`,
//!   with the account, a refusal of the pool that no read lifts and that
//!   asks for nothing;
//! - **refused** by its module: the module's refusal.
//!
//! **No clock** is not a pool behind the gate: no quote is priced without
//! the chain's clock, and a search with none answers that the clock's own
//! account is being read ([`NoAnswer::Fetching`] with the clock's
//! address), never `reread_gate`.

use dad_token::address::CLOCK_SYSVAR;
use dad_venue::Refusal;

use super::{Fetching, NoAnswer, Unpriced};
use crate::market::Status;

/// **Whether a pool of this status is priced**: `Ok` where it trades on
/// what is held, or up to what is held; else why it is not.
pub(super) fn admits(status: &Status) -> Result<(), Unpriced> {
    match status {
        Status::Trades | Status::Narrowed => Ok(()),
        Status::Gated => Err(Unpriced::Gated),
        Status::Stopped(why) => Err(Unpriced::Refused(Refusal::Inactive(why))),
        Status::Missing(key) => Err(Unpriced::Refused(Refusal::NotHeld(*key))),
        Status::Absent(key) => Err(Unpriced::Refused(Refusal::Absent(*key))),
        Status::Refused(refusal) => Err(Unpriced::Refused(refusal.clone())),
    }
}

/// **The answer of a search with no clock**: the clock's account is read.
pub(super) fn no_clock() -> NoAnswer {
    let mut accounts = super::Fixed::new();
    let _ = accounts.push(CLOCK_SYSVAR);
    NoAnswer::Fetching(Fetching {
        accounts,
        discovering: false,
    })
}
