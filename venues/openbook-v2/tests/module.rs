//! The module, from the outside: a registry's view of it, and a market
//! written here byte by byte, held to the contract's checks
//! (`dad_venue::check`), each refusal and decline with its reason, and a book
//! whose bytes are not a tree. The program's own fills are in
//! `conformance/tests/openbook_v2.rs`.

use std::collections::HashMap;
use std::sync::Arc;

use dad_venue::{
    check, Account, Accounts, Address, Candidate, Clock, Decline, Held, Kept, LegReq, Mode, Pool,
    Query, Quoted, Refusal, Registry, Venue, Walk,
};
use dad_venue_openbook_v2::accounts::{
    HEAP_DISC, HEAP_LEN, MARKET_DISC, MARKET_LEN, MAX_EVENTS, SIDE_DISC, SIDE_LEN,
};
use dad_venue_openbook_v2::program::PROGRAM;
use dad_venue_openbook_v2::trade::{BASE_LOTS_AT, QUOTE_LOTS_AT};
use dad_venue_openbook_v2::MODULE;

const fn key(n: u8) -> Address {
    Address::new_from_array([n; 32])
}

const MARKET: Address = key(1);
const BIDS: Address = key(2);
const ASKS: Address = key(3);
const HEAP: Address = key(4);
const BASE: Address = key(5);
const QUOTE: Address = key(6);
const TRADER: Address = key(50);
const OTHER_WALLET: Address = key(51);
const PAYER: Address = key(52);

const BASE_LOT: i64 = 1_000;
const QUOTE_LOT: i64 = 10;
const NOW: i64 = 1_797_778_033;

#[derive(Default, Clone)]
struct Chain(HashMap<Address, Account>);

impl Accounts for Chain {
    fn get(&self, key: &Address) -> Held {
        self.0
            .get(key)
            .map_or(Held::NotHeld, |a| Held::Present(a.clone()))
    }
}

impl Chain {
    /// The account at `key` with `bytes` written at `at`.
    fn with(&self, key: Address, at: usize, bytes: &[u8]) -> Chain {
        let mut chain = self.clone();
        let account = chain.0.get_mut(&key).unwrap();
        let mut data = account.data.to_vec();
        data[at..at + bytes.len()].copy_from_slice(bytes);
        account.data = data.into();
        chain
    }
}

fn write(data: &mut [u8], at: usize, bytes: &[u8]) {
    data[at..at + bytes.len()].copy_from_slice(bytes);
}

/// A side of two orders, best first: an inner node over two leaves.
fn side(bids: bool, orders: [(i64, i64); 2]) -> Vec<u8> {
    let mut data = vec![0; SIDE_LEN];
    write(&mut data, 0, &SIDE_DISC);
    write(&mut data, 8, &0u32.to_le_bytes());
    write(&mut data, 12, &2u32.to_le_bytes());
    data[312] = u8::from(!bids);
    let node = |n: usize| 840 + 88 * n;
    data[node(0)] = 1;
    // The child of the best order: the higher keys of the bids.
    let best = usize::from(bids);
    write(&mut data, node(0) + 24 + 4 * best, &1u32.to_le_bytes());
    write(
        &mut data,
        node(0) + 24 + 4 * (1 - best),
        &2u32.to_le_bytes(),
    );
    for (n, (price, lots)) in orders.into_iter().enumerate() {
        let at = node(n + 1);
        data[at] = 2;
        write(&mut data, at + 16, &price.to_le_bytes());
        write(&mut data, at + 56, &lots.to_le_bytes());
    }
    data
}

