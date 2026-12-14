//! **Balances**: a token account's amount after a transaction, as the
//! feed's transactions carry it, put into the rows that are wanted.
//!
//! A vault's sources, in order: the account's bytes; a balance, which
//! replaces bytes 64 to 72 at the transaction's slot, ordered by its place
//! in the block, and never bytes of the same or a higher slot; for a vault
//! wanted and not read yet, an image of 165 bytes (mint, wallet, amount,
//! initialized), made only when the balance moved, and marked partial
//! until the account's own bytes come. A balance applies to wanted rows
//! only, so that a wallet's token account is never admitted; one for an
//! account not wanted yet waits ([`crate::ring`]).

use std::sync::Arc;

use dad_source::{BalanceWrite, WriteOrder};

use crate::admit::Fill;
use crate::api::{Origin, Put, RowId, Tally, Writer};
use crate::owners::OVERFLOW;
use crate::row::{Flags, State};

/// The length of a token account, which a balance's image is.
pub(crate) const TOKEN_ACCOUNT_LEN: usize = 165;
/// Where a token account's amount is.
const AMOUNT: std::ops::Range<usize> = 64..72;
/// Where a token account's state is: 1, initialized.
const STATE_AT: usize = 108;

/// **The image of a token account a balance gives**: its mint, wallet
/// and amount, initialized; one allocation.
fn image(b: &BalanceWrite) -> Arc<[u8]> {
    let mut data: Arc<[u8]> = Arc::from(&[0u8; TOKEN_ACCOUNT_LEN][..]);
    if let Some(bytes) = Arc::get_mut(&mut data) {
        bytes[..32].copy_from_slice(b.mint.as_ref());
        bytes[32..64].copy_from_slice(b.wallet.as_ref());
        bytes[AMOUNT].copy_from_slice(&b.amount.to_le_bytes());
        bytes[STATE_AT] = 1;
    }
    data
}

/// **`data` with `amount` at a token account's amount**: one allocation.
fn patched(data: &[u8], amount: u64) -> Arc<[u8]> {
    let mut new: Arc<[u8]> = Arc::from(data);
    if let Some(bytes) = Arc::get_mut(&mut new) {
        bytes[AMOUNT].copy_from_slice(&amount.to_le_bytes());
    }
    new
}

impl<'s> Writer<'s> {
    /// See [`Writer::put_balance`].
    pub(crate) fn balance(&mut self, b: &BalanceWrite) -> Put {
        let store = self.store;
        let (s, tag) = store.locate(&b.account);
        let mut shard = store.shards[s as usize].write();
        let found = shard.find(tag, &b.account).filter(|found| {
            shard
                .row(found.place)
                .is_some_and(|row| row.flags.has(Flags::WANTED))
        });
        let Some(found) = found else {
            drop(shard);
            self.wait(b);
            return Put::Unwanted;
        };
        let slot = self.stamp(b.slot);
        let owner = self.numbers.number(&store.owners, &b.token_program);
        let at = RowId::new(s, found.place).unwrap_or(RowId::NONE);
        let Some(row) = shard.row_mut(found.place) else {
            return Put::Unwanted;
        };
        let (put, old) = match row.state() {
            State::Awaiting | State::Absent => {
                if row.state() == State::Absent
                    && slot <= row.slot
                    && !store.left_over(row.slot, slot)
                {
                    Tally::add(&store.tally.older);
                    return Put::Older(at);
                }
                if b.before == Some(b.amount) {
                    return Put::Unwanted;
                }
                let put = if row.state() == State::Awaiting {
                    Put::New(at)
                } else {
                    Put::Replaced(at)
                };
                let fill = Fill {
                    state: State::Present,
                    data: Some(image(b)),
                    lamports: 0,
                    owner,
                    slot,
                    order: WriteOrder::UNKNOWN,
                    origin: Origin::Balance,
                };
                let old = self.fill(at, row, fill);
                row.flags.set(Flags::PARTIAL, true);
                (put, old)
            }
            State::Present => {
                let Some(data) = row.data.clone().filter(|d| d.len() >= AMOUNT.end) else {
                    return Put::Unwanted;
                };
                let older = !store.left_over(row.slot, slot)
                    && if row.flags.has(Flags::PLACED) {
                        (row.slot, row.order) >= (slot, u64::from(b.tx_index))
                    } else {
                        row.slot >= slot
                    };
                if older {
                    Tally::add(&store.tally.older);
                    return Put::Older(at);
                }
                let partial = row.flags.has(Flags::PARTIAL);
                let fill = Fill {
                    state: State::Present,
                    data: Some(patched(&data, b.amount)),
                    lamports: row.lamports,
                    owner: row.owner,
                    slot,
                    order: WriteOrder::UNKNOWN,
                    origin: Origin::Balance,
                };
                let old = self.fill(at, row, fill);
                row.flags.set(Flags::PARTIAL, partial);
                (Put::Replaced(at), old)
            }
            State::Free => return Put::Unwanted,
        };
        row.flags.set(Flags::PLACED, true);
        row.order = u64::from(b.tx_index);
        let watched = row.flags.has(Flags::PINNED).then(|| row.data.clone());
        if row.owner == OVERFLOW && !shard.overflow.contains_key(&found.place) {
            shard.overflow.insert(found.place, b.token_program);
        }
        drop(shard);
        drop(old);
        if let Some(data) = watched {
            store.watched.written(&b.account, data.as_deref());
        }
        put
    }
}

