//! **The rent a built transaction leaves the payer short of**, and
//! whether that number is exact.
//!
//! - **Deposited**: the rent of every token account the transaction
//!   creates, at its mint's account length ([`dad_tx::cost::rent`]), and
//!   each leg's own ([`dad_venue::Leg::payer_rent`]): an account its
//!   venue creates or extends, which the payer pays.
//! - **Refunded**: what the transaction's own closes give back, of
//!   accounts it created.
//! - **Exact** only where every creation's state was read in this request
//!   (the account absent, or lamports there and no account) and every
//!   mint's account length is known. An account not known is created
//!   idempotently and counted as created: the number is then the most the
//!   transaction deposits. A Token-2022 mint whose account length is not
//!   known is counted at the least such an account is. A leg's own rent
//!   is its module's number: exact where its module holds what decides
//!   it, the most it can be where it does not.

use dad_tx::cost::{self, RentCost};
use dad_venue::{Held, Instruction};

use crate::route::every;
use crate::PlannedStep;

/// **The rent of `instructions`**, the legs' own `payer_rent` with it;
/// `known`: every creation's state was read in this request.
pub(crate) fn rent(
    routes: &[&[PlannedStep<'_>]],
    instructions: &[Instruction],
    lamports_per_byte: u64,
    payer_rent: u64,
    known: bool,
) -> RentCost {
    let mut rent = cost::rent(
        |mint| {
            every(routes).find_map(|planned| match planned.accounts.get(mint) {
                Held::Present(account) => Some(account.data.to_vec()),
                Held::Absent | Held::NotHeld => None,
            })
        },
        instructions,
        lamports_per_byte,
    );
    rent.deposited = rent.deposited.saturating_add(payer_rent);
    rent.exact &= known;
    rent
}
