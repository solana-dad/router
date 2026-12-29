//! **A pool made in a hole of the feed**: a coin was looked for in full
//! before it, and a pool the coin derives read not on chain; the chain made
//! that pool in the hole. Until the hole is repaired, no request is told
//! there is no route on an absence read before it; one that has a route is
//! answered on it as before.

use dad_api::codes::Reason;
use dad_api::Code;
use dad_search::guard::Limits;
use dad_search::market::{Looked, Market, Status};
use dad_search::route::{Answer, Ask, NoAnswer, Scratch, VenueSet};
use dad_source::{Event, Why};
use dad_testkit::accounts::Chain;
use dad_testkit::vaults::VaultsSpec;
use dad_token::address::WRAPPED_SOL_MINT as SOL;
use dad_venue::{Address, Mode};

use super::node::{hand, Hands};
use super::stream::block_on;
use super::*;

/// A pool to be read again: nothing said of the exchange.
const STALE: (u16, Reason) = (422, Reason::Word("stale"));

/// What the quotes ask: a thousandth of a SOL for the coin.
fn ask() -> Ask {
    Ask {
        input: SOL,
        output: coin(9),
        amount: 1_000_000,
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
    }
}

/// The pool the coin derives, made in the hole: 2.2 coins a SOL.
fn made() -> VaultsSpec {
    VaultsSpec::canonical(coin(9), [2_200_000_000, 1_000_000_000])
}

/// A pool of the coin no venue derives: 2 coins a SOL.
fn less() -> VaultsSpec {
    VaultsSpec::new(
        Address::new_from_array([0x62; 32]),
        coin(9),
        SOL,
        [2_000_000_000, 1_000_000_000],
    )
}

/// The accounts of `spec` written at `slot`, its own first: the store
/// admits a vault once a pool wants it.
fn written(spec: &VaultsSpec, slot: u64) -> Vec<Event> {
    let mut chain = Chain::new();
    spec.put(&mut chain);
    let mut accounts: Vec<_> = chain.iter().map(|(k, a)| (*k, a.clone())).collect();
    accounts.sort_by_key(|(k, _)| *k != spec.key);
    accounts.iter().map(|(k, a)| write(*k, a, slot)).collect()
}

/// A router whose coin was looked for in full on a healthy feed, `held`
/// its pool where one is given, and what it answered then.
fn looked_for(held: Option<&VaultsSpec>) -> (Router, Hands, Result<Answer, NoAnswer>) {
    let (feed, hands) = hand(abilities());
    let router = start(Box::new(feed), hands.node.clone(), settings());
    let mut before = genesis();
    if let Some(spec) = held {
        before.extend(written(spec, FIRST));
    }
    before.extend(slots(FIRST + 1, FIRST + 10, |_| Vec::new()));
    hands.all(before);
    settles(&router, &hands.node, 30);
    if let Some(spec) = held {
        let trades = |r: &Router| {
            let pools = r.index().census().pools;
            pools
                .iter()
                .any(|p| p.key == spec.key && p.status == Status::Trades)
        };
        assert!(within(60, || trades(&router)), "the coin's pool trades");
    }
    let whole = || {
        let _ = block_on(router.quote_cold(&ask()));
        router.index().looked(&coin(9)) == Looked::Complete
    };
    assert!(within(60, whole), "the coin looked for in full");
    let answer = block_on(router.quote_cold(&ask()));
    (router, hands, answer)
}

/// Ten slots the feed never brings, `lost` written in them, and `kept`
/// written again after them; the hole's repair runs and cannot end.
fn hole(router: &Router, hands: &Hands, lost: Option<&VaultsSpec>, kept: Option<&VaultsSpec>) {
    hands.node.fail_background(true);
    hands.say(Event::Closed(Why::Ended));
    let lost = lost.map_or_else(Vec::new, |spec| written(spec, FIRST + 12));
    for e in lost
        .into_iter()
        .chain(slots(FIRST + 11, FIRST + 20, |_| Vec::new()))
    {
        hands.lose(e);
    }
    hands.say(opened(2, None));
    let mut after = kept.map_or_else(Vec::new, |spec| written(spec, FIRST + 21));
    after.extend(slots(FIRST + 21, FIRST + 30, |_| Vec::new()));
    hands.all(after);
    let repairing = |r: &Router| {
        let fresh = kept.is_none_or(|spec| {
            let vault = r.store().get(&spec.state.base_vault);
            matches!(vault, Got::Present(_, slot, _) if slot > FIRST + 20)
        });
        fresh && r.store().head() == FIRST + 30 && r.index().gate_up()
    };
    assert!(within(60, || repairing(router)), "the repair runs");
}

