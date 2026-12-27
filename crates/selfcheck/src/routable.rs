//! **Whether the router can route a trade the chain made** ([`look`]).
//!
//! Every trade, first ([`Sight::published`]): an account of the
//! instruction is a pool the router publishes. One that trades is
//! **routable**; one that does not says why (an account it reads not held,
//! a stop, its module's refusal, an account not on chain its quotes are
//! refused for). One that a trade first met missing an account less than
//! [`FETCH_SLOTS`] ago is **fetching**: the index asks for what a
//! published pool misses, and a request waits for it. Nothing else is
//! looked at for a trade out of the sample.
//!
//! A pool its own account says does not trade ([`Venue::trading`]: a curve
//! complete, a pool migrated or disabled) is **stopped**, published or
//! not: the chain does not trade it either, and a trade of it the check
//! sees came before it stopped, the one that stopped it or one of its last
//! slots, looked at once the stop was written. Whether the chain filled a
//! pool that had stopped before is the fill check's to say: a quote refused
//! on the state before.
//!
//! A pool refused for want of depth whose vaults **the trade's own
//! transaction left with nothing** is **emptied**: one that puts the
//! liquidity in, swaps and takes all of it out again trades on a pool that
//! has none before it and none after, and there is nothing to quote. A pool
//! refused so whose vaults hold tokens is unroutable, as any other.
//!
//! A trade in the sample whose pool the router does not publish is
//! looked at as a request would find it:
//!
//! 1. **an account the router holds that the venue says is a pool**: a
//!    request finds it from a mint of the transaction's balances that
//!    derives it, or from its own bytes where they name its pair; it is
//!    opened from that and asked for its price both ways
//!    ([`Pool::at_spot`]: never refused for an
//!    amount), what it reads and the router does not hold read in one
//!    more call, three at most. Routable, or why not. A pool that
//!    opens but that no mint of the trade derives and whose bytes do not
//!    name its pair is **missing**: no request for its coin finds it;
//! 2. **an account not held** that the directory notes as a pool of a
//!    mint of the trade that is not a hub: **forgotten** (the router held
//!    it and let it go, or a discovery or this check noted it), which a
//!    request reads again, and which no alarm counts;
//! 3. **no account known**: the instruction's accounts not held are read
//!    in one call, the venue finds the pool among them, and the same as
//!    1 follows. A pool found this way and opened is **noted**, and its
//!    account handed over as read: every pool the chain trades on becomes
//!    known. One a mint of the trade derives is handed over and not noted:
//!    any request finds it again from its coin, and the index notes no
//!    such pool either;
//! 4. nothing opens: **unknown_pool**, but where an account of the
//!    instruction is a pool of another venue of the registry, held or read:
//!    a route the venue's program runs through that venue's pool (a
//!    multi-hop swap through a launch curve alone) is not looked at. The
//!    route runs the other venue's program on its pool, and that
//!    instruction is the other venue's trade, looked at as such.
//!
//! **A pool its swaps do not write** (`Venue::unwritten`) is one no feed
//! brings: each trade on it, in the sample or not, that the router does not
//! hold it at is handed over as the trade names it ([`Sight::traded`]), with
//! nothing read. In the sample, one only named so far is read as 3 says, not
//! taken for forgotten.
//!
//! A read that fails is no answer: the trade is not looked at.

use std::collections::BTreeMap;

use dad_source::{PoolNote, Read};
use dad_venue::info::VenueId;
use dad_venue::{
    Account, Accounts, Address, Candidate, Clock, Held, Mode, Pool, Query, Refusal, Registry, Role,
    Venue, Walk,
};

use crate::sample::Trade;

/// The most accounts of a trade read in one call.
pub const READ_MOST: usize = 64;

/// The calls one look makes for what a pool reads, beside the first.
pub const MORE_READS: usize = 3;

/// **Slots what a published pool misses is being read in**: a trade on
/// the pool within them of the first that met it missing an account is
/// [`Outcome::Fetching`] (the index asks for it, and a request waits for
/// the read); past them, [`Outcome::NotHeld`]. About a minute.
pub const FETCH_SLOTS: u64 = 150;

/// What a pool is asked its price for, each way: any amount but zero
/// ([`Pool::at_spot`] is never refused for one).
pub const SPOT: u64 = 1_000_000;

