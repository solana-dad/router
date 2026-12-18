//! **What a state reads, and how it holds each account.**
//!
//! A state's list is [`Pool::reads`] at the widest walk for each of its
//! two mints, merged, after the pool's own account ([`keys`]). An account
//! of the list is read live ([`live_class`]) where many pools read it: a
//! mint of the pool's pair, an account a venue calls a config, a sysvar,
//! and one the pool's module says many pools share without its writes
//! moving the pool's price ([`Pool::shared`]: a vault a program keeps for
//! every pool of a mint). The rule reads the pair, the roles, the owner
//! and what the pool says, and names no venue. Every other account is
//! held by value.
//!
//! **What a pool's open reads beside its list** ([`Opening`]): a module
//! can read at `open` an account none of its quotes read (a config it
//! decodes once). Each such account the store holds, but a mint of the
//! pool's pair and a sysvar, is one the pool waits for as for its list:
//! a write of it opens the pool again, the pool wants it in its unit,
//! and its note names it, so that a pool read again from its note opens
//! in the same round.
//!
//! A pool whose account names its mints and whose module refuses to open
//! it for an account it does not hold yet is still in the graph: its
//! state is a stand-in ([`Unopened`]) that refuses every quote with that
//! account's address, so that a search that reaches it names what to
//! fetch.

use std::cell::RefCell;
use std::sync::{Arc, LazyLock};

use dad_store::{Got, Store};
use dad_venue::{
    Accounts, Address, Clock, Decline, Held, Info, Leg, LegReq, Pair, Pool, Query, Quoted, Refusal,
    Registry, Role, Side, Walk,
};

/// The owner of the sysvars: an account it owns is read live.
pub(crate) const SYSVAR_OWNER: Address =
    Address::from_str_const("Sysvar1111111111111111111111111111111111111");

/// How many arrays each way a pool keeps near its price; the others are
/// far ([`dad_store::Class::Far`]).
pub(crate) const NEAR: Walk = Walk(3);

/// **The accounts a state of `pool` holds**: its own first, then what its
/// quotes read at the widest walk for its base, then for its quote, each
/// once, in that order.
pub(crate) fn keys(pool: &dyn Pool, accounts: &dyn Accounts) -> Vec<Address> {
    let pair = pool.pair();
    let base = pool.reads(&pair.base.mint, Walk::WIDEST, accounts);
    let quote = pool.reads(&pair.quote.mint, Walk::WIDEST, accounts);
    let mut keys = Vec::with_capacity(1 + base.len() + quote.len());
    keys.push(pool.key());
    for key in base.into_iter().chain(quote) {
        if !keys.contains(&key) {
            keys.push(key);
        }
    }
    keys
}

/// The accounts its quotes read near its price, each way: the arrays
/// that are not far.
pub(crate) fn near(pool: &dyn Pool, accounts: &dyn Accounts) -> [Vec<Address>; 2] {
    let pair = pool.pair();
    [pair.base.mint, pair.quote.mint].map(|input| pool.reads(&input, NEAR, accounts))
}

/// **Whether a state of a pool of `mints` reads `key` live**: a mint of
/// its pair, held or not; an account a venue of `registry` calls a
/// config; an account the sysvars' owner owns; an account the pool says
/// is `shared` ([`Pool::shared`]). Each of the last three where it is
/// held: one not held is held by value until it is, so that its coming
/// opens the pool again.
pub(crate) fn live_class(
    registry: &Registry,
    mints: &[Address; 2],
    key: &Address,
    got: &Got,
    shared: bool,
) -> bool {
    if mints.contains(key) {
        return true;
    }
    match got {
        Got::Present(account, ..) => {
            shared
                || account.owner == SYSVAR_OWNER
                || registry
                    .roles(&account.owner, &account.data)
                    .any(|(_, role)| role == Role::Config)
        }
        Got::Absent(_) | Got::NotHeld => false,
    }
}

/// The empty list of what a pool's status rests on beside its list, one
/// for the process: most states have nothing beside their list, and a
/// republish then allocates no list of its own.
static NO_RESTS: LazyLock<Arc<[(Address, u64)]>> = LazyLock::new(|| Arc::from([]));