/// The wire's word for why there is no answer, and its status.
fn refused(answer: &Result<Answer, NoAnswer>) -> Option<(u16, Reason)> {
    let code = Code::of_answer(answer.as_ref().err()?);
    Some((code.status(), code.reason()))
}

fn pool_of(answer: &Result<Answer, NoAnswer>) -> Option<Address> {
    Some(answer.as_ref().ok()?.routes[0].steps[0].pool)
}

/// **A coin whose first pool was made in the hole is not told "no
/// route"**: with the node failing it is refused `stale`, from memory as
/// by the request that may read; once the node answers, the request reads
/// the pool and is answered on it. Red without it: 404 `no_route`.
#[test]
fn a_coins_first_pool_made_in_a_hole_is_read_or_refused_and_never_no_route() {
    let (router, hands, before) = looked_for(None);
    assert!(matches!(before, Err(NoAnswer::NoRoute)), "{before:?}");
    let made = made();
    hole(&router, &hands, Some(&made), None);

    let memory = router.quote(&ask(), &mut Scratch::new());
    assert_eq!(refused(&memory), Some(STALE), "{memory:?}");
    hands.node.fail_next(u32::MAX);
    let down = block_on(router.quote_cold(&ask()));
    assert_eq!(refused(&down), Some(STALE), "{down:?}");

    hands.node.fail_next(0);
    let answer = block_on(router.quote_cold(&ask()));
    assert_eq!(pool_of(&answer), Some(made.key), "{answer:?}");
    assert!(router.store().coverage().repairing(), "the repair runs");
    router.stop();
}

/// **A route is served as it was**: the coin's other pool, written again
/// after the hole, is the answer with the node failing as with it there,
/// and the pool made in the hole is not asked for by the request.
#[test]
fn a_route_is_served_as_it_was_while_a_hole_may_have_made_a_pool() {
    let less = less();
    let (router, hands, before) = looked_for(Some(&less));
    assert_eq!(pool_of(&before), Some(less.key), "{before:?}");
    let made = made();
    hole(&router, &hands, Some(&made), Some(&less));

    let asked = hands.node.asked_of(&made.key);
    let memory = router.quote(&ask(), &mut Scratch::new());
    assert_eq!(pool_of(&memory), Some(less.key), "{memory:?}");
    hands.node.fail_next(u32::MAX);
    let down = block_on(router.quote_cold(&ask()));
    assert_eq!(pool_of(&down), Some(less.key), "{down:?}");
    hands.node.fail_next(0);
    let answer = block_on(router.quote_cold(&ask()));
    assert_eq!(pool_of(&answer), Some(less.key), "{answer:?}");
    assert_eq!(hands.node.asked_of(&made.key), asked, "asked for");
    assert!(router.store().coverage().repairing(), "the repair runs");
    router.stop();
}

/// **No other answer changes.** On a healthy feed a coin looked for in full
/// is read no more. In a hole that made no pool of it, the pools it derives
/// are read once, and there is no route, as before; and where the request's
/// own venues leave those pools out, nothing is read and it is answered as
/// before the hole.
#[test]
fn a_hole_that_made_no_pool_leaves_no_route_and_a_venue_left_out_as_they_were() {
    let (router, hands, before) = looked_for(None);
    assert!(matches!(before, Err(NoAnswer::NoRoute)), "{before:?}");
    let asked = || hands.node.asked_of(&made().key);
    let healthy = asked();
    let again = block_on(router.quote_cold(&ask()));
    assert!(matches!(again, Err(NoAnswer::NoRoute)), "{again:?}");
    assert_eq!(asked(), healthy, "read again on a healthy feed");

    hole(&router, &hands, None, None);
    let none = Ask {
        venues: VenueSet::NONE,
        ..ask()
    };
    let left_out = block_on(router.quote_cold(&none));
    assert!(matches!(left_out, Err(NoAnswer::NoRoute)), "{left_out:?}");
    assert_eq!(asked(), healthy, "read for a request that leaves it out");

    for _ in 0..2 {
        let answer = block_on(router.quote_cold(&ask()));
        assert!(matches!(answer, Err(NoAnswer::NoRoute)), "{answer:?}");
        assert_eq!(asked(), healthy + 1, "read once in the hole");
    }
    assert!(router.store().coverage().repairing(), "the repair runs");
    router.stop();
}