/// **What a look at one trade found.**
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    /// The router opens the pool and prices it.
    Routable,
    /// An account the pool reads is not held, and was not read.
    NotHeld,
    /// An account the published pool reads is not held, and a trade first
    /// met it so less than [`FETCH_SLOTS`] ago: being read. No alarm
    /// counts it.
    Fetching,
    /// The router held the pool and let it go: a request reads it again.
    /// No alarm counts it.
    Forgotten,
    /// The pool's own account says it does not trade, and its quote is
    /// refused as inactive: nor does the chain trade it now. No alarm
    /// counts it.
    Stopped,
    /// The pool is refused for want of depth, and the trade's transaction
    /// left every vault its account names with nothing. No alarm counts it.
    Emptied,
    /// The pool opens, and no request for its coin finds it.
    Missing,
    /// The pool, or its quote, is refused, with the refusal's label.
    Refused(&'static str),
    /// No account of the instruction is a pool the venue opens.
    UnknownPool,
}

impl Outcome {
    /// Every label there is, in the order of the variants, a refusal's
    /// each.
    pub const LABELS: [&'static str; 14] = [
        "routable",
        "not_held",
        "fetching",
        "forgotten",
        "stopped",
        "emptied",
        "missing",
        "refused:absent",
        "refused:not_the_pool",
        "refused:inactive",
        "refused:no_depth",
        "refused:unsupported",
        "refused:degenerate",
        "unknown_pool",
    ];

    /// **The outcome a refusal is**: an account not held is `not_held`;
    /// any other is refused with its label.
    pub fn of(refusal: &Refusal) -> Outcome {
        match refusal {
            Refusal::NotHeld(_) => Outcome::NotHeld,
            Refusal::Absent(_) => Outcome::Refused("refused:absent"),
            Refusal::NotThePool => Outcome::Refused("refused:not_the_pool"),
            Refusal::Inactive(_) => Outcome::Refused("refused:inactive"),
            Refusal::NoDepth => Outcome::Refused("refused:no_depth"),
            Refusal::Unsupported(_) => Outcome::Refused("refused:unsupported"),
            Refusal::Degenerate(_) => Outcome::Refused("refused:degenerate"),
        }
    }

    /// Its label, one of [`Outcome::LABELS`].
    pub fn label(&self) -> &'static str {
        match self {
            Outcome::Routable => "routable",
            Outcome::NotHeld => "not_held",
            Outcome::Fetching => "fetching",
            Outcome::Forgotten => "forgotten",
            Outcome::Stopped => "stopped",
            Outcome::Emptied => "emptied",
            Outcome::Missing => "missing",
            Outcome::Refused(label) => label,
            Outcome::UnknownPool => "unknown_pool",
        }
    }

    /// Whether the chain traded where the router does not route now: a
    /// pool forgotten or an account being fetched too, which a request
    /// reads, a pool stopped, which nobody trades, and one emptied; the
    /// alarm keeps them apart ([`Venues::looked`](crate::Venues::looked)).
    pub fn unroutable(&self) -> bool {
        *self != Outcome::Routable
    }
}

/// **What the router lets the self-check see**, and the two things it
/// lets it do: read from the node, note a pool.
pub trait Sight {
    /// **The pool the router publishes at `key`**, a pool of `venue`,
    /// found from `mints` (those it may be of): `Ok` where it trades, the
    /// refusal its status is where it does not (an account not held, a
    /// stop, its module's refusal). `None` where it publishes no pool
    /// there.
    fn published(
        &self,
        venue: VenueId,
        key: &Address,
        mints: &[Address],
    ) -> Option<Result<(), Refusal>>;

    /// The accounts the router holds.
    fn held(&self) -> &dyn Accounts;

    /// The directory's note of `key` as a pool of one of `mints`.
    fn noted(&self, key: &Address, mints: &[Address]) -> Option<PoolNote>;

    /// **A trade on a pool the router does not hold, which its swaps do
    /// not write**: `note` is the pool as the trade names it, with no
    /// account it reads.
    fn traded(&self, note: PoolNote);

    /// **Whether what `pool`, a published pool, misses is being read**: a
    /// trade looked at first met it missing an account less than
    /// [`FETCH_SLOTS`] before `slot`, and none since met it missing none.
    /// Counted by the pool, not by the account: one whose accounts come
    /// back one after another is no less unroutable. Not so, unless the
    /// router says it.
    fn fetching(&self, pool: &Address, slot: u64) -> bool {
        let _ = (pool, slot);
        false
    }

    /// `keys` read from the node in one call; `None` where the read
    /// failed.
    fn read(&self, keys: &[Address]) -> Option<Vec<Read>>;

    /// Notes a pool found by reading, whose coin does not derive it.
    fn note(&self, note: PoolNote);

    /// Hands over the account of a pool found by reading, as it was read.
    fn found(&self, account: Read);

    /// The chain's clock; `None` where none is held.
    fn clock(&self) -> Option<Clock>;
}

/// What the router holds, with what a look read over it.
struct Over<'a> {
    read: BTreeMap<Address, Option<Account>>,
    under: &'a dyn Accounts,
}