/// [`NO_RESTS`], shared.
pub(crate) fn no_rests() -> Arc<[(Address, u64)]> {
    Arc::clone(&NO_RESTS)
}

/// **What a pool's status rests on beside its list**, each with its slot
/// as `store` holds it now: what its open read (`opened`) but its mints,
/// which marks the pool, and the account its module refused it for
/// (`refused`), which it waits for; none of its own account and its
/// list's `keys`, which the gate reads as the list holds them. A state
/// kept with a new refusal leaves the account refused for out of `keys`:
/// its list read it as it was then, and its slot is the store's now.
/// A write of any of them marks the pool, so that the slots stay those
/// of the store; the gate reads them as it reads its list's.
pub(crate) fn rests(
    store: &Store,
    key: &Address,
    mints: &[Address; 2],
    keys: &[Address],
    opened: &[Address],
    refused: Option<Address>,
) -> Arc<[(Address, u64)]> {
    let mut rests: Vec<(Address, u64)> = Vec::new();
    let beside = opened.iter().filter(|k| !mints.contains(k));
    for k in beside
        .chain(&refused)
        .filter(|k| *k != key && !keys.contains(k))
    {
        let slot = match store.get(k) {
            Got::Present(_, slot, _) | Got::Absent(slot) => slot,
            Got::NotHeld => continue,
        };
        if !rests.iter().any(|(r, _)| r == k) {
            rests.push((*k, slot));
        }
    }
    if rests.is_empty() {
        return no_rests();
    }
    rests.into()
}

/// **The accounts a module reads to open a pool**, as the store holds
/// them: each one present, once, in the order read, but those the
/// sysvars' owner owns. See the [module](self).
pub(crate) struct Opening<'a> {
    store: &'a dyn Accounts,
    read: RefCell<Vec<Address>>,
}

impl<'a> Opening<'a> {
    /// Reads `store`, into `room`, emptied.
    pub(crate) fn new(store: &'a dyn Accounts, mut room: Vec<Address>) -> Opening<'a> {
        room.clear();
        Opening {
            store,
            read: RefCell::new(room),
        }
    }

    /// What it read.
    pub(crate) fn read(self) -> Vec<Address> {
        self.read.into_inner()
    }
}

impl Accounts for Opening<'_> {
    fn get(&self, key: &Address) -> Held {
        let held = self.store.get(key);
        if let Held::Present(account) = &held {
            let mut read = self.read.borrow_mut();
            if account.owner != SYSVAR_OWNER && !read.contains(key) {
                read.push(*key);
            }
        }
        held
    }

    fn moment(&self) -> u64 {
        self.store.moment()
    }

    fn supply_moment(&self) -> u64 {
        self.store.supply_moment()
    }
}

/// The account a refusal names as not held or not on chain.
pub(crate) fn wanting(refusal: &Refusal) -> Option<Address> {
    match refusal {
        Refusal::NotHeld(key) | Refusal::Absent(key) => Some(*key),
        _ => None,
    }
}

/// **A pool its module has not opened yet**, for an account it does not
/// hold: its pair as its account names it, and every quote, spot answer
/// and leg refused with that account. It is opened from its venue again
/// when the account comes ([`Pool::reopen`] says nothing).
pub(crate) struct Unopened {
    pub(crate) info: &'static Info,
    pub(crate) key: Address,
    pub(crate) pair: Pair,
    /// Why it is not opened: the account not held or not on chain.
    pub(crate) refusal: Refusal,
}

impl Unopened {
    /// The stand-in of the pool at `key` of `venue` whose account names
    /// `mints`, refused by `refusal`. The token programs of its sides are
    /// not known: no quote of it is priced, and no leg built.
    pub(crate) fn of(
        info: &'static Info,
        key: Address,
        mints: [Address; 2],
        refusal: Refusal,
    ) -> Arc<dyn Pool> {
        let side = |mint| Side {
            mint,
            token_program: Address::default(),
            native: false,
        };
        Arc::new(Unopened {
            info,
            key,
            pair: Pair {
                base: side(mints[0]),
                quote: side(mints[1]),
            },
            refusal,
        })
    }
}

