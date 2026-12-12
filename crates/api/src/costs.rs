//! **What a transaction costs beside the swap's input**, as a build's
//! `costs` writes it: every amount in lamports, as decimal text.
//!
//! - `baseFeeLamports`: 5,000 a signature the message asks for;
//! - `priorityFeeLamports`: the total the message declares, which is the
//!   price a unit times the compute limit it declares, not the compute it
//!   burns; `priorityFeeMicroLamportsPerCu` that price (0 for a total the
//!   client wrote), and `priorityFeeSource` where it comes from;
//! - `tipLamports`: the tip, where one was asked for;
//! - `rentLamports`: what the accounts the transaction creates hold, which
//!   must be in the wallet for it to land even where it comes back;
//!   `rentRefundedLamports`: what its own closes give back of that;
//!   `rentExact`: `false` where `rentLamports` is the least it can be;
//! - `totalLamports`: base, priority, tip and the rent kept, what stays
//!   out of the wallet once it landed.

use dad_assembler::Built;

use crate::priority::Source;
use crate::shapes::Costs;

/// **The costs of a built transaction**, the priority fee's price from
/// `source`.
pub fn of(built: &Built, source: Source) -> Costs {
    let total = built
        .base_fee
        .saturating_add(built.priority_lamports)
        .saturating_add(built.tip_lamports)
        .saturating_add(built.rent.retained());
    Costs {
        base_fee_lamports: built.base_fee.to_string(),
        priority_fee_lamports: built.priority_lamports.to_string(),
        priority_fee_source: source.label().to_string(),
        priority_fee_micro_lamports_per_cu: built.priority_micro_lamports.to_string(),
        tip_lamports: built.tip_lamports.to_string(),
        rent_lamports: built.rent.deposited.to_string(),
        rent_refunded_lamports: built.rent.refunded.to_string(),
        rent_exact: built.rent.exact,
        total_lamports: total.to_string(),
    }
}