#[cfg(test)]
mod tests {
    use dad_source::{AccountWrite, BalanceWrite};
    use dad_venue::Address;

    use crate::api::kit::{key, store, write, OWNER};
    use crate::{Class, Got, Origin, Put, UnitId};

    use super::*;

    const MINT: Address = Address::new_from_array([0xA1; 32]);
    const WALLET: Address = Address::new_from_array([0xB2; 32]);

    fn balance(account: Address, slot: u64, amount: u64, before: Option<u64>) -> BalanceWrite {
        BalanceWrite {
            account,
            mint: MINT,
            wallet: WALLET,
            token_program: OWNER,
            amount,
            before,
            slot,
            tx_index: 3,
        }
    }

    fn amount(got: &Got) -> Option<u64> {
        match got {
            Got::Present(account, ..) => Some(u64::from_le_bytes(
                account.data.get(AMOUNT)?.try_into().ok()?,
            )),
            _ => None,
        }
    }

    /// **A write of the feed and a balance of one slot go by their
    /// transactions' places**, where the write's transaction was told
    /// ([`crate::Writer::place`]): a balance of a later transaction
    /// replaces a write placed before it, and a write placed before a
    /// balance does not replace it; at its own place the write replaces.
    /// A write whose transaction was not told ties, as before.
    ///
    /// Red (a write of the slot unplaced): the later balance is refused as
    /// older, and the earlier write replaces the later balance.
    #[test]
    fn a_write_and_a_balance_of_one_slot_go_by_their_places() {
        let (store, _) = store();
        let mut w = store.writer().unwrap();
        let vault = key(1);
        w.want(vault, UnitId(1), Class::Own);
        let bytes = |amount: u64| {
            let mut data = vec![9u8; TOKEN_ACCOUNT_LEN];
            data[AMOUNT].copy_from_slice(&amount.to_le_bytes());
            data
        };
        let fed = |cause: u8, amount: u64| AccountWrite {
            cause: Some([cause; 8]),
            ..write(vault, 20, &bytes(amount))
        };
        let at = |index: u32, amount: u64| BalanceWrite {
            tx_index: index,
            ..balance(vault, 20, amount, Some(amount + 1))
        };
        w.put(write(vault, 19, &bytes(100)), None, Origin::Read);
        // Transaction 0xE at 139, its balance then its write.
        w.place([0xE; 8], 20, 139);
        w.put_balance(&at(139, 110));
        assert!(matches!(
            w.put(fed(0xE, 110), None, Origin::Feed),
            Put::Replaced(_)
        ));
        // Transaction 0xD at 250: its balance comes before its write.
        w.place([0xD; 8], 20, 250);
        assert!(matches!(w.put_balance(&at(250, 120)), Put::Replaced(_)));
        assert_eq!(amount(&store.get(&vault)), Some(120));
        // Transaction 0xC at 100, its write late: older than 250.
        w.place([0xC; 8], 20, 100);
        assert!(matches!(
            w.put(fed(0xC, 105), None, Origin::Feed),
            Put::Older(_)
        ));
        assert_eq!(amount(&store.get(&vault)), Some(120));
        // 0xD's own write, at its place.
        assert!(matches!(
            w.put(fed(0xD, 120), None, Origin::Feed),
            Put::Replaced(_)
        ));
        // A write of a transaction not told: the last to arrive, as before.
        assert!(matches!(
            w.put(fed(0xA, 90), None, Origin::Feed),
            Put::Replaced(_)
        ));
        assert_eq!(amount(&store.get(&vault)), Some(90));
    }

