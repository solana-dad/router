//! **Supplies a transaction moved**: a mint's supply after a transaction
//! of the feed, put as the mint's write at the transaction's slot.
//!
//! A full profile follows the accounts the venues' programs own and the
//! transactions that name those programs, never a mint: a token program
//! owns it, and no feed streams every mint. A mint is read once, where a
//! pool first reads it, and was then held as it was, whatever burnt it
//! since: a coin that a venue buys back and burns (an AMM's buy and
//! burn) went on with the supply of its first read, and where
//! a market cap picks a pool's fees, the pool was priced on the wrong row
//! of them. The self-check, judging the pool's fills on that state, found
//! its quotes over the program's and held the whole venue out of routes.
//!
//! A transaction the feed streams says what it did to a supply: the four
//! calls of a token program that move one ([`supply_moved`]), top level
//! or inner, each with its amount. Where the store holds the mint below
//! the transaction's slot, the mint is written at that slot with its
//! supply moved by those amounts and every other byte as held, the
//! transaction its cause, as the feed's own write of it would have been;
//! a second transaction of the slot moves what the first put. A mint held
//! at a higher slot was read past the transaction and holds what it did;
//! one held at the slot by another write than this loop's (the feed's own,
//! where a profile follows the mint) is left as it is.

use std::collections::HashMap;

use dad_source::{AccountWrite, TxSeen, WriteOrder};
use dad_store::{Address, Got, Store};
use dad_token::mint::{supply, supply_moved, with_supply};

/// **The atoms each mint's supply moved by in `tx`**, the calls of the
/// token programs summed, in the order the mints were first met; none for
/// a transaction that failed.
pub(crate) fn moved(tx: &TxSeen) -> Vec<(Address, i128)> {
    let mut moved: Vec<(Address, i128)> = Vec::new();
    if !tx.ok {
        return moved;
    }
    for ix in &tx.instructions {
        let Some(program) = tx.keys.get(usize::from(ix.program)) else {
            continue;
        };
        let Some((at, by)) = supply_moved(program, &ix.data) else {
            continue;
        };
        let Some(mint) = ix
            .accounts
            .get(at)
            .and_then(|k| tx.keys.get(usize::from(*k)))
        else {
            continue;
        };
        match moved.iter_mut().find(|(m, _)| m == mint) {
            Some((_, sum)) => *sum += by,
            None => moved.push((*mint, by)),
        }
    }
    moved.retain(|(_, by)| *by != 0);
    moved
}

/// **The supplies this loop wrote in the latest slot it wrote one**: what
/// tells its own write of a mint from another of the same slot.
#[derive(Debug, Default)]
pub(crate) struct Supplied {
    slot: u64,
    mints: HashMap<Address, u64>,
}

impl Supplied {
    /// **The writes of the mints `tx` moved** that the store holds, each
    /// with its supply moved and its other bytes as held: see the
    /// [module](self).
    pub(crate) fn writes(&mut self, tx: &TxSeen, store: &Store) -> Vec<AccountWrite> {
        let moved = moved(tx);
        if moved.is_empty() {
            return Vec::new();
        }
        if tx.slot > self.slot {
            self.slot = tx.slot;
            self.mints.clear();
        }
        let mut cause = [0u8; 8];
        cause.copy_from_slice(&tx.signature[..8]);
        let mut writes = Vec::new();
        for (mint, by) in moved {
            let Got::Present(account, slot, _) = store.get(&mint) else {
                continue;
            };
            let Ok(held) = supply(&account.data) else {
                continue;
            };
            let ours = tx.slot == self.slot && self.mints.get(&mint) == Some(&held);
            if slot > tx.slot || (slot == tx.slot && !ours) {
                continue;
            }
            let Some(now) = u64::try_from(i128::from(held) + by).ok() else {
                continue;
            };
            let Some(data) = with_supply(&account.data, now) else {
                continue;
            };
            if tx.slot == self.slot {
                self.mints.insert(mint, now);
            }
            writes.push(AccountWrite {
                key: mint,
                owner: account.owner,
                lamports: account.lamports,
                data: data.into(),
                slot: tx.slot,
                order: WriteOrder::UNKNOWN,
                cause: Some(cause),
            });
        }
        writes
    }
}
