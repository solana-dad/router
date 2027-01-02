//! **A pool of more than two mints** ([`Venue::pairs`]): each pair of its
//! one account is a pool of its own, listed, quoted and let go with the
//! others, and no route crosses two of them.

use std::sync::Arc;

use dad_ingest::{BalanceWrite, Follower, SlotSeen, SlotStatus};
use dad_search::guard::Limits;
use dad_search::market::{Edges, Market, Pinned};
use dad_search::route::{self, Answer, Ask, Buildable, NoAnswer, Route, Scratch, Shape, VenueSet};
use dad_store::{Class, Evicted, Origin, UnitId};
use dad_testkit::accounts::{account, Chain};
use dad_testkit::vaults::VaultsSpec;
use dad_testkit::{CLOCK, KIT_VAULTS};
use dad_token::address::{CLOCK_SYSVAR, TOKEN_PROGRAM};
use dad_venue::{
    Accounts, Address, Candidate, Clock, Decline, Info, Leg, LegReq, Mode, Named, Pair, Pool,
    Query, Quoted, Refusal, Registry, Role, Row, Venue, Walk,
};

use crate::api::kit::*;
use crate::bound::SYSVAR_OWNER;
use crate::{Index, IndexSettings};

/// The kit's pools of vaults, each trading a third mint too, [`third`],
/// against its quote: the account's second pair.
struct Three;

static THREE: Three = Three;

fn third() -> Address {
    mint(3)
}

/// The second pair: the kit's own pool, its base called the third mint.
struct Second {
    inner: Arc<dyn Pool>,
}

impl Second {
    /// The kit's mint for `mint`.
    fn inner(&self, mint: &Address) -> Address {
        match *mint == third() {
            true => self.inner.pair().base.mint,
            false => *mint,
        }
    }
}

impl Pool for Second {
    fn info(&self) -> &'static Info {
        self.inner.info()
    }
    fn key(&self) -> Address {
        self.inner.key()
    }
    fn pair(&self) -> Pair {
        let mut pair = self.inner.pair();
        pair.base.mint = third();
        pair
    }
    fn reads(&self, input: &Address, walk: Walk, accounts: &dyn Accounts) -> Vec<Address> {
        let mut reads = self.inner.reads(&self.inner(input), walk, accounts);
        reads.push(third());
        reads
    }
    fn quote(&self, q: &Query<'_>) -> Result<Quoted, Refusal> {
        let input = self.inner(&q.input);
        self.inner.quote(&Query { input, ..*q })
    }
    fn at_spot(&self, q: &Query<'_>) -> Result<u64, Refusal> {
        let input = self.inner(&q.input);
        self.inner.at_spot(&Query { input, ..*q })
    }
    fn leg(&self, req: &LegReq, accounts: &dyn Accounts, clock: &Clock) -> Result<Leg, Decline> {
        self.inner.leg(req, accounts, clock)
    }
}

impl Venue for Three {
    fn info(&self) -> &'static Info {
        KIT_VAULTS.info()
    }
    fn names(&self, role: Role, data: &[u8]) -> Option<Named> {
        KIT_VAULTS.names(role, data)
    }
    fn pairs(&self, _data: &[u8]) -> u16 {
        2
    }
    fn names_pair(&self, role: Role, data: &[u8], pair: u16) -> Option<Named> {
        let mut named = self.names(role, data)?;
        if pair == 1 {
            named.mints[0] = third();
        }
        Some(named)
    }
    fn open(&self, at: &Candidate, accounts: &dyn Accounts) -> Result<Arc<dyn Pool>, Refusal> {
        let inner = KIT_VAULTS.open(at, accounts)?;
        Ok(match at.pair {
            0 => inner,
            _ => Arc::new(Second { inner }),
        })
    }
    fn row(&self) -> Row {
        KIT_VAULTS.row()
    }
}

/// A build that takes every route.
struct Builds;