/// Bids of 5 lots at 100 and 5 at 90; asks of 5 at 110 and 5 at 120.
fn chain() -> Chain {
    let mut market = vec![0; MARKET_LEN];
    write(&mut market, 0, &MARKET_DISC);
    for (at, key) in [
        (16, key(7)),
        (200, BIDS),
        (232, ASKS),
        (264, HEAP),
        (576, BASE),
        (608, QUOTE),
        (640, key(8)),
        (680, key(9)),
    ] {
        write(&mut market, at, key.as_ref());
    }
    write(&mut market, 448, &QUOTE_LOT.to_le_bytes());
    write(&mut market, 456, &BASE_LOT.to_le_bytes());
    let mut heap = vec![0; HEAP_LEN];
    write(&mut heap, 0, &HEAP_DISC);
    let mut chain = Chain::default();
    for (key, data) in [
        (MARKET, market),
        (BIDS, side(true, [(100, 5), (90, 5)])),
        (ASKS, side(false, [(110, 5), (120, 5)])),
        (HEAP, heap),
    ] {
        chain.0.insert(
            key,
            Account {
                data: data.into(),
                owner: PROGRAM,
                lamports: 1,
            },
        );
    }
    chain
}

fn clock() -> Clock {
    Clock {
        slot: 484_000_000,
        unix_timestamp: NOW,
        epoch: 1_120,
    }
}

fn opened(chain: &Chain) -> Arc<dyn Pool> {
    MODULE.open(&Candidate::account(MARKET), chain).unwrap()
}

fn quote(chain: &Chain, input: Address, amount: u64, mode: Mode) -> Result<Quoted, Refusal> {
    opened(chain).quote(&Query {
        accounts: chain,
        clock: &clock(),
        input,
        amount,
        mode,
        walk: Walk::WIDEST,
    })
}

fn request(input: Address, output: Address, amount_in: u64, amount_out: u64) -> LegReq {
    LegReq {
        trader: TRADER,
        recipient: TRADER,
        payer: PAYER,
        input,
        output,
        amount_in,
        amount_out,
        slippage_bps: 0,
        mode: Mode::ExactIn,
        walk_steps: None,
        walk: Walk::WIDEST,
    }
}