impl Pool for Unopened {
    fn info(&self) -> &'static Info {
        self.info
    }

    fn key(&self) -> Address {
        self.key
    }

    fn pair(&self) -> Pair {
        self.pair
    }

    fn reads(&self, _input: &Address, _walk: Walk, _accounts: &dyn Accounts) -> Vec<Address> {
        wanting(&self.refusal).into_iter().collect()
    }

    fn quote(&self, _q: &Query<'_>) -> Result<Quoted, Refusal> {
        Err(self.refusal.clone())
    }

    fn at_spot(&self, _q: &Query<'_>) -> Result<u64, Refusal> {
        Err(self.refusal.clone())
    }

    fn leg(&self, _req: &LegReq, _accounts: &dyn Accounts, _clock: &Clock) -> Result<Leg, Decline> {
        Err(match self.refusal {
            Refusal::Absent(key) => Decline::Absent(key),
            Refusal::NotHeld(key) => Decline::NotHeld(key),
            _ => Decline::Layout("the pool is not opened"),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use dad_store::RowId;
    use dad_testkit::accounts::{account, address};
    use dad_testkit::{KIT_CURVE, KIT_VAULTS, KIT_WALK};
    use dad_venue::{Mode, Venue};

    fn registry() -> Registry {
        Registry::new([
            &KIT_CURVE as &'static dyn Venue,
            &KIT_VAULTS as &'static dyn Venue,
            &KIT_WALK as &'static dyn Venue,
        ])
        .unwrap()
    }

    /// A pair's mint, held or not, a sysvar and an account the pool says
    /// is shared are read live; a vault, an array, an account nobody
    /// claims are held by value, and so is what is not held, until it is.
    #[test]
    fn a_pair_mint_a_config_and_a_sysvar_are_read_live() {
        let r = registry();
        let mints = [address("base mint"), address("quote mint")];
        let present = |owner: Address| Got::Present(account(owner, vec![1; 8], 1), 5, RowId::NONE);
        assert!(live_class(&r, &mints, &mints[1], &Got::NotHeld, false));
        assert!(live_class(
            &r,
            &mints,
            &address("clock"),
            &present(SYSVAR_OWNER),
            false
        ));
        let vault = address("a vault");
        assert!(!live_class(
            &r,
            &mints,
            &vault,
            &present(address("someone")),
            false
        ));
        assert!(!live_class(&r, &mints, &vault, &Got::NotHeld, false));
        assert!(!live_class(&r, &mints, &vault, &Got::Absent(3), false));
        // One the pool says many pools share is read live where it is
        // held, and held by value until it is.
        assert!(live_class(
            &r,
            &mints,
            &vault,
            &present(address("someone")),
            true
        ));
        assert!(!live_class(&r, &mints, &vault, &Got::NotHeld, true));
        assert!(!live_class(&r, &mints, &vault, &Got::Absent(3), true));
    }

    /// A stand-in refuses every quote and leg with the account it waits
    /// for, and reads only that account.
    #[test]
    fn a_stand_in_refuses_with_the_account_it_waits_for() {
        let missing = address("the base mint");
        let pool = Unopened::of(
            KIT_WALK.info(),
            address("a pool"),
            [missing, address("the quote mint")],
            Refusal::NotHeld(missing),
        );
        let q = Query {
            accounts: &(),
            clock: &dad_testkit::CLOCK,
            input: missing,
            amount: 1,
            mode: Mode::ExactIn,
            walk: Walk::WIDEST,
        };
        assert_eq!(pool.quote(&q), Err(Refusal::NotHeld(missing)));
        assert_eq!(pool.at_spot(&q), Err(Refusal::NotHeld(missing)));
        assert_eq!(pool.reads(&missing, Walk::WIDEST, &()), [missing]);
        assert!(pool.reopen(&()).is_none());
        assert_eq!(pool.pair().base.mint, missing);
    }
}