impl Accounts for Over<'_> {
    fn get(&self, key: &Address) -> Held {
        match self.read.get(key) {
            Some(Some(a)) => Held::Present(a.clone()),
            Some(None) => Held::Absent,
            None => self.under.get(key),
        }
    }
}

impl Over<'_> {
    fn add(&mut self, reads: Vec<Read>) {
        for r in reads {
            self.read.insert(r.key, r.account);
        }
    }
}

/// **What a look at one trade found**: its outcome, and whether a pool
/// the router publishes answered it (what every trade is looked at for),
/// or the deeper look of the sample.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Looked {
    pub outcome: Outcome,
    pub published: bool,
}

/// **Looks at one trade** (see the [module](self)): `deep` for one in the
/// sample. `None`: not looked at (out of the sample and not published,
/// a read that failed, no clock).
pub fn look(trade: &Trade, registry: &Registry, sight: &dyn Sight, deep: bool) -> Option<Looked> {
    let venue = registry.by_id(trade.venue)?;
    for key in &trade.accounts {
        if let Some(published) = sight.published(trade.venue, key, &trade.mints) {
            return Some(Looked {
                outcome: match published {
                    Ok(()) => Outcome::Routable,
                    Err(Refusal::NotHeld(_)) if sight.fetching(key, trade.slot) => {
                        Outcome::Fetching
                    }
                    Err(refusal) => refused(venue, trade, sight.held(), key, &refusal),
                },
                published: true,
            });
        }
    }
    let looked = deeper(venue, registry, trade, sight, deep).map(|outcome| Looked {
        outcome,
        published: false,
    });
    if let Some(named) = &trade.unwritten {
        if matches!(sight.held().get(&named.pool), Held::NotHeld) {
            let id = venue.info().id;
            sight.traded(PoolNote::new(
                named.pool,
                id,
                named.mints,
                Vec::new(),
                trade.slot,
            ));
        }
    }
    looked
}

/// The look of a trade whose pool the router does not publish.
fn deeper(
    venue: &dyn Venue,
    registry: &Registry,
    trade: &Trade,
    sight: &dyn Sight,
    deep: bool,
) -> Option<Outcome> {
    if !deep {
        return None;
    }
    let held = sight.held();
    let mut unheld = Vec::new();
    for key in &trade.accounts {
        match held.get(key) {
            Held::Present(account) if is_pool(venue, &account) => {
                let mut over = Over {
                    read: BTreeMap::new(),
                    under: held,
                };
                return opened(venue, *key, &account, trade, &mut over, sight).map(|o| o.0);
            }
            Held::NotHeld => unheld.push(*key),
            Held::Present(_) | Held::Absent => {}
        }
    }
    // A note of no account is a trade's, of a pool nobody read.
    let only_named = |note: &PoolNote| {
        note.reads.is_empty()
            && trade
                .unwritten
                .as_ref()
                .is_some_and(|u| u.pool == note.pool)
    };
    let mut notes = unheld.iter().filter_map(|k| sight.noted(k, &trade.mints));
    if notes.any(|note| !only_named(&note)) {
        return Some(Outcome::Forgotten);
    }
    if unheld.is_empty() {
        return unknown(venue, registry, trade, held);
    }
    unheld.truncate(READ_MOST);
    let reads = sight.read(&unheld)?;
    let mut over = Over {
        read: BTreeMap::new(),
        under: held,
    };
    let slot = reads.iter().map(|r| r.slot).max().unwrap_or(trade.slot);
    over.add(reads);
    let found = unheld.iter().find_map(|key| match over.get(key) {
        Held::Present(account) if is_pool(venue, &account) => Some((*key, account)),
        _ => None,
    });
    let Some((key, account)) = found else {
        return unknown(venue, registry, trade, &over);
    };
    let (outcome, pool, derived) = opened(venue, key, &account, trade, &mut over, sight)?;
    let read = Read {
        key,
        slot,
        account: Some(account),
    };
    if derived {
        // Found again from its coin by any request: handed over, never
        // noted, as the index notes no pool its coin derives.
        sight.found(read);
        return Some(outcome);
    }
    if let Some(pool) = pool {
        let pair = pool.pair();
        let mut reads: Vec<Address> = Vec::new();
        for input in [pair.base.mint, pair.quote.mint] {
            for k in pool.reads(&input, Walk::default(), &over) {
                if k != key && !reads.contains(&k) {
                    reads.push(k);
                }
            }
        }
        sight.note(PoolNote::new(
            key,
            venue.info().id,
            [pair.base.mint, pair.quote.mint],
            reads,
            slot,
        ));
        sight.found(read);
    }
    Some(outcome)
}