/// A registry takes the module: its number, names and row are valid.
#[test]
fn a_registry_takes_the_module() {
    let registry = Registry::new([&MODULE as &'static dyn Venue]).unwrap();
    assert_eq!(registry.len(), 1);
    MODULE.row().of(MODULE.info()).unwrap();
}

/// What the market's account says before it is opened, what an opened one
/// works out, its spot answer and its legs, held to the contract.
#[test]
fn a_market_holds_the_contracts_checks() {
    let (chain, clock) = (chain(), clock());
    let pool = opened(&chain);
    check::bytes(&MODULE, &*pool, &chain, &clock).unwrap();
    check::worked_out(&*pool, &[1, 1_100, 5_000, 7_000], &chain, &clock).unwrap();
    for (input, output) in [(BASE, QUOTE), (QUOTE, BASE)] {
        check::spot(
            &*pool,
            &input,
            &[1, 1_000, 5_000, 7_000],
            Walk::WIDEST,
            &chain,
            &clock,
        )
        .unwrap();
        let req = request(input, output, 5_000, 1);
        check::descriptor(&MODULE, &*pool, &req, &OTHER_WALLET, &chain, &clock).unwrap();
    }
}

/// **Whole lots, best price first**, and what is under a lot is not spent.
#[test]
fn a_quote_walks_the_book_in_lots() {
    let chain = chain();
    let out = |input, amount| quote(&chain, input, amount, Mode::ExactIn).map(|q| q.amount);
    assert_eq!(out(BASE, 5_000), Ok(5 * 100 * 10));
    assert_eq!(out(BASE, 7_999), Ok((5 * 100 + 2 * 90) * 10));
    assert_eq!(out(BASE, 11_000), Err(Refusal::NoDepth));
    assert_eq!(out(BASE, 999), Err(Refusal::NoDepth));
    assert_eq!(out(QUOTE, 5 * 110 * 10), Ok(5_000));
    assert_eq!(out(QUOTE, (5 * 110 + 120) * 10 + 9), Ok(6_000));
    assert_eq!(out(QUOTE, 1_099), Err(Refusal::NoDepth));
}

/// **A leg names lots and no least output, and says so**: it asks for the
/// `swap` program, for the size of the lots its amount is divided by, and
/// for a source that may keep a part of the input.
#[test]
fn a_leg_names_lots_and_asks_for_the_swap_program() {
    let chain = chain();
    let pool = opened(&chain);
    assert!(pool.requires_swap_program(&BASE, Mode::ExactIn));
    let number = |data: &[u8], at: u16| {
        let at = usize::from(at);
        i64::from_le_bytes(data[at..at + 8].try_into().unwrap())
    };
    let now = clock();
    let asked = |input| Query {
        accounts: &chain,
        clock: &now,
        input,
        amount: 5_000,
        mode: Mode::ExactIn,
        walk: Walk::WIDEST,
    };
    for (input, output, amount, at, lot, lots) in [
        (BASE, QUOTE, 7_999, BASE_LOTS_AT, BASE_LOT, 7),
        (QUOTE, BASE, 6_709, QUOTE_LOTS_AT, QUOTE_LOT, 670),
    ] {
        assert_eq!(pool.keeps_input(&asked(input)), Kept::Lots);
        assert_eq!(pool.amount_in_divisor(&input).unwrap().get(), lot as u64);
        let leg = pool
            .leg(&request(input, output, amount, 1), &chain, &clock())
            .unwrap();
        assert_eq!(leg.amount_in_at, Some(at));
        assert_eq!(number(&leg.swap.data, at), lots);
    }
    assert_eq!(pool.keeps_input(&asked(TRADER)), Kept::Nothing);
    assert_eq!(pool.amount_in_divisor(&TRADER), None);
    for (req, why) in [
        (request(BASE, BASE, 5_000, 1), "the mints"),
        (request(BASE, QUOTE, 11_000, 1), "past the book"),
        (
            LegReq {
                mode: Mode::ExactOut,
                ..request(BASE, QUOTE, 5_000, 1)
            },
            "an exact output",
        ),
    ] {
        let built = pool.leg(&req, &chain, &clock());
        assert!(
            matches!(built, Err(Decline::Layout(_) | Decline::ExactOutShape(_))),
            "{why}: {built:?}"
        );
    }
}

/// What the market says stops a quote, each with its reason.
#[test]
fn a_market_that_does_not_trade_is_refused() {
    let chain = chain();
    let of = |chain: &Chain| quote(chain, BASE, 5_000, Mode::ExactIn);
    assert!(of(&chain.with(MARKET, 48, &NOW.to_le_bytes())).is_ok());
    assert!(matches!(
        of(&chain.with(MARKET, 48, &(NOW - 1).to_le_bytes())),
        Err(Refusal::Inactive(_))
    ));
    for at in [88, 296] {
        assert!(matches!(
            of(&chain.with(MARKET, at, &[7; 32])),
            Err(Refusal::Unsupported(_))
        ));
    }
    let full = |events: u16| of(&chain.with(HEAP, 12, &events.to_le_bytes()));
    assert!(full(MAX_EVENTS - 1).is_ok());
    assert_eq!(full(MAX_EVENTS), Err(Refusal::NoDepth));
    assert!(matches!(
        quote(&chain, BASE, 5_000, Mode::ExactOut),
        Err(Refusal::Unsupported(_))
    ));
    assert!(matches!(
        quote(&chain, BASE, 0, Mode::ExactIn),
        Err(Refusal::Degenerate(_))
    ));
}

/// **A side whose bytes are no tree is refused, and ends**: a node that is
/// its own child, one past the arena, one of no kind, a side of the other
/// name.
#[test]
fn a_book_that_is_no_tree_is_refused() {
    let chain = chain();
    let first = 840 + 24;
    for (what, broken) in [
        ("a loop", chain.with(BIDS, first + 4, &0u32.to_le_bytes())),
        (
            "past the arena",
            chain.with(BIDS, first + 4, &1_024u32.to_le_bytes()),
        ),
        ("no kind", chain.with(BIDS, 840 + 88, &[9])),
        ("the other side", chain.with(BIDS, 312, &[1])),
        ("not a side", chain.with(BIDS, 0, &[0; 8])),
    ] {
        assert!(
            matches!(
                quote(&broken, BASE, 5_000, Mode::ExactIn),
                Err(Refusal::Degenerate(_))
            ),
            "{what}"
        );
    }
}