    /// **A vault's image is partial until the chain's bytes replace it,
    /// and none is made for a balance that did not move.** A wanted vault
    /// not read yet: a balance equal to the one before makes nothing; one
    /// that moved makes an image of 165 bytes, marked partial; a read of
    /// its own slot replaces it with the account's bytes, whole; a balance
    /// then moves only the amount, and the row stays whole. Another vault's
    /// image is replaced by the feed's write.
    #[test]
    fn an_image_is_partial_until_the_chains_bytes_replace_it() {
        let (store, _) = store();
        let mut w = store.writer().unwrap();
        let vault = key(1);
        w.want(vault, UnitId(1), Class::Own);
        assert_eq!(
            w.put_balance(&balance(vault, 20, 7, Some(7))),
            Put::Unwanted
        );
        assert_eq!(
            (store.get(&vault), store.partial(&vault)),
            (Got::NotHeld, false)
        );
        assert!(matches!(
            w.put_balance(&balance(vault, 20, 7, Some(9))),
            Put::New(_)
        ));
        let image = store.get(&vault);
        let Got::Present(account, 20, _) = &image else {
            panic!("{image:?}");
        };
        assert_eq!(account.data.len(), TOKEN_ACCOUNT_LEN);
        assert_eq!(
            (&account.data[..32], &account.data[32..64]),
            (MINT.as_ref(), WALLET.as_ref())
        );
        assert_eq!(
            (amount(&image), account.data[STATE_AT], account.lamports),
            (Some(7), 1, 0)
        );
        assert!(store.partial(&vault));
        let mut chain = vec![9u8; TOKEN_ACCOUNT_LEN];
        chain[AMOUNT].copy_from_slice(&7u64.to_le_bytes());
        assert!(matches!(
            w.put(write(vault, 20, &chain), None, Origin::Read),
            Put::Replaced(_)
        ));
        let Got::Present(account, 20, _) = store.get(&vault) else {
            panic!("the account");
        };
        assert_eq!((&account.data[..], account.lamports), (&chain[..], 1));
        assert!(!store.partial(&vault));
        w.put_balance(&balance(vault, 21, 5, Some(7)));
        let held = store.get(&vault);
        assert_eq!((amount(&held), store.partial(&vault)), (Some(5), false));
        let Got::Present(account, 21, _) = held else {
            panic!("the account, its amount moved");
        };
        assert_eq!(account.data[0], 9, "the rest of the bytes are the chain's");
        // A balance of an account the store never read: an image, then
        // the feed's write.
        let other = key(2);
        w.want(other, UnitId(2), Class::Own);
        w.put_balance(&balance(other, 30, 1, None));
        assert!(store.partial(&other));
        w.put(write(other, 31, &chain), None, Origin::Feed);
        assert!(!store.partial(&other));
        assert_eq!(amount(&store.get(&other)), Some(7));
    }
}
