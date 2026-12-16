//! **Several wallets' swaps of one pair in a bundle, each priced on the
//! pools as the swaps before it leave them** ([`next`]): on a launch curve
//! of the kit, each answer pays what the curve pays at that place, worked
//! out on the curve's own numbers; a route through a pool whose module
//! does not say the pool a swap leaves, and a split, are not priced.

#![forbid(unsafe_code)]

use std::sync::Arc;

use dad_search::guard::Limits;
use dad_search::market::memory::MemoryMarket;
use dad_search::route::{
    next, quote, Answer, Ask, Buildable, Route, Routes, Scratch, Shape, Unchained, Unjudged,
    VenueSet,
};
use dad_testkit::accounts::{address, Chain};
use dad_testkit::curve::{CurveSpec, CurveState};
use dad_testkit::vaults::VaultsSpec;
use dad_testkit::{CLOCK, KIT_CURVE, KIT_VAULTS};
use dad_token::address::WRAPPED_SOL_MINT;
use dad_venue::{Address, Direction, Mode, Registry, Venue};

const E9: u64 = 1_000_000_000;

/// A buy or a sale of several SOL moves a launch curve by a tenth and
/// more: half the price as the impact's limit.
const LIMITS: Limits = Limits {
    impact_bps: 5_000,
    ..Limits::DEFAULT
};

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

fn coin() -> Address {
    address("next coin")
}

fn other() -> Address {
    address("next other")
}

/// The coin's curve at `state`, and a pool of the kit's vaults between
/// two other mints, on one market.
fn market(state: CurveState) -> MemoryMarket {
    let mut chain = Chain::default();
    let curve = CurveSpec {
        coin: coin(),
        state,
    };
    curve.put(&mut chain);
    let vaults = VaultsSpec::new(
        address("next vaults"),
        other(),
        WRAPPED_SOL_MINT,
        [1_000 * E9, 1_000 * E9],
    )
    .fee(30);
    vaults.put(&mut chain);
    let registry = Registry::new([
        &KIT_CURVE as &'static dyn Venue,
        &KIT_VAULTS as &'static dyn Venue,
    ])
    .unwrap();
    let mut market = MemoryMarket::new(&registry, Arc::new(chain));
    market.set_clock(Some(CLOCK));
    market.set_head(100);
    market.open(curve.candidate()).unwrap();
    market.open(vaults.candidate()).unwrap();
    market
}

fn ask(input: Address, output: Address, amount: u64) -> Ask {
    Ask {
        input,
        output,
        amount,
        mode: Mode::ExactIn,
        slippage_bps: 500,
        max_steps: 1,
        venues: VenueSet::ALL,
        split: false,
        deposit: None,
        reserve_keys: 0,
        limits: LIMITS,
        work: 4_096,
        until: None,
        sample_deep: false,
    }
}

fn served(m: &MemoryMarket, asked: &Ask) -> Answer {
    quote(m, &Builds, asked, None, &mut Scratch::new()).unwrap()
}

/// What the curve pays each swap of `amounts` in turn, from `state`.
fn paid(mut state: CurveState, direction: Direction, amounts: &[u64]) -> Vec<u64> {
    amounts
        .iter()
        .map(|&amount| {
            let swapped = state.swap(direction, amount, Mode::ExactIn).unwrap();
            state = swapped.after;
            swapped.amount
        })
        .collect()
}

#[test]
fn each_buy_is_paid_what_the_curve_pays_at_its_place() {
    let m = market(CurveState::LAUNCH);
    let amounts = [E9, 2 * E9, E9 / 2, 3 * E9];
    let first = served(&m, &ask(WRAPPED_SOL_MINT, coin(), amounts[0]));
    let answers = next(&m, &first.routes, &amounts[1..], LIMITS).unwrap();
    let truth = paid(CurveState::LAUNCH, Direction::Buy, &amounts);
    assert_eq!(first.amount_out, truth[0]);
    for (at, judged) in answers.iter().enumerate() {
        assert_eq!(judged.amount_in, amounts[at + 1], "{at}");
        assert_eq!(judged.amount_out, truth[at + 1], "{at}");
        let step = &judged.routes[0].steps[0];
        assert_eq!(
            (step.amount_in, step.amount_out),
            (amounts[at + 1], truth[at + 1])
        );
        // Priced on the curve as it is held, each would be quoted more
        // than it gets.
        let alone = served(&m, &ask(WRAPPED_SOL_MINT, coin(), amounts[at + 1]));
        assert!(alone.amount_out > judged.amount_out, "{at}");
    }
    // Nothing moved on the market itself.
    assert_eq!(
        served(&m, &ask(WRAPPED_SOL_MINT, coin(), amounts[0])),
        first
    );
}

#[test]
fn each_sale_is_paid_what_the_curve_pays_at_its_place() {
    let bought = CurveState::LAUNCH
        .swap(Direction::Buy, 20 * E9, Mode::ExactIn)
        .unwrap();
    let m = market(bought.after);
    let tokens = bought.amount / 10;
    let amounts = [tokens, 2 * tokens, tokens / 3];
    let first = served(&m, &ask(coin(), WRAPPED_SOL_MINT, amounts[0]));
    let answers = next(&m, &first.routes, &amounts[1..], LIMITS).unwrap();
    let truth = paid(bought.after, Direction::Sell, &amounts);
    assert_eq!(first.amount_out, truth[0]);
    let outs: Vec<u64> = answers.iter().map(|judged| judged.amount_out).collect();
    assert_eq!(outs, truth[1..]);
}

#[test]
fn a_buy_past_the_last_token_is_refused_at_its_place() {
    let m = market(CurveState::LAUNCH);
    // The curve sells its last token for about 100 SOL: the buy of 10 SOL
    // that would take more than is left is the one refused.
    let amounts = [10 * E9; 12];
    let mut state = CurveState::LAUNCH;
    let past = amounts
        .iter()
        .position(
            |&amount| match state.swap(Direction::Buy, amount, Mode::ExactIn) {
                Ok(swapped) => {
                    state = swapped.after;
                    false
                }
                Err(_) => true,
            },
        )
        .unwrap();
    let first = served(&m, &ask(WRAPPED_SOL_MINT, coin(), amounts[0]));
    let refused = next(&m, &first.routes, &amounts[1..], LIMITS).unwrap_err();
    assert!(
        matches!(refused, Unchained::Unjudged { at, why: Unjudged::Refused(_) } if at == past),
        "{past} {refused:?}"
    );
}

#[test]
fn a_pool_that_does_not_say_what_a_swap_leaves_is_not_chained() {
    let m = market(CurveState::LAUNCH);
    let first = served(&m, &ask(WRAPPED_SOL_MINT, other(), E9));
    let refused = next(&m, &first.routes, &[E9], LIMITS).unwrap_err();
    assert!(
        matches!(refused, Unchained::Unmodelled { pool, .. } if pool == address("next vaults"))
    );
}

#[test]
fn a_split_is_not_chained() {
    let m = market(CurveState::LAUNCH);
    let first = served(&m, &ask(WRAPPED_SOL_MINT, coin(), E9));
    let mut two = Routes::new();
    for share_bps in [5_000, 5_000] {
        let _ = two.push(Route {
            share_bps,
            ..first.routes[0]
        });
    }
    assert_eq!(next(&m, &two, &[E9], LIMITS).unwrap_err(), Unchained::Split);
}
