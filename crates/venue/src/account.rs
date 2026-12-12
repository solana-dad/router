//! **What a caller holds of the chain**, and the only way a module reads it.
//!
//! A module does no I/O. Whatever it needs of the chain it asks of an
//! [`Accounts`] by address, and the answer says one of three things: the
//! account as it was last written, the proof that the chain does not have
//! it, or that the caller does not hold it. The third is never a guess: a
//! module that reads an account nobody holds answers [`Refusal::NotHeld`]
//! with its address, and the caller knows which account to fetch or
//! subscribe to.

use std::collections::HashMap;
use std::hash::BuildHasher;
use std::sync::Arc;

use solana_address::Address;

use crate::quote::Refusal;

/// An account as the chain holds it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Account {
    pub data: Arc<[u8]>,
    /// The program that owns it. A module checks it before it trusts the
    /// bytes: a pool belongs to its venue's program, a mint to a token
    /// program. Bytes that read as a pool under another owner are not one.
    pub owner: Address,
    pub lamports: u64,
}

/// What the caller holds of an account.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Held {
    /// The account, as last written.
    Present(Account),
    /// Proven not on chain (closed, or never created).
    Absent,
    /// Not held here: neither the account nor its absence is known.
    NotHeld,
}

/// The accounts a module reads, by address.
pub trait Accounts {
    fn get(&self, key: &Address) -> Held;

    /// **The accounts as a whole, named by a number.** Two sources that
    /// answer the same number, zero aside, hold the same accounts for one
    /// pool: each answers every [`get`](Accounts::get) of the pool's own
    /// key, and of the keys the pool reads
    /// ([`Pool::reads`](crate::Pool::reads)), as the other does, but for
    /// two things. The supply of a mint of the pool's pair: it moves with
    /// every mint and burn, and few quotes depend on it
    /// ([`supply_moment`](Accounts::supply_moment)). And the lamports of an
    /// account other than the pool's own: anyone may send an account
    /// lamports, and no quote depends on them. Zero, the default, says
    /// nothing.
    ///
    /// The number is of the instant it is asked: a source whose accounts
    /// move answers another number, or zero, from the moment one of them
    /// does, and a caller that was answered a number may take what the
    /// accounts were at that instant for the rest of one quote, as it may
    /// take an account it got before another.
    ///
    /// What a module may do with it is keep what it worked out of the
    /// accounts, with the number they answered, and use it at a query
    /// whose accounts answer that number ([`Worked`](crate::Worked)). Any
    /// other accounts are read.
    fn moment(&self) -> u64 {
        0
    }

    /// **The same number, while the supplies of the pair's mints are the
    /// same too**; zero otherwise, and by default. What a pool whose quotes
    /// read a supply keeps what it worked out by
    /// ([`Worked::out_with_supply`](crate::Worked::out_with_supply)).
    fn supply_moment(&self) -> u64 {
        0
    }

    /// The account at `key`, or the refusal its absence is.
    fn account(&self, key: &Address) -> Result<Account, Refusal> {
        match self.get(key) {
            Held::Present(a) => Ok(a),
            Held::Absent => Err(Refusal::Absent(*key)),
            Held::NotHeld => Err(Refusal::NotHeld(*key)),
        }
    }

    /// The bytes of `key`.
    fn data(&self, key: &Address) -> Result<Arc<[u8]>, Refusal> {
        self.account(key).map(|a| a.data)
    }

    /// The account at `key` if `owner` owns it. Another owner is
    /// [`Refusal::Degenerate`]: the bytes are not what the module would read
    /// them as.
    fn owned(&self, key: &Address, owner: &Address) -> Result<Account, Refusal> {
        let a = self.account(key)?;
        if a.owner == *owner {
            Ok(a)
        } else {
            Err(Refusal::Degenerate(
                "the account is not owned by the expected program",
            ))
        }
    }
}

/// A map holds what it has; everything else is not held.
impl<S: BuildHasher> Accounts for HashMap<Address, Account, S> {
    fn get(&self, key: &Address) -> Held {
        self.get(key)
            .map_or(Held::NotHeld, |a| Held::Present(a.clone()))
    }
}

/// The source that holds nothing.
impl Accounts for () {
    fn get(&self, _: &Address) -> Held {
        Held::NotHeld
    }
}

/// The chain's clock as a program reads it (the `Clock` sysvar). A module
/// never reads a clock of its own: fee schedules, opening times and the
/// Token-2022 transfer fee's epoch are functions of this one.
///
/// There is no default: a clock is read from the chain, and a made-up one
/// (epoch 0) would price a transfer fee on a schedule that ended long ago.
/// A caller that does not hold the chain's clock yet has no quote.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Clock {
    pub slot: u64,
    pub unix_timestamp: i64,
    pub epoch: u64,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(n: u8) -> Address {
        Address::new_from_array([n; 32])
    }

    fn account(owner: u8, data: &[u8]) -> Account {
        Account {
            data: Arc::from(data),
            owner: key(owner),
            lamports: 7,
        }
    }

    /// A source that knows one account is gone, which a map cannot say.
    struct Chain {
        held: HashMap<Address, Account>,
        closed: Address,
    }

    impl Accounts for Chain {
        fn get(&self, k: &Address) -> Held {
            if *k == self.closed {
                Held::Absent
            } else {
                Accounts::get(&self.held, k)
            }
        }
    }

    fn chain() -> Chain {
        Chain {
            held: [(key(1), account(9, &[1, 2, 3]))].into(),
            closed: key(2),
        }
    }

    #[test]
    fn the_three_answers_stay_three() {
        let c = chain();
        assert_eq!(c.get(&key(1)), Held::Present(account(9, &[1, 2, 3])));
        assert_eq!(c.get(&key(2)), Held::Absent);
        assert_eq!(c.get(&key(3)), Held::NotHeld);
    }

    #[test]
    fn a_missing_account_is_refused_with_its_address_and_its_reason() {
        let c = chain();
        assert_eq!(c.account(&key(1)), Ok(account(9, &[1, 2, 3])));
        assert_eq!(c.account(&key(2)), Err(Refusal::Absent(key(2))));
        assert_eq!(c.account(&key(3)), Err(Refusal::NotHeld(key(3))));
        assert_eq!(c.data(&key(1)).as_deref(), Ok(&[1u8, 2, 3][..]));
        assert_eq!(c.data(&key(3)), Err(Refusal::NotHeld(key(3))));
    }

    #[test]
    fn bytes_under_another_owner_are_not_the_account() {
        let c = chain();
        assert_eq!(c.owned(&key(1), &key(9)), Ok(account(9, &[1, 2, 3])));
        assert!(matches!(
            c.owned(&key(1), &key(8)),
            Err(Refusal::Degenerate(_))
        ));
        // What is missing stays missing: the owner is not asked.
        assert_eq!(c.owned(&key(2), &key(9)), Err(Refusal::Absent(key(2))));
        assert_eq!(c.owned(&key(3), &key(9)), Err(Refusal::NotHeld(key(3))));
    }

    #[test]
    fn a_map_and_nothing_hold_what_they_have() {
        let a = account(9, &[4]);
        let map: HashMap<Address, Account> = [(key(1), a.clone())].into();
        // As a module is handed them: behind `&dyn Accounts`.
        let held: &dyn Accounts = &map;
        assert_eq!(held.get(&key(1)), Held::Present(a));
        assert_eq!(held.get(&key(2)), Held::NotHeld);
        let nothing: &dyn Accounts = &();
        assert_eq!(nothing.get(&key(1)), Held::NotHeld);
    }
}
