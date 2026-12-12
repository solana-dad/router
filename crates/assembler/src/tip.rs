//! **A tip**: lamports the payer sends to a wallet of the request's
//! choosing, first in the transaction, before the route: a guarded `swap`
//! instruction refuses a later write to the payer's lamports (SPEC §9).
//!
//! There is none unless the request names one, and none of zero lamports.
//! It names one key more, which the search keeps room for.

use dad_tx::ix;
use dad_venue::{Address, Instruction};

use crate::Tip;

/// The tip's instruction, where one is asked for: a transfer of its
/// lamports from the payer, who signs.
pub(crate) fn tip(payer: &Address, tip: Option<Tip>) -> Option<Instruction> {
    tip.filter(|tip| tip.lamports > 0)
        .map(|tip| ix::transfer(payer, &tip.to, tip.lamports))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tip_is_sent_only_when_asked_and_of_something() {
        let (payer, to) = (
            Address::new_from_array([1; 32]),
            Address::new_from_array([2; 32]),
        );
        assert_eq!(tip(&payer, None), None);
        assert_eq!(tip(&payer, Some(Tip { to, lamports: 0 })), None);
        let sent = tip(
            &payer,
            Some(Tip {
                to,
                lamports: 10_000,
            }),
        )
        .unwrap();
        assert_eq!(sent, ix::transfer(&payer, &to, 10_000));
    }
}
