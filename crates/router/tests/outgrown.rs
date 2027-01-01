//! **An account a pool reads that changes length is not let go quiet.**
//! A program that makes its account longer writes bytes no watch of the
//! module claims: the feed is still asked for them, the pool is priced on
//! them or refused, and readiness names the account.
//!
//! The kit's modules read exact lengths, so a pool of theirs is refused.

mod world;

use std::sync::{Arc, LazyLock};
use std::time::{Duration, Instant};

use dad_api::Warning;
use dad_router::{Extras, Module, Router};
use dad_search::market::Market;
use dad_source::{Abilities, Read, SlotStatus};
use dad_testkit::accounts::{address, Chain, Mint};
use dad_testkit::feed::Script;
use dad_testkit::vaults::VaultsSpec;
use dad_testkit::walk::{array_of, WalkSpec};
use dad_testkit::KIT_VAULTS;
use dad_token::address::{CLOCK_SYSVAR, RENT_SYSVAR};
use dad_venue::{
    Accounts, Address, Candidate, Held, Info, Mode, Named, Pool, Query, Refusal, Role, Row, Venue,
    Walk, Watch,
};
use world::*;

/// Whether a pool of `key` is listed for the pair and quotes.
fn prices(router: &Router, key: Address, input: Address, output: Address) -> bool {
    let index = router.index();
    let (Some(a), Some(b), Some(clock)) = (index.mint(&input), index.mint(&output), index.clock())
    else {
        return false;
    };
    let mut edges = dad_search::market::Edges::new();
    index.pair(a, b, &mut edges);
    edges.iter().any(|e| {
        index.pool(e.pool).is_some_and(|pin| {
            let held = dad_search::market::Pinned::held(&pin);
            held.key == key
                && held
                    .pool
                    .quote(&Query {
                        accounts: held.accounts,
                        clock: &clock,
                        input,
                        amount: 1_000,
                        mode: Mode::ExactIn,
                        walk: Walk::WIDEST,
                    })
                    .is_ok()
        })
    })
}

/// The kit's vaults venue as one whose accounts have no first bytes of
/// their own: a pool is told by its length, and a second watch follows
/// whatever else its program owns.
struct Untagged;

static UNTAGGED: LazyLock<Info> = LazyLock::new(|| {
    let kit = KIT_VAULTS.info();
    let owner = kit.program;
    let watch = |role, len| Watch {
        owner,
        role,
        prefix: &[],
        len,
    };
    let pool = kit.watch.iter().find(|w| w.role == Role::Pool);
    let len = pool.and_then(|w| w.len);
    Info {
        watch: Box::leak(Box::new([watch(Role::Pool, len), watch(Role::Other, None)])),
        ..*kit
    }
});

impl Venue for Untagged {
    fn info(&self) -> &'static Info {
        &UNTAGGED
    }
    fn names(&self, role: Role, data: &[u8]) -> Option<Named> {
        KIT_VAULTS.names(role, data)
    }
    fn open(&self, at: &Candidate, accounts: &dyn Accounts) -> Result<Arc<dyn Pool>, Refusal> {
        KIT_VAULTS.open(at, accounts)
    }
    fn row(&self) -> Row {
        KIT_VAULTS.row()
    }
}

/// A router whose feed writes `chain`, then `grown` made longer by a word
/// at a later slot; then `last`, left out till then. The node holds what
/// the feed wrote last.
fn after(
    modules: Vec<Module>,
    chain: &Chain,
    grown: Address,
    last: Option<Address>,
) -> (Router, Vec<Read>) {
    let mut chain = chain.clone();
    chain
        .put(SOL, Mint::spl(9).account())
        .put(USD, Mint::spl(6).account());
    let Held::Present(mut longer) = Accounts::get(&chain, &grown) else {
        panic!("the account is on the chain");
    };
    longer.data = [&longer.data[..], &[1; 8]].concat().into();
    let mut first = chain.clone();
    if let Some(last) = last {
        first.forget(&last);
    }
    let mut script = Script::new(Abilities {
        transactions: true,
        ..Abilities::baseline()
    })
    .chain(&first, 11)
    .write(CLOCK_SYSVAR, &clock(12), 12)
    .write(RENT_SYSVAR, &rent(), 12)
    .slot(12, Some(11), SlotStatus::Processed)
    .write(grown, &longer, 13)
    .slot(13, Some(12), SlotStatus::Processed);
    if let Some(key) = last {
        let Held::Present(account) = Accounts::get(&chain, &key) else {
            panic!("the account is on the chain");
        };
        script = script
            .write(key, &account, 14)
            .slot(14, Some(13), SlotStatus::Processed);
    }
    // What a pool wants once opened came before it was: read again, as
    // the router's repairs do. The grown account is left to the feed.
    let reads = chain
        .iter()
        .filter(|(key, _)| **key != grown)
        .map(|(key, held)| Read {
            key: *key,
            slot: 12,
            account: Some(held.clone()),
        })
        .collect();
    chain
        .put(grown, longer)
        .put(CLOCK_SYSVAR, clock(NODE_SLOT))
        .put(RENT_SYSVAR, rent());
    let node = Node::new(chain, &modules);
    let router = Router::start(
        modules,
        settings(),
        vec![Box::new(script)],
        Arc::clone(&node) as Arc<dyn dad_source::Reader>,
        None,
        Extras::default(),
    )
    .expect("the router starts");
    (router, reads)
}