/// **The outcome a refusal of the pool at `key` is**: one refused as
/// inactive whose own account, as `accounts` hold it, says it does not
/// trade is [`Outcome::Stopped`]; one with no depth whose vaults, all its
/// own account names, `trade` left empty, none holding anything since, is
/// [`Outcome::Emptied`]; any other, [`Outcome::of`] it.
fn refused(
    venue: &dyn Venue,
    trade: &Trade,
    accounts: &dyn Accounts,
    key: &Address,
    refusal: &Refusal,
) -> Outcome {
    let stopped = |held: Held| match held {
        Held::Present(own) => venue.trading(Role::Pool, &own.data) == Some(false),
        Held::Absent | Held::NotHeld => false,
    };
    let emptied = |held: Held| match held {
        Held::Present(own) => venue.names(Role::Pool, &own.data).is_some_and(|named| {
            let mut vaults = named.vaults.iter().flatten().peekable();
            // A token account's amount, eight bytes at 64.
            let filled = |vault: &Address| match accounts.get(vault) {
                Held::Present(held) => (held.data.get(64..72)).is_some_and(|n| n != [0; 8]),
                Held::Absent | Held::NotHeld => false,
            };
            vaults.peek().is_some()
                && vaults.all(|vault| trade.emptied.contains(vault) && !filled(vault))
        }),
        Held::Absent | Held::NotHeld => false,
    };
    match refusal {
        Refusal::Inactive(_) if stopped(accounts.get(key)) => Outcome::Stopped,
        Refusal::NoDepth if emptied(accounts.get(key)) => Outcome::Emptied,
        _ => Outcome::of(refusal),
    }
}

fn is_pool(venue: &dyn Venue, account: &Account) -> bool {
    venue.info().role(&account.owner, &account.data) == Some(Role::Pool)
}

/// **No account of the trade opens as its venue's pool**: an unknown pool,
/// or nothing where an account of it, as `accounts` hold it, is a pool of
/// another venue of the registry. A program writes no other program's
/// accounts: a route of the venue's program through that pool runs the
/// other venue's, whose instruction is that venue's trade.
fn unknown(
    venue: &dyn Venue,
    registry: &Registry,
    trade: &Trade,
    accounts: &dyn Accounts,
) -> Option<Outcome> {
    let elsewhere = trade.accounts.iter().any(|key| match accounts.get(key) {
        Held::Present(account) => registry
            .roles(&account.owner, &account.data)
            .any(|(other, role)| role == Role::Pool && other.info().id != venue.info().id),
        Held::NotHeld | Held::Absent => false,
    });
    (!elsewhere).then_some(Outcome::UnknownPool)
}

/// What [`opened`] found: the outcome, the pool where it opened, and
/// whether a mint of the trade derives it.
type Opened = (Outcome, Option<std::sync::Arc<dyn Pool>>, bool);

/// **The pool at `key` opened as a request would find it**, and asked its
/// price both ways: the outcome, the pool where it opened, and whether a
/// mint of the trade derives it. `None`: a read failed, or no clock is
/// held.
fn opened(
    venue: &dyn Venue,
    key: Address,
    account: &Account,
    trade: &Trade,
    over: &mut Over<'_>,
    sight: &dyn Sight,
) -> Option<Opened> {
    let derived = trade
        .mints
        .iter()
        .find(|m| venue.derive(m).iter().any(|c| c.pool == key));
    let named = venue.names(Role::Pool, &account.data).is_some();
    let candidate = match (derived, named) {
        (Some(mint), _) => Candidate::of_mint(key, *mint),
        (None, true) => Candidate::account(key),
        (None, false) => {
            // No request finds it: whether it is a pool at all.
            let opens = trade
                .mints
                .iter()
                .any(|m| venue.open(&Candidate::of_mint(key, *m), &*over).is_ok());
            return Some((
                if opens {
                    Outcome::Missing
                } else {
                    match venue.open(&Candidate::account(key), &*over) {
                        Ok(_) => Outcome::Missing,
                        Err(refusal) => refused(venue, trade, &*over, &key, &refusal),
                    }
                },
                None,
                false,
            ));
        }
    };
    let derived = derived.is_some();
    let clock = sight.clock()?;
    let mut reads_left = MORE_READS;
    loop {
        let pool = match venue.open(&candidate, &*over) {
            Ok(pool) => pool,
            Err(Refusal::NotHeld(missing)) if reads_left > 0 => {
                reads_left -= 1;
                read_into(over, sight, &[missing])?;
                continue;
            }
            Err(refusal) => {
                return Some((refused(venue, trade, &*over, &key, &refusal), None, derived))
            }
        };
        // What its quotes read and the router does not hold, at once.
        let pair = pool.pair();
        let mut missing: Vec<Address> = Vec::new();
        for input in [pair.base.mint, pair.quote.mint] {
            for k in pool.reads(&input, Walk::default(), &*over) {
                if matches!(over.get(&k), Held::NotHeld) && !missing.contains(&k) {
                    missing.push(k);
                }
            }
        }
        if !missing.is_empty() && reads_left > 0 {
            reads_left -= 1;
            missing.truncate(READ_MOST);
            read_into(over, sight, &missing)?;
            continue;
        }
        let spot = |input: Address| {
            pool.at_spot(&Query {
                accounts: &*over,
                clock: &clock,
                input,
                amount: SPOT,
                mode: Mode::ExactIn,
                walk: Walk::default(),
            })
        };
        let priced = match spot(pair.base.mint) {
            Ok(_) => Ok(()),
            Err(first) => spot(pair.quote.mint).map(|_| ()).map_err(|_| first),
        };
        return match priced {
            Ok(()) => Some((Outcome::Routable, Some(pool), derived)),
            Err(Refusal::NotHeld(missing)) if reads_left > 0 => {
                reads_left -= 1;
                read_into(over, sight, &[missing])?;
                continue;
            }
            Err(refusal) => Some((refused(venue, trade, &*over, &key, &refusal), None, derived)),
        };
    }
}