impl Buildable for Builds {
    fn shape(&self, _routes: &[Route], _ask: &Ask) -> Result<Shape, &'static str> {
        Ok(Shape {
            keys: 20,
            compute_units: 100_000,
            loaded_bytes: 10_000,
            wire_bytes: 600,
            spend: None,
        })
    }
}

/// The search's answer for a thousand atoms of `input`.
#[expect(clippy::result_large_err, reason = "the search's own answer")]
fn quote(index: &Index, input: Address, output: Address) -> Result<Answer, NoAnswer> {
    let ask = Ask {
        input,
        output,
        amount: 1_000,
        mode: Mode::ExactIn,
        slippage_bps: 50,
        max_steps: 3,
        venues: VenueSet::ALL,
        split: false,
        deposit: None,
        reserve_keys: 0,
        limits: Limits::DEFAULT,
        work: 1_024,
        until: None,
        sample_deep: false,
    };
    route::quote(index, &Builds, &ask, None, &mut Scratch::new())
}

/// The pools listed between two mints.
fn between(index: &Index, a: Address, b: Address) -> Vec<Address> {
    let (Some(a), Some(b)) = (index.mint(&a), index.mint(&b)) else {
        return Vec::new();
    };
    let mut edges = Edges::new();
    index.pair(a, b, &mut edges);
    edges
        .iter()
        .map(|e| index.pool(e.pool).unwrap().held().key)
        .collect()
}

/// The account of both pairs, a chain that holds it, and the keys it is
/// made of: the base, the quote, the third mint, the clock.
fn three() -> (VaultsSpec, Chain, Vec<Address>) {
    let spec = VaultsSpec::new(
        pool_key(1),
        mint(1),
        mint(2),
        [1_000_000_000, 1_000_000_000],
    );
    let mut chain = Chain::new();
    let mut clock = vec![0u8; 40];
    clock[..8].copy_from_slice(&CLOCK.slot.to_le_bytes());
    clock[16..24].copy_from_slice(&CLOCK.epoch.to_le_bytes());
    clock[32..40].copy_from_slice(&CLOCK.unix_timestamp.to_le_bytes());
    chain.put(CLOCK_SYSVAR, account(SYSVAR_OWNER, clock, 1));
    spec.put(&mut chain);
    let like = account_of(&chain, &spec.state.base);
    chain.put(third(), like);
    let mut all = accounts_of(&spec);
    all.extend([third(), CLOCK_SYSVAR]);
    (spec, chain, all)
}

