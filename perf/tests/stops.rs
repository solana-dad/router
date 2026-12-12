//! **A recorded pool that stops, as the build's whole index sees it.**
//!
//! A pool a launch curve migrated into, of a venue whose module names it
//! as the coin's successor (the second tier of the contract), is found
//! from the coin only where the coin has no pool that trades and at its
//! curve's stop. It is not a pool the coin derives: where it stops, its
//! pair does not migrate, as a pool its owner disabled among the pair's
//! others. This holds that on the recorded pools of one such module
//! (Raydium's constant-product program) of a coin and wrapped SOL or USDC,
//! each fed to an index of every module of the build and then written
//! with its swaps disabled; and that the same pool, were the coin to
//! derive it, would make the pair migrate.

#![forbid(unsafe_code)]

use std::sync::Arc;

use dad_budget::Ledger;
use dad_cold::memory::{MemoryDirectory, PART as NOTES};
use dad_index::{Index, IndexFollower, IndexSettings};
use dad_ingest::{AccountWrite, Follower, SlotSeen, SlotStatus, WriteOrder, Writer};
use dad_perf::chain::Chain;
use dad_search::market::Market;
use dad_store::{Origin, Store};
use dad_venue::{
    Account, Accounts, Address, Candidate, Info, Named, Pool, Refusal, Registry, Role, Row, Scan,
    Venue,
};
use dad_venue_raydium_cpmm::accounts::{PoolState, STATUS_SWAP_DISABLED};

/// Where a pool's account keeps its status.
const STATUS_AT: usize = 329;

/// The module, deriving what it names as a coin's successors: what the
/// pair of such a pool would do were the coin to derive it.
struct Deriving(&'static dyn Venue);

impl Venue for Deriving {
    fn info(&self) -> &'static Info {
        self.0.info()
    }
    fn derive(&self, mint: &Address) -> Vec<Candidate> {
        self.0.successors(mint)
    }
    fn names(&self, role: Role, data: &[u8]) -> Option<Named> {
        self.0.names(role, data)
    }
    fn trading(&self, role: Role, data: &[u8]) -> Option<bool> {
        self.0.trading(role, data)
    }
    fn scan(&self, mint: &Address) -> Vec<Scan> {
        self.0.scan(mint)
    }
    fn swaps(&self) -> &'static [&'static [u8]] {
        self.0.swaps()
    }
    fn open(&self, at: &Candidate, accounts: &dyn Accounts) -> Result<Arc<dyn Pool>, Refusal> {
        self.0.open(at, accounts)
    }
    fn row(&self) -> Row {
        self.0.row()
    }
}

/// An index of `venues`, with its writer and its follower.
fn made(venues: Vec<&'static dyn Venue>) -> (Arc<Index>, Writer<'static>, IndexFollower) {
    let registry = Arc::new(Registry::new(venues).expect("the build's modules"));
    let mut specs = dad_store::PARTS.to_vec();
    specs.extend(dad_index::PARTS);
    let ledger = Arc::new(Ledger::new(None, &specs).expect("the parts").0);
    let (notes, ids) = Ledger::new(None, &[NOTES]).expect("the notes' part");
    let dir = Arc::new(MemoryDirectory::new(Arc::new(notes), ids[0]));
    let store: &'static Arc<Store> =
        Box::leak(Box::new(Arc::new(Store::new(ledger.clone(), &[], 16))));
    let index = Index::new(
        registry,
        store.clone(),
        ledger,
        dir,
        &IndexSettings::default(),
    );
    let follower = index.follower().expect("the follower");
    (index, store.writer().expect("the writer"), follower)
}

/// The feed writes `accounts` at `slot`, then a boundary.
fn feed(w: &mut Writer<'_>, f: &mut IndexFollower, accounts: &[(Address, Account)], slot: u64) {
    for (key, account) in accounts {
        let write = AccountWrite {
            key: *key,
            owner: account.owner,
            lamports: account.lamports,
            data: account.data.clone(),
            slot,
            order: WriteOrder::UNKNOWN,
            cause: None,
        };
        let role = f.role(&write);
        let put = w.put(write.clone(), role, Origin::Feed);
        f.written(w, &put, &write);
    }
    w.slot(&SlotSeen {
        slot,
        parent: None,
        status: SlotStatus::Processed,
    });
    f.boundary(w);
}

/// **A recorded pool a curve migrated into that stops does not make its
/// pair migrate**: of each recorded pool of a coin and wrapped SOL or
/// USDC that the module names as the coin's successor, and derives from
/// no mint, the coin's pair does not migrate once the pool's swaps are
/// disabled; on an index whose module derived the same pool, it does.
///
/// Red: a pool found as a successor taken as one its coin derives at its
/// stop (the pair migrating).
#[test]
fn a_recorded_pool_found_as_a_successor_that_stops_makes_no_pair_migrate() {
    let cpmm: &'static dyn Venue = &dad_venue_raydium_cpmm::MODULE;
    let program = cpmm.info().program;
    let modules = dad_perf::ops::modules();
    let mut stopped = 0;
    for case in [
        "raydium-cpmm-trade-2500",
        "raydium-cpmm-fees-owed",
        "raydium-cpmm-creator-new",
        "raydium-cpmm-creator-token-1",
    ] {
        let chain = Chain::recorded(case).expect("the case");
        let pool = chain
            .keys()
            .into_iter()
            .find(|k| {
                chain.held(k).is_some_and(|a| {
                    a.owner == program && cpmm.names(Role::Pool, &a.data).is_some()
                })
            })
            .unwrap_or_else(|| panic!("{case}: no pool"));
        let account = chain.held(&pool).unwrap().clone();
        let named = cpmm.names(Role::Pool, &account.data).unwrap();
        let coin = named
            .mints
            .into_iter()
            .find(|mint| cpmm.successors(mint).iter().any(|c| c.pool == pool))
            .unwrap_or_else(|| panic!("{case}: no coin names it a successor"));
        assert!(named.mints.iter().all(|mint| cpmm.derive(mint).is_empty()));
        let mut data = account.data.to_vec();
        data[STATUS_AT] |= STATUS_SWAP_DISABLED;
        assert_ne!(
            PoolState::decode(&data).unwrap().status & STATUS_SWAP_DISABLED,
            0
        );
        let off = Account {
            data: Arc::from(data),
            ..account.clone()
        };
        for derived in [false, true] {
            let venues: Vec<&'static dyn Venue> = modules
                .iter()
                .map(|m| {
                    if derived && std::ptr::eq(m.venue.info(), cpmm.info()) {
                        Box::leak(Box::new(Deriving(m.venue))) as &'static dyn Venue
                    } else {
                        m.venue
                    }
                })
                .collect();
            let (index, mut w, mut f) = made(venues);
            let rest: Vec<(Address, Account)> = chain
                .keys()
                .into_iter()
                .filter(|k| *k != pool)
                .map(|k| (k, chain.held(&k).unwrap().clone()))
                .collect();
            feed(&mut w, &mut f, &[(pool, account.clone())], 10);
            feed(&mut w, &mut f, &rest, 11);
            feed(&mut w, &mut f, &[(pool, account.clone())], 12);
            let x = index.mint(&coin).expect("the coin, listed");
            assert!(!index.migrating(x), "{case}");
            feed(&mut w, &mut f, &[(pool, off.clone())], 13);
            assert_eq!(index.migrating(x), derived, "{case}, derived: {derived}");
        }
        stopped += 1;
    }
    assert_eq!(stopped, 4, "recorded pools stopped");
}
