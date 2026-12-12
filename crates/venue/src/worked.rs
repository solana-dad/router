//! **What a pool worked out of its accounts**, with the number they
//! answered ([`Accounts::moment`]): used at a query whose accounts answer
//! that number, and at no other.

use std::num::NonZeroU64;

use crate::account::Accounts;

/// **A value worked out of accounts, and the moment they were of.** None
/// at first, and none on accounts that say no moment.
///
/// The value holds what a read of the accounts answers, the refusals
/// included: where it is used ([`Worked::at`]) nothing is read, and
/// everything it was not worked out on is read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Worked<T> {
    kept: Option<(NonZeroU64, T)>,
    /// Whether a supply of the pair's mints is of what it was worked out
    /// of.
    supply: bool,
}

impl<T> Worked<T> {
    /// Nothing worked out: every query reads.
    pub const NONE: Worked<T> = Worked {
        kept: None,
        supply: false,
    };

    /// What `work` makes of `accounts`, kept with their moment. Where they
    /// say none, `work` is not run and nothing is kept.
    pub fn out(accounts: &dyn Accounts, work: impl FnOnce(&dyn Accounts) -> T) -> Worked<T> {
        Worked {
            kept: NonZeroU64::new(accounts.moment()).map(|moment| (moment, work(accounts))),
            supply: false,
        }
    }

    /// The same, where `work` reads the supply of a mint of the pair: kept
    /// while that does not move either ([`Accounts::supply_moment`]).
    pub fn out_with_supply(
        accounts: &dyn Accounts,
        work: impl FnOnce(&dyn Accounts) -> T,
    ) -> Worked<T> {
        Worked {
            kept: NonZeroU64::new(accounts.supply_moment()).map(|moment| (moment, work(accounts))),
            supply: true,
        }
    }

    /// The value, where `accounts` are the ones it was worked out of.
    #[inline]
    pub fn at(&self, accounts: &dyn Accounts) -> Option<&T> {
        match &self.kept {
            Some((moment, value)) => {
                let now = if self.supply {
                    accounts.supply_moment()
                } else {
                    accounts.moment()
                };
                (now == moment.get()).then_some(value)
            }
            None => None,
        }
    }

    /// The value, whatever the accounts: what a pool counts of it, or
    /// carries over to its next state where it knows it still holds.
    pub fn value(&self) -> Option<&T> {
        self.kept.as_ref().map(|(_, value)| value)
    }

    /// `accounts` as one quote reads them: the value where it is theirs,
    /// asked once.
    #[inline]
    pub fn read<'a>(&'a self, accounts: &'a dyn Accounts) -> Reading<'a, T> {
        Reading {
            accounts,
            worked: self.at(accounts),
        }
    }
}

impl<T> Default for Worked<T> {
    fn default() -> Worked<T> {
        Worked::NONE
    }
}

/// **The accounts of one query, and what the pool worked out of them**,
/// where it did: what a pool's reads of its accounts take, so that each
/// answers from the one or from the other.
pub struct Reading<'a, T> {
    pub accounts: &'a dyn Accounts,
    pub worked: Option<&'a T>,
}

impl<T> Clone for Reading<'_, T> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<T> Copy for Reading<'_, T> {}

#[cfg(test)]
mod tests {
    use super::*;

    use std::cell::Cell;

    use solana_address::Address;

    use crate::account::Held;

    /// Accounts of a moment that can be set, of one supply.
    struct At(Cell<u64>);

    /// The same, a supply moved since.
    struct Supplied<'a>(&'a At);

    impl Accounts for Supplied<'_> {
        fn get(&self, _: &Address) -> Held {
            Held::NotHeld
        }
        fn moment(&self) -> u64 {
            self.0.moment()
        }
    }

    impl Accounts for At {
        fn get(&self, _: &Address) -> Held {
            Held::NotHeld
        }
        fn moment(&self) -> u64 {
            self.0.get()
        }
        fn supply_moment(&self) -> u64 {
            self.0.get()
        }
    }

    /// A value is used on its moment alone: not on another, not on
    /// accounts that say none, and never kept of those.
    #[test]
    fn a_value_is_used_at_its_own_moment_alone() {
        let at = At(Cell::new(7));
        let worked = Worked::out(&at, |_| 41);
        assert_eq!(worked.at(&at), Some(&41));
        assert_eq!(worked.read(&at).worked, Some(&41));
        for other in [8, 0, 6, u64::MAX] {
            at.0.set(other);
            assert_eq!(worked.at(&at), None, "{other}");
            assert_eq!(worked.read(&at).worked, None, "{other}");
        }
        assert_eq!(worked.at(&()), None);
        assert_eq!(worked.value(), Some(&41));
        at.0.set(0);
        let none = Worked::out(&at, |_| -> i32 { panic!("worked out of no moment") });
        assert_eq!(none, Worked::NONE);
        assert_eq!(none.at(&at), None);
        at.0.set(7);
        assert_eq!(Worked::<i32>::default().at(&at), None);
    }

    /// One worked out of a supply is used while no supply moved.
    #[test]
    fn a_value_of_a_supply_is_used_while_none_moved() {
        let at = At(Cell::new(7));
        let plain = Worked::out(&at, |_| 1);
        let supplied = Worked::out_with_supply(&at, |_| 2);
        assert_eq!((plain.at(&at), supplied.at(&at)), (Some(&1), Some(&2)));
        let moved = Supplied(&at);
        assert_eq!((plain.at(&moved), supplied.at(&moved)), (Some(&1), None));
        assert_eq!(Worked::out_with_supply(&moved, |_| 3), {
            let mut none = Worked::NONE;
            none.supply = true;
            none
        });
        at.0.set(8);
        assert_eq!(supplied.at(&at), None);
    }
}
