//! **The route of a trade**: the program the wallet called to make it.
//!
//! A swap runs inside one top-level instruction, and that instruction's
//! program is the one the wallet called: the venue itself (a direct call,
//! no route), or a program that called the venue for it (an aggregator, a
//! router, a bot's own program, a launchpad's helper). The route is that
//! program's address, read off the instruction that ran the leg; how it
//! is spelled is the reader's.

use solana_address::Address;

use crate::record::Leg;
use crate::tx::Tx;

/// **The program of the top-level instruction that ran `leg`**, where it
/// is not the leg's venue's own.
pub(crate) fn route(tx: &Tx<'_>, leg: &Leg) -> Option<Address> {
    let top = tx
        .calls
        .iter()
        .find(|c| c.outer == leg.at.outer && c.inner.is_none())?;
    let program = *tx.key(top.program)?;
    (program != leg.program).then_some(program)
}
