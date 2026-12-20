//! **Venue 13 meets the module contract**, as a module of a build outside
//! the repository is held to it: the contract's own checks, run from
//! outside its crate, on a pool of the made-up venue.

use dad_router::Tap;
use dad_seam::thirteen::{self, PoolState, Signatures, Thirteen, RATES_PROGRAM, TAP_BOUND};
use dad_source::TxSeen;
use dad_testkit::accounts::{account, address, token_account, Chain, Mint};
use dad_testkit::{exact_in, CLOCK};
use dad_token::address::{TOKEN_PROGRAM, WRAPPED_SOL_MINT as SOL};
use dad_venue::{check, Candidate, Mode, Query, Refusal, Registry, Venue, Walk};

const COIN: dad_venue::Address = address("seam contract coin");
const POOL: dad_venue::Address = address("seam contract pool");
const RATE: dad_venue::Address = address("seam contract rate");

/// A pool of the coin against SOL at 3 / 2 atoms of SOL an atom of the
/// coin, at 40 bps, holding `held` of each.
fn chain(held: [u64; 2]) -> Chain {
    let state = PoolState::new(&POOL, COIN, SOL, RATE, 40);
    let mut chain = Chain::new();
    chain
        .put(SOL, Mint::spl(9).account())
        .put(COIN, Mint::spl(6).account())
        .put(POOL, account(thirteen::PROGRAM, state.bytes(), 2_000_000))
        .put(
            RATE,
            account(RATES_PROGRAM, thirteen::rate_bytes(3, 2), 1_000_000),
        )
        .put(
            state.base_vault,
            token_account(&COIN, &POOL, held[0], &TOKEN_PROGRAM),
        )
        .put(
            state.quote_vault,
            token_account(&SOL, &POOL, held[1], &TOKEN_PROGRAM),
        );
    chain
}

/// **The descriptor, the bytes and the spot rate** hold on a pool of the
/// venue, both ways: what its quotes and its legs do is what its
/// descriptor says.
#[test]
fn venue_thirteen_passes_the_contracts_checks() {
    let chain = chain([1_000_000_000_000, 1_000_000_000_000]);
    let venue = Thirteen::made();
    let pool = venue
        .open(&Candidate::account(POOL), &chain)
        .expect("the pool opens");
    let trader = address("seam contract trader");
    let another = address("seam contract another");
    for (input, amount) in [(SOL, 1_000_000_000), (COIN, 5_000_000)] {
        let req = exact_in(&*pool, &chain, &CLOCK, input, amount, trader).expect("a quote");
        check::descriptor(venue, &*pool, &req, &another, &chain, &CLOCK)
            .unwrap_or_else(|e| panic!("{e}"));
        let ladder = [1, 7, 1_000, 123_456, 10_000_000, 1_000_000_000];
        let held = check::spot(&*pool, &input, &ladder, Walk::WIDEST, &chain, &CLOCK)
            .unwrap_or_else(|e| panic!("{e}"));
        assert!(held.quoted > 0, "{held:?}");
    }
}

/// **A quote is what the made-up program pays**: the fee rounded up out
/// of the input, the rest at the rate rounded down; no more than the
/// output's vault holds; no pinned output.
#[test]
fn a_quote_is_the_rate_less_the_fee_and_no_more_than_the_vault() {
    let chain = chain([1_000_000, 1_000_000]);
    let venue = Thirteen::made();
    let pool = venue
        .open(&Candidate::account(POOL), &chain)
        .expect("the pool opens");
    let ask = |input, amount, mode| {
        pool.quote(&Query {
            accounts: &chain,
            clock: &CLOCK,
            input,
            amount,
            mode,
            walk: Walk::WIDEST,
        })
    };
    // 1,001 of SOL: a fee of ⌈1,001 · 40 / 10⁴⌉ = 5, then 996 · 2 / 3.
    let q = ask(SOL, 1_001, Mode::ExactIn).expect("a quote");
    assert_eq!((q.amount, q.fee_amount, q.fee_mint), (664, 5, SOL));
    // 1,001 of the coin: the same fee, then 996 · 3 / 2.
    assert_eq!(ask(COIN, 1_001, Mode::ExactIn).map(|q| q.amount), Ok(1_494));
    // Past what the vault of SOL holds.
    assert_eq!(ask(COIN, 700_000, Mode::ExactIn), Err(Refusal::NoDepth));
    assert!(matches!(
        ask(SOL, 1_001, Mode::ExactOut),
        Err(Refusal::Unsupported(_))
    ));
}

/// **A build registers the venue beside every public module and the
/// kit's**: its number, its program and its spellings are its own.
#[test]
fn the_venue_registers_beside_every_public_module() {
    let venues = dad_modules::public()
        .iter()
        .map(|m| m.venue())
        .chain([
            &dad_testkit::KIT_CURVE as &dyn Venue,
            &dad_testkit::KIT_VAULTS,
            &dad_testkit::KIT_WALK,
            Thirteen::made(),
        ])
        .collect::<Vec<_>>();
    let registry = Registry::new(venues).expect("one build");
    let venue = registry.by_name("Seam Thirteen").expect("by its label");
    assert!(venue.info().id.is_private(), "{}", venue.info().id);
    assert!(registry.by_program(&thirteen::PROGRAM).is_some());
}

/// A transaction whose signature is the number `n`.
fn signed(n: u32) -> TxSeen {
    let mut signature = [0u8; 64];
    signature[..4].copy_from_slice(&n.to_le_bytes());
    TxSeen {
        signature,
        slot: u64::from(n),
        index: 0,
        ok: true,
        keys: vec![thirteen::PROGRAM],
        writable: vec![false],
        signers: None,
        instructions: Vec::new(),
        balances: Vec::new(),
    }
}

/// **The tap past its bound**: told of 1,500 transactions, it holds them
/// all until it is told to shrink; told to shrink to its bound, it keeps
/// the 1,024 newest in their order, forgets the 476 oldest, says so in its
/// report (entries, bytes at the bound, evictions and their bytes), and
/// lets go of the memory the forgotten held.
#[test]
fn the_tap_forgets_its_oldest_down_to_its_bound() {
    let tap = Signatures::new();
    let first = tap.report();
    assert_eq!((first.bound, first.entries, first.bytes), (TAP_BOUND, 0, 0));
    for n in 0..1_500 {
        tap.transaction(&signed(n));
    }
    let full = tap.report();
    assert_eq!((full.entries, full.bytes), (1_500, 1_500 * 64));
    tap.shrink(TAP_BOUND);
    let kept = tap.signatures();
    let newest: Vec<[u8; 64]> = (476..1_500).map(|n| signed(n).signature).collect();
    assert_eq!(kept.len(), 1_024);
    assert!(kept == newest, "the newest 1,024 are not the ones kept");
    let r = tap.report();
    assert_eq!(
        (r.entries, r.bytes, r.evicted, r.evicted_bytes, r.refused),
        (1_024, TAP_BOUND, 476, 476 * 64, 0)
    );
    assert!(tap.capacity() < 1_500, "{} kept room", tap.capacity());
    // Under its bound, a shrink forgets nothing.
    tap.shrink(TAP_BOUND);
    assert_eq!(tap.report().evicted, 476);
}