/// Waits until `until`, `reads` read again at each look.
fn wait(router: &Router, reads: &[Read], until: impl Fn(&Router) -> bool) -> bool {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !until(router) {
        if Instant::now() > deadline {
            return false;
        }
        router.post_reads(reads.to_vec());
        std::thread::sleep(Duration::from_millis(20));
    }
    true
}

/// What readiness says of the accounts that changed length.
fn outgrown(router: &Router) -> Vec<(Option<String>, String)> {
    let view = router.ready();
    let said = view.warnings.iter();
    said.filter(|w| w.code == Warning::Outgrown)
        .map(|w| (w.name.as_deref().map(str::to_string), w.detail.clone()))
        .collect()
}

/// **A pool whose own account grew leaves the routes, and is named**; the
/// other pool of its venue stays, and is not. Red (the feed asked for the
/// length alone): the pool answers from the bytes before, and nothing
/// says so.
#[test]
fn a_pool_whose_account_grew_leaves_the_routes_and_is_named() {
    let (grown, stays) = (address("grown pool"), address("same pool"));
    let mut chain = Chain::new();
    for key in [grown, stays] {
        VaultsSpec::new(key, SOL, USD, [1 << 40, 1 << 40]).put(&mut chain);
    }
    let (router, reads) = after(kit(), &chain, grown, None);
    assert!(wait(&router, &reads, |r| prices(r, stays, SOL, USD)));
    assert!(
        wait(&router, &reads, |r| !outgrown(r).is_empty()
            && !prices(r, grown, SOL, USD)),
        "named: {:?}, still priced: {}",
        outgrown(&router),
        prices(&router, grown, SOL, USD)
    );
    assert!(prices(&router, stays, SOL, USD));
    assert_eq!(
        outgrown(&router),
        [(
            Some("KitVaults".to_string()),
            format!("{grown} of the pool {grown} is 211 bytes long, read at 203")
        )]
    );
    router.stop();
}

/// A pool that walks, one of its arrays grown: before the pool is written,
/// or after.
fn walks_a_grown_array(name: &str, before: bool) {
    let pool = address(name);
    let spec = WalkSpec::new(pool, SOL, USD);
    let array = array_of(&pool, spec.state.active_array()).expect("an address");
    let mut chain = Chain::new();
    spec.put(&mut chain);
    let (router, reads) = after(kit(), &chain, array, before.then_some(pool));
    assert!(
        wait(&router, &reads, |r| !outgrown(r).is_empty()
            && !prices(r, pool, SOL, USD)),
        "named: {:?}, still priced: {}",
        outgrown(&router),
        prices(&router, pool, SOL, USD)
    );
    assert_eq!(
        outgrown(&router),
        [(
            Some("KitWalk".to_string()),
            format!("{array} of the pool {pool} is 180 bytes long, read at 172")
        )]
    );
    router.stop();
}

/// **A pool that reads an account that grew is priced on it no more**, and
/// the warning names both. Red: it answers from the array before.
#[test]
fn a_pool_that_reads_an_account_that_grew_is_named() {
    walks_a_grown_array("walk with a grown array", false);
}

/// **An account that grew before a pool read it is named once one does.**
/// Red (looked at when written alone): the pool is refused, and nothing
/// says why.
#[test]
fn an_account_that_grew_before_its_pool_came_is_named() {
    walks_a_grown_array("walk after its grown array", true);
}

/// **A pool told by its length alone is named too**, where another watch of
/// its venue claims it at any length. Red (a claimed account is not looked
/// at): the pool leaves the routes and nothing says why.
#[test]
fn a_pool_another_watch_claims_once_it_grew_is_named() {
    let pool = address("untagged pool");
    let mut chain = Chain::new();
    VaultsSpec::new(pool, SOL, USD, [1 << 40, 1 << 40]).put(&mut chain);
    let (router, reads) = after(vec![Module::new(&Untagged)], &chain, pool, None);
    assert!(
        wait(&router, &reads, |r| !outgrown(r).is_empty()),
        "still priced: {}",
        prices(&router, pool, SOL, USD)
    );
    assert!(!prices(&router, pool, SOL, USD));
    assert_eq!(
        outgrown(&router)[0].1,
        format!("{pool} of the pool {pool} is 211 bytes long, read at 203")
    );
    router.stop();
}