/// **Each pair of an account is listed and quoted, both in the list of
/// the mint they share; they go when the account does, and come back with
/// it.**
#[test]
fn the_pairs_of_an_account_come_and_go_together() {
    let registry = Arc::new(Registry::new([&THREE as &'static dyn Venue]).unwrap());
    let (store, index, _) = parts_of(&IndexSettings::default(), None, registry);
    let mut w = store.writer().unwrap();
    let mut f = index.follower().unwrap();
    let (a, b, c) = (mint(1), mint(2), third());
    let (spec, mut chain, all) = three();
    feed(&mut w, &mut f, &chain, &all, 10);
    let listed = |index: &Index| {
        let mut edges = Edges::new();
        if let Some(b) = index.mint(&b) {
            index.edges(b, &mut edges);
        }
        (
            between(index, a, b).len(),
            between(index, b, c).len(),
            edges.len(),
        )
    };
    assert_eq!(listed(&index), (1, 1, 2));
    assert_eq!(quote(&index, a, b).unwrap().routes[0].steps.len(), 1);
    assert_eq!(quote(&index, c, b).unwrap().routes[0].steps.len(), 1);

    let account = account_of(&chain, &spec.key);
    chain.gone(spec.key);
    feed(&mut w, &mut f, &chain, &[spec.key], 11);
    assert_eq!(listed(&index), (0, 0, 0));
    chain.put(spec.key, account);
    feed(&mut w, &mut f, &chain, &[spec.key], 12);
    assert_eq!(listed(&index), (1, 1, 2));

    // The store lets the unit of one go: both leave, each place free, and
    // a write brings both back.
    let one = *graph(&f).pool_ids.get(&spec.key).unwrap();
    f.forget(
        &store,
        Evicted {
            unit: UnitId(one.0),
            key: spec.key,
            class: Class::Own,
            age: 0,
        },
    );
    f.boundary(&mut w);
    assert_eq!(listed(&index), (0, 0, 0));
    assert!(graph(&f).pool_ids.len() == 0 && graph(&f).siblings.is_empty());
    assert_eq!(graph(&f).free.len(), 2);
    feed(&mut w, &mut f, &chain, &all, 13);
    assert_eq!(listed(&index), (1, 1, 2));
}

/// **The state before a trade is of the pair it traded**: the one the mints
/// its swap moved are of, whatever else its transaction shows. Without them
/// a transaction that shows all three mints says no pair, and the first is
/// given.
///
/// Red (the mints not read): the first pair's state for both trades.
#[test]
fn the_state_before_is_of_the_pair_a_trade_moved() {
    let registry = Arc::new(Registry::new([&THREE as &'static dyn Venue]).unwrap());
    let (store, index, _) = parts_of(&IndexSettings::default(), None, registry);
    index.keep_befores(1);
    let mut w = store.writer().unwrap();
    let mut f = index.follower().unwrap();
    let (a, b, c) = (mint(1), mint(2), third());
    let (spec, chain, all) = three();
    feed(&mut w, &mut f, &chain, &all, 10);
    let mut trade = |reserves: [u64; 2], slot: u64| {
        let mut chain = Chain::new();
        VaultsSpec { reserves, ..spec }.put(&mut chain);
        w.slot(&SlotSeen {
            slot,
            parent: None,
            status: SlotStatus::Processed,
        });
        for key in [spec.state.base_vault, spec.state.quote_vault] {
            let mut write = write(key, &account_of(&chain, &key), slot);
            write.cause = Some([slot as u8; 8]);
            let role = f.role(&write);
            let put = w.put(write.clone(), role, Origin::Feed);
            f.written(&mut w, &put, &write);
        }
        f.boundary(&mut w);
    };
    trade([1_000_000_000, 1_001_000_000], 20);
    trade([1_001_000_000, 1_000_000_000], 30);
    let shown = [a, b, c].map(|mint| BalanceWrite {
        account: pool_key(9),
        mint,
        wallet: pool_key(8),
        token_program: TOKEN_PROGRAM,
        amount: 1,
        before: Some(2),
        slot: 30,
        tx_index: 0,
    });
    for (traded, base) in [
        (vec![a, b], a),
        (vec![b, c], c),
        (vec![], a),
        (vec![a, c], a),
    ] {
        let found = index
            .before_shown(&spec.key, 30, [30; 8], &shown, &traded, &|_, _| None)
            .unwrap();
        assert_eq!(found.pool().pair().base.mint, base, "{traded:?}");
    }
}

/// **No route crosses two pairs of one account**: the second swap would
/// meet what the first left. With another pool of the same pair, the route
/// is through that one.
#[test]
fn no_route_crosses_two_pairs_of_one_account() {
    let registry = Arc::new(Registry::new([&THREE as &'static dyn Venue]).unwrap());
    let (store, index, _) = parts_of(&IndexSettings::default(), None, registry);
    let mut w = store.writer().unwrap();
    let mut f = index.follower().unwrap();
    let (a, b, c) = (mint(1), mint(2), third());
    let (_, mut chain, all) = three();
    feed(&mut w, &mut f, &chain, &all, 10);
    assert!(quote(&index, a, c).is_err());

    let other = VaultsSpec::new(pool_key(2), mint(4), b, [1_000_000_000, 1_000_000_000]);
    other.put(&mut chain);
    feed(&mut w, &mut f, &chain, &accounts_of(&other), 11);
    let answer = quote(&index, a, c).unwrap();
    let steps = &answer.routes[0].steps;
    assert_eq!(steps.len(), 2);
    assert_ne!(steps[0].pool, steps[1].pool);
}