/// `keys` read in one call, over what is held; `None` where the read
/// failed or left one out.
fn read_into(over: &mut Over<'_>, sight: &dyn Sight, keys: &[Address]) -> Option<()> {
    let reads = sight.read(keys)?;
    if !keys.iter().all(|k| reads.iter().any(|r| r.key == *k)) {
        return None;
    }
    over.add(reads);
    Some(())
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::cell::RefCell;

    use dad_testkit::accounts::{address, Chain, Mint};
    use dad_testkit::curve::CurveSpec;
    use dad_testkit::vaults::VaultsSpec;
    use dad_testkit::wrong::Wrong;
    use dad_testkit::{KitVaults, KIT_CURVE, KIT_VAULTS, KIT_WALK, KIT_WRAPPED};

    const SOL: Address = address("routable sol");

    /// A router that publishes `published`, holds `held`, notes `noted`,
    /// and reads from `node`.
    struct Seen {
        published: Vec<(Address, Result<(), Refusal>)>,
        held: Chain,
        noted: Vec<PoolNote>,
        traded: RefCell<Vec<PoolNote>>,
        node: Chain,
        fail: bool,
        reads: RefCell<Vec<Vec<Address>>>,
        notes: RefCell<Vec<PoolNote>>,
        found: RefCell<Vec<Address>>,
    }

    impl Seen {
        fn new() -> Seen {
            Seen {
                published: Vec::new(),
                held: Chain::new(),
                noted: Vec::new(),
                traded: RefCell::new(Vec::new()),
                node: Chain::new(),
                fail: false,
                reads: RefCell::new(Vec::new()),
                notes: RefCell::new(Vec::new()),
                found: RefCell::new(Vec::new()),
            }
        }
    }

    impl Sight for Seen {
        fn published(
            &self,
            _venue: VenueId,
            key: &Address,
            _mints: &[Address],
        ) -> Option<Result<(), Refusal>> {
            self.published
                .iter()
                .find(|(k, _)| k == key)
                .map(|(_, r)| r.clone())
        }

        fn held(&self) -> &dyn Accounts {
            &self.held
        }

        fn noted(&self, key: &Address, _mints: &[Address]) -> Option<PoolNote> {
            self.noted.iter().find(|n| n.pool == *key).cloned()
        }

        fn traded(&self, note: PoolNote) {
            self.traded.borrow_mut().push(note);
        }

        fn read(&self, keys: &[Address]) -> Option<Vec<Read>> {
            self.reads.borrow_mut().push(keys.to_vec());
            if self.fail {
                return None;
            }
            Some(
                keys.iter()
                    .map(|k| Read {
                        key: *k,
                        slot: 50,
                        account: match self.node.get(k) {
                            Held::Present(a) => Some(a),
                            _ => None,
                        },
                    })
                    .collect(),
            )
        }

        fn note(&self, note: PoolNote) {
            self.notes.borrow_mut().push(note);
        }

        fn found(&self, account: Read) {
            assert!(account.account.is_some());
            self.found.borrow_mut().push(account.key);
        }

        fn clock(&self) -> Option<Clock> {
            Some(dad_testkit::CLOCK)
        }
    }

    /// The outcome of [`look`].
    fn outcome(trade: &Trade, registry: &Registry, seen: &Seen, deep: bool) -> Option<Outcome> {
        look(trade, registry, seen, deep).map(|l| l.outcome)
    }

    fn registry() -> Registry {
        Registry::new([&KIT_CURVE as &dyn Venue, &KIT_VAULTS, &KIT_WALK]).unwrap()
    }

    fn trade(venue: VenueId, accounts: Vec<Address>, mints: Vec<Address>) -> Trade {
        Trade {
            venue,
            slot: 40,
            signature: [0; 8],
            sampled: true,
            accounts,
            mints,
            emptied: Vec::new(),
            unwritten: None,
        }
    }

    fn vaults(coin: Address) -> VaultsSpec {
        VaultsSpec::new(address("routable pool"), coin, SOL, [1 << 30, 1 << 30])
    }

    /// **A pool the router publishes answers for every trade**, sampled
    /// or not: trading, routable; its status, why not.
    #[test]
    fn a_published_pool_is_looked_at_on_every_trade() {
        let registry = registry();
        let mut seen = Seen::new();
        let (a, b) = (address("published a"), address("published b"));
        seen.published = vec![(a, Ok(())), (b, Err(Refusal::NotHeld(address("vault"))))];
        let id = KIT_VAULTS.info().id;
        let user = address("user");
        assert_eq!(
            outcome(&trade(id, vec![user, a], vec![]), &registry, &seen, false),
            Some(Outcome::Routable)
        );
        assert_eq!(
            outcome(&trade(id, vec![b], vec![]), &registry, &seen, false),
            Some(Outcome::NotHeld)
        );
        assert_eq!(
            outcome(&trade(id, vec![user], vec![]), &registry, &seen, false),
            None,
            "out of the sample, nothing else is looked at"
        );
        assert!(seen.reads.borrow().is_empty());
        assert!(
            look(&trade(id, vec![a], vec![]), &registry, &seen, true).is_some_and(|l| l.published)
        );
    }

    /// **A curve held and opened by no one is routable from the coin of
    /// the trade's balances**; with no coin of it in the trade, it does
    /// not open, and says why.
    #[test]
    fn a_held_curve_is_found_from_the_trades_coin() {
        let registry = registry();
        let coin = address("held coin");
        let curve = CurveSpec::new(coin);
        let mut seen = Seen::new();
        curve.put(&mut seen.held);
        let id = KIT_CURVE.info().id;
        let t = trade(id, vec![address("user"), curve.key()], vec![SOL, coin]);
        assert_eq!(outcome(&t, &registry, &seen, true), Some(Outcome::Routable));
        let other = trade(id, vec![curve.key()], vec![SOL, address("another")]);
        assert_eq!(
            outcome(&other, &registry, &seen, true),
            Some(Outcome::Refused("refused:unsupported"))
        );
        assert!(seen.reads.borrow().is_empty(), "nothing read");
        assert!(seen.notes.borrow().is_empty(), "nothing noted: it is held");
    }

    /// **A curve its coin derives, read for a trade of the sample, is
    /// handed over and never noted**: any request finds it again from its
    /// coin, and the index notes no pool its coin derives.
    ///
    /// Red (a derived pool noted): the directory would fill with curves,
    /// and their trades read `forgotten` once the store let them go.
    #[test]
    fn a_derived_curve_read_for_a_trade_is_not_noted() {
        let registry = registry();
        let coin = address("derived coin");
        let curve = CurveSpec::new(coin);
        let mut seen = Seen::new();
        curve.put(&mut seen.node);
        let t = trade(
            KIT_CURVE.info().id,
            vec![address("user"), curve.key()],
            vec![SOL, coin],
        );
        assert_eq!(
            look(&t, &registry, &seen, true),
            Some(Looked {
                outcome: Outcome::Routable,
                published: false,
            })
        );
        assert!(seen.notes.borrow().is_empty(), "noted");
        assert_eq!(*seen.found.borrow(), [curve.key()]);
    }

    /// **A pool that opens but that no request finds is missing**: a
    /// venue whose module neither derives the pool from a mint nor reads
    /// its pair in its bytes.
    #[test]
    fn a_pool_no_request_finds_is_missing() {
        static NO_NAMES: KitVaults = KitVaults::twin(Wrong::NoNames);
        let twin = Registry::new([&KIT_CURVE as &dyn Venue, &NO_NAMES]).unwrap();
        let coin = address("unnamed coin");
        let pool = vaults(coin);
        let mut seen = Seen::new();
        pool.put(&mut seen.held);
        let t = trade(KIT_VAULTS.info().id, vec![pool.key], vec![coin, SOL]);
        assert_eq!(outcome(&t, &twin, &seen, true), Some(Outcome::Missing));
        assert_eq!(
            outcome(&t, &registry(), &seen, true),
            Some(Outcome::Routable)
        );
    }

    /// **A pool never seen is read in one call, opened, and noted**; its
    /// vaults, read in one call more.
    #[test]
    fn a_pool_never_seen_is_read_and_noted() {
        let registry = registry();
        let coin = address("unseen coin");
        let pool = vaults(coin);
        let mut seen = Seen::new();
        pool.put(&mut seen.node);
        let user = address("user");
        let t = trade(
            KIT_VAULTS.info().id,
            vec![user, pool.key, pool.state.base_vault],
            vec![coin, SOL],
        );
        assert_eq!(outcome(&t, &registry, &seen, true), Some(Outcome::Routable));
        let reads = seen.reads.borrow().clone();
        assert_eq!(reads[0], [user, pool.key, pool.state.base_vault]);
        assert!(reads.len() <= 1 + MORE_READS, "{reads:?}");
        assert_eq!(*seen.found.borrow(), [pool.key], "handed over");
        let notes = seen.notes.borrow();
        assert_eq!(notes.len(), 1);
        assert_eq!(notes[0].pool, pool.key);
        assert_eq!(notes[0].mints, [coin, SOL]);
        assert!(notes[0].reads.contains(&pool.state.quote_vault));
    }

    /// **A pool its swaps do not write is handed over as each trade on it
    /// names it**, sampled or not, with nothing read, until the router
    /// holds it; one only named so far is read in the sample, not forgotten.
    #[test]
    fn a_pool_its_swaps_do_not_write_is_handed_over_as_named() {
        let registry = registry();
        let coin = address("named coin");
        let pool = vaults(coin);
        let id = KIT_VAULTS.info().id;
        let mut t = trade(id, vec![pool.key], vec![coin, SOL]);
        t.unwritten = Some(Box::new(crate::sample::Unwritten {
            pool: pool.key,
            mints: [coin, SOL],
        }));
        let named = PoolNote::new(pool.key, id, [coin, SOL], Vec::new(), 40);

        let mut seen = Seen::new();
        pool.put(&mut seen.node);
        assert_eq!(outcome(&t, &registry, &seen, false), None);
        assert_eq!(*seen.traded.borrow(), std::slice::from_ref(&named));
        assert!(seen.reads.borrow().is_empty());

        seen.noted = vec![named];
        assert_eq!(outcome(&t, &registry, &seen, true), Some(Outcome::Routable));
        assert_eq!(*seen.found.borrow(), [pool.key]);

        let mut seen = Seen::new();
        pool.put(&mut seen.held);
        assert_eq!(outcome(&t, &registry, &seen, false), None);
        assert!(seen.traded.borrow().is_empty(), "held");
    }

    /// **A pool its own account says does not trade is stopped**, published
    /// or found: a curve complete, which the chain does not trade either.
    /// One refused as inactive for what its account does not say, as a
    /// time it opens at, is refused.
    ///
    /// Red (a stopped pool refused): the curve a buy completes counts each
    /// trade of its last slots looked at once it completed against the
    /// venue, and `unroutable:` goes on and off with each curve that ends.
    #[test]
    fn a_pool_whose_account_says_it_stopped_is_stopped() {
        let registry = registry();
        let id = KIT_CURVE.info().id;
        let coin = address("completed coin");
        let mut curve = CurveSpec::new(coin);
        curve.state.complete = true;
        let t = trade(id, vec![address("user"), curve.key()], vec![SOL, coin]);

        let mut seen = Seen::new();
        curve.put(&mut seen.held);
        seen.published = vec![(curve.key(), Err(Refusal::Inactive("the curve is complete")))];
        assert_eq!(outcome(&t, &registry, &seen, false), Some(Outcome::Stopped));

        seen.published.clear();
        assert_eq!(
            look(&t, &registry, &seen, true),
            Some(Looked {
                outcome: Outcome::Stopped,
                published: false,
            }),
            "found as a request would"
        );

        let open = CurveSpec::new(coin);
        let mut seen = Seen::new();
        open.put(&mut seen.held);
        seen.published = vec![(open.key(), Err(Refusal::Inactive("not open yet")))];
        assert_eq!(
            outcome(&t, &registry, &seen, false),
            Some(Outcome::Refused("refused:inactive")),
            "its account says it trades"
        );
        assert!(Outcome::LABELS.contains(&Outcome::Stopped.label()));
    }

    /// **A pool the trade's own transaction left with nothing is emptied**,
    /// published or found as a request would: refused for want of depth,
    /// both the vaults its account names among those the transaction
    /// emptied. One of the two is not enough, nor is a refusal for another
    /// reason; and one no transaction emptied is refused, as it was.
    #[test]
    fn a_pool_its_own_transaction_emptied_is_emptied() {
        let registry = registry();
        let id = KIT_VAULTS.info().id;
        let coin = address("emptied coin");
        let mut pool = vaults(coin);
        pool.reserves = [0, 0];
        let both = [pool.state.base_vault, pool.state.quote_vault];
        let mut seen = Seen::new();
        pool.put(&mut seen.held);
        let looked = |seen: &Seen, emptied: &[Address]| {
            let mut t = trade(id, vec![address("user"), pool.key], vec![SOL, coin]);
            t.emptied = emptied.to_vec();
            outcome(&t, &registry, seen, true)
        };
        let refused = Some(Outcome::Refused("refused:no_depth"));
        for published in [false, true] {
            if published {
                seen.published = vec![(pool.key, Err(Refusal::NoDepth))];
            }
            assert_eq!(looked(&seen, &both), Some(Outcome::Emptied), "{published}");
            assert_eq!(looked(&seen, &both[..1]), refused, "{published}");
            assert_eq!(looked(&seen, &[]), refused, "{published}");
        }
        // Filled again since: the module has something to price.
        pool.reserves = [1_000_000, 1_000_000];
        pool.put(&mut seen.held);
        assert_eq!(looked(&seen, &both), refused, "filled again");
        seen.published = vec![(pool.key, Err(Refusal::Degenerate("a rate")))];
        assert_eq!(
            looked(&seen, &both),
            Some(Outcome::Refused("refused:degenerate"))
        );
        assert!(Outcome::LABELS.contains(&Outcome::Emptied.label()));
    }

    /// **A route through another venue's pool is that venue's trade**: an
    /// instruction of a venue's program that names no pool of its own but
    /// a pool of another venue (a multi-hop swap through a launch curve,
    /// which runs the curve's program) is not looked at, the other pool
    /// held or read; with no such pool, nothing that opens is still an
    /// unknown pool.
    #[test]
    fn a_route_through_another_venues_pool_is_not_an_unknown_pool() {
        let registry = registry();
        let coin = address("hop coin");
        let curve = CurveSpec::new(coin);
        let id = KIT_VAULTS.info().id;
        let t = trade(id, vec![address("user"), curve.key()], vec![SOL, coin]);

        let mut seen = Seen::new();
        curve.put(&mut seen.held);
        assert_eq!(look(&t, &registry, &seen, true), None, "held");

        let mut seen = Seen::new();
        curve.put(&mut seen.node);
        assert_eq!(look(&t, &registry, &seen, true), None, "read");

        let mut seen = Seen::new();
        curve.put(&mut seen.held);
        let stranger = trade(id, vec![address("a stranger hop")], vec![coin]);
        assert_eq!(
            outcome(&stranger, &registry, &seen, true),
            Some(Outcome::UnknownPool)
        );
        let id = KIT_CURVE.info().id;
        assert_eq!(
            outcome(
                &trade(id, vec![curve.key()], vec![SOL, coin]),
                &registry,
                &seen,
                true
            ),
            Some(Outcome::Routable),
            "the curve's own instruction is its trade"
        );

        // The other venue's pools are of another program than its swap's.
        let registry = Registry::new([&KIT_CURVE as &'static dyn Venue, &KIT_WRAPPED]).unwrap();
        let pool = VaultsSpec::new(address("wrapped hop"), SOL, coin, [1 << 30; 2]);
        let mut seen = Seen::new();
        pool.put(&mut seen.held);
        let hop = trade(id, vec![pool.key], vec![SOL, coin]);
        assert_eq!(look(&hop, &registry, &seen, true), None, "wrapped");
    }

    /// **A pool let go is forgotten, read for no one; a pool the venue
    /// refuses says why; nothing that opens is an unknown pool; a read
    /// that fails is no answer.**
    #[test]
    fn forgotten_refused_unknown_and_a_failed_read() {
        let registry = registry();
        let coin = address("other coin");
        let pool = vaults(coin);
        let id = KIT_VAULTS.info().id;
        let t = trade(id, vec![pool.key], vec![coin, SOL]);

        let mut seen = Seen::new();
        seen.noted = vec![PoolNote::new(pool.key, id, [coin, SOL], Vec::new(), 5)];
        assert_eq!(
            outcome(&t, &registry, &seen, true),
            Some(Outcome::Forgotten)
        );
        assert!(seen.reads.borrow().is_empty());

        let mut seen = Seen::new();
        pool.fee(10_000).put(&mut seen.held);
        assert_eq!(
            outcome(&t, &registry, &seen, true),
            Some(Outcome::Refused("refused:degenerate"))
        );

        let mut seen = Seen::new();
        seen.node.put(address("a stranger"), Mint::spl(6).account());
        let stranger = trade(id, vec![address("a stranger")], vec![coin]);
        assert_eq!(
            outcome(&stranger, &registry, &seen, true),
            Some(Outcome::UnknownPool)
        );

        let mut seen = Seen::new();
        seen.fail = true;
        assert_eq!(outcome(&t, &registry, &seen, true), None);
        assert!(Outcome::NotHeld.unroutable() && !Outcome::Routable.unroutable());
        assert!(Outcome::LABELS.contains(&Outcome::Refused("refused:inactive").label()));
    }
}
