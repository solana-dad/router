//! The module, from the outside: a registry's view of it, and the pools
//! recorded from mainnet (`data/README.md`), held to the contract's checks
//! (`dad_venue::check`) and to what the venue's program paid on the same
//! accounts in the conformance bench (`data/swaps.in`), each refusal and
//! decline with its reason, and the virtual order of a window on written
//! snapshots.

use std::collections::HashMap;
use std::sync::Arc;

use dad_venue::{
    check, Account, Accounts, Address, Candidate, Clock, Decline, Held, LegReq, Mode, Pool, Query,
    Refusal, Registry, Role, Venue, Walk,
};
use dad_venue_gavel::accounts::PoolState;
use dad_venue_gavel::price::{self, window};
use dad_venue_gavel::program::PROGRAM;
use dad_venue_gavel::{GavelPool, MODULE};

/// The recorded pools: the name of each file, the pool and the slot.
const CASES: [(&str, &str, u64); 6] = [
    (
        "deep",
        "CcWf5D6BhUTv2tD4ebFFcmCdTUgBWMc8CqqoJvFHGGXi",
        483_932_572,
    ),
    (
        "thin",
        "DKz5Xas68tUsSeFjvVEMqjRzX7Rdajbwrv7UYWs1hMTp",
        483_932_630,
    ),
    (
        "no-fee",
        "5QMr9VQBwJgw3szyYoFm1EZeCFaQvPDULAxjaUNseYwp",
        483_932_689,
    ),
    (
        "lp-share",
        "WkvtoW3tqGUGxeW7bs5eHZtXFKvxEDcBp8LNAaUTHFB",
        483_932_748,
    ),
    (
        "other-quote",
        "FbC13hkMbmUQYcfH9mWzvYWQrapnABoEbcyYoLGm3hxs",
        483_932_807,
    ),
    (
        "empty",
        "NLVoHSyoayHb9FtFft1ukXjpXxL1G9CBgJwjbKYzXp6",
        483_932_872,
    ),
];

const TRADER: Address = Address::new_from_array([50; 32]);
const OTHER_WALLET: Address = Address::new_from_array([51; 32]);
const PAYER: Address = Address::new_from_array([52; 32]);

/// What a caller holds: accounts by address. Anything else is not held.
#[derive(Default, Clone)]
struct Chain {
    held: HashMap<Address, Account>,
}

impl Accounts for Chain {
    fn get(&self, key: &Address) -> Held {
        self.held
            .get(key)
            .map_or(Held::NotHeld, |a| Held::Present(a.clone()))
    }
}

/// A recorded pool: its address, the chain holding its account, the clock
/// at its slot.
struct Recorded {
    key: Address,
    chain: Chain,
    clock: Clock,
}

fn bytes(name: &str) -> Vec<u8> {
    let path = format!("{}/tests/data/pool-{name}.bin", env!("CARGO_MANIFEST_DIR"));
    std::fs::read(&path).unwrap_or_else(|why| panic!("{path}: {why}"))
}

fn with_bytes(key: Address, data: Vec<u8>) -> Chain {
    let mut chain = Chain::default();
    chain.held.insert(
        key,
        Account {
            data: Arc::from(data),
            owner: PROGRAM,
            lamports: 1,
        },
    );
    chain
}

fn recorded(name: &str) -> Recorded {
    let (_, key, slot) = CASES
        .iter()
        .find(|(n, _, _)| *n == name)
        .unwrap_or_else(|| panic!("no case {name}"));
    let key = Address::from_str_const(key);
    Recorded {
        key,
        chain: with_bytes(key, bytes(name)),
        clock: Clock {
            slot: *slot,
            unix_timestamp: 1_797_778_033,
            epoch: 1_120,
        },
    }
}

fn opened(r: &Recorded) -> Arc<dyn Pool> {
    MODULE.open(&Candidate::account(r.key), &r.chain).unwrap()
}

fn query<'a>(
    r: &'a Recorded,
    clock: &'a Clock,
    input: Address,
    amount: u64,
    mode: Mode,
) -> Query<'a> {
    Query {
        accounts: &r.chain,
        clock,
        input,
        amount,
        mode,
        walk: Walk::WIDEST,
    }
}

fn request(input: Address, output: Address, amount_in: u64, amount_out: u64, mode: Mode) -> LegReq {
    LegReq {
        trader: TRADER,
        recipient: TRADER,
        payer: PAYER,
        input,
        output,
        amount_in,
        amount_out,
        slippage_bps: 0,
        mode,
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

/// **Every quote is what the program paid**: each row of `swaps.in`, on
/// the pool of its case at its slot, is quoted the amount and the fee the
/// program moved, or refused for the depth where the program refused.
#[test]
fn every_quote_is_what_the_program_paid() {
    let text = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/data/swaps.in"))
        .unwrap();
    let (mut paid, mut refused) = (0, 0);
    for line in text
        .lines()
        .filter(|l| !l.starts_with("//") && !l.trim().is_empty())
    {
        let words: Vec<&str> = line.split_whitespace().collect();
        let r = recorded(words[0]);
        let pool = opened(&r);
        let pair = pool.pair();
        let input = if words[1] == "true" {
            pair.base.mint
        } else {
            pair.quote.mint
        };
        let mode = match words[2] {
            "ExactIn" => Mode::ExactIn,
            "ExactOut" => Mode::ExactOut,
            other => panic!("{line}: {other}"),
        };
        let amount: u64 = words[3].parse().unwrap();
        let quoted = pool.quote(&query(&r, &r.clock, input, amount, mode));
        if words[4] == "no_depth" {
            assert_eq!(quoted, Err(Refusal::NoDepth), "{line}");
            refused += 1;
        } else {
            let quoted = quoted.unwrap_or_else(|why| panic!("{line}: {why}"));
            assert_eq!(
                (quoted.amount, quoted.fee_amount),
                (words[4].parse().unwrap(), words[5].parse().unwrap()),
                "{line}"
            );
            assert_eq!(quoted.fee_mint, pair.quote.mint, "{line}");
            paid += 1;
        }
    }
    assert_eq!((paid, refused), (119, 19), "rows paid, rows refused");
}

/// What the account says before the pool is opened, held to the pool
/// opened from it; the descriptor's facts held to the legs it builds; the
/// spot answer to the contract's page; and what a pool works out, on every
/// recorded pool.
#[test]
fn the_recorded_pools_hold_the_contracts_checks() {
    let mut held = 0;
    for (name, _, _) in CASES {
        let r = recorded(name);
        let pool = opened(&r);
        check::bytes(&MODULE, &*pool, &r.chain, &r.clock)
            .unwrap_or_else(|why| panic!("{name}: {why}"));
        check::worked_out(&*pool, &[1, 1_000_000, 1_000_000_000], &r.chain, &r.clock)
            .unwrap_or_else(|why| panic!("{name}: {why}"));
        let pair = pool.pair();
        for (input, output) in [
            (pair.quote.mint, pair.base.mint),
            (pair.base.mint, pair.quote.mint),
        ] {
            check::spot(
                &*pool,
                &input,
                &[1, 1_000, 1_000_000, 1_000_000_000],
                Walk::WIDEST,
                &r.chain,
                &r.clock,
            )
            .unwrap_or_else(|why| panic!("{name}: {input}: {why}"));
            if name == "empty" {
                continue;
            }
            let req = request(input, output, 1_000_000_000, 1, Mode::ExactIn);
            check::descriptor(&MODULE, &*pool, &req, &OTHER_WALLET, &r.chain, &r.clock)
                .unwrap_or_else(|why| panic!("{name}: {input}: {why}"));
        }
        held += 1;
    }
    assert_eq!(held, 6);
}

/// **A pool with no LP shares does not swap**: its bytes say so, every
/// quote and spot answer is `inactive`, and its legs are declined.
#[test]
fn a_pool_with_no_lp_shares_does_not_swap() {
    let r = recorded("empty");
    assert_eq!(MODULE.trading(Role::Pool, &bytes("empty")), Some(false));
    let pool = opened(&r);
    let pair = pool.pair();
    for (input, output) in [
        (pair.quote.mint, pair.base.mint),
        (pair.base.mint, pair.quote.mint),
    ] {
        for mode in [Mode::ExactIn, Mode::ExactOut] {
            let q = query(&r, &r.clock, input, 1_000, mode);
            assert!(matches!(pool.quote(&q), Err(Refusal::Inactive(_))));
            assert!(matches!(pool.at_spot(&q), Err(Refusal::Inactive(_))));
            let req = request(input, output, 1_000, 1, mode);
            assert!(matches!(
                pool.leg(&req, &r.chain, &r.clock),
                Err(Decline::Layout(_))
            ));
        }
    }
}

/// **The program pays only the signer's accounts**: a leg for another
/// wallet is declined either way; a pinned leg names no place for its
/// input, and one of an exact input names the amount's.
#[test]
fn legs_say_what_the_program_takes() {
    let r = recorded("deep");
    let pool = opened(&r);
    let pair = pool.pair();
    for (input, output) in [
        (pair.quote.mint, pair.base.mint),
        (pair.base.mint, pair.quote.mint),
    ] {
        let req = LegReq {
            recipient: OTHER_WALLET,
            ..request(input, output, 1_000_000, 1, Mode::ExactIn)
        };
        assert!(matches!(
            pool.leg(&req, &r.chain, &r.clock),
            Err(Decline::Recipient(_))
        ));
        let pinned = request(input, output, 1_000_000, 1_000, Mode::ExactOut);
        assert_eq!(
            pool.leg(&pinned, &r.chain, &r.clock).unwrap().amount_in_at,
            None
        );
        let exact = request(input, output, 1_000_000, 1, Mode::ExactIn);
        let leg = pool.leg(&exact, &r.chain, &r.clock).unwrap();
        assert_eq!(leg.amount_in_at, Some(3));
        assert_eq!(leg.swap.data[3..11], 1_000_000u64.to_le_bytes());
        assert_eq!(leg.swap.data[11..19], 1u64.to_le_bytes());
    }
    let wrong = request(pair.quote.mint, pair.quote.mint, 1, 1, Mode::ExactIn);
    assert!(matches!(
        pool.leg(&wrong, &r.chain, &r.clock),
        Err(Decline::Layout(_))
    ));
    let zero = query(&r, &r.clock, pair.quote.mint, 0, Mode::ExactIn);
    assert!(matches!(pool.quote(&zero), Err(Refusal::Degenerate(_))));
}

/// The deep pool as a swap of `quote_in` at its slot left it, with the
/// snapshot of that window: written as the program writes it.
fn after_a_buy(quote_in: u64) -> (Recorded, Recorded) {
    let r = recorded("deep");
    let typed = GavelPool::at(r.key, &r.chain).unwrap();
    let mut amm = typed.amm().at_slot(r.clock.slot);
    let swap = amm.buy_exact_in(r.clock.slot, quote_in).unwrap();
    let fee_kept = u64::from(amm.fee_bps) * quote_in / 10_000;
    amm.base -= swap.base;
    amm.quote += quote_in - fee_kept;
    let mut data = bytes("deep");
    for (at, v) in [
        (PoolState::SLOT_SNAPSHOT_AT, window(r.clock.slot)),
        (PoolState::BASE_SNAPSHOT_AT, amm.base_snapshot),
        (PoolState::QUOTE_SNAPSHOT_AT, amm.quote_snapshot),
        (PoolState::BASE_RESERVES_AT, amm.base),
        (PoolState::QUOTE_RESERVES_AT, amm.quote),
    ] {
        data[at..at + 8].copy_from_slice(&v.to_le_bytes());
    }
    let moved = Recorded {
        key: r.key,
        chain: with_bytes(r.key, data),
        clock: r.clock,
    };
    (r, moved)
}

/// **A quote takes the window of its clock**: after a buy, a sale in the
/// same window fills the bid at the snapshot's price, worse than the curve,
/// and the spot answer is the curve's where the order leaves it, which no
/// sale beats; at a slot of the next window there is no order, and the
/// same sale is paid the curve's price, more.
#[test]
fn a_quote_takes_the_window_of_its_clock() {
    let (_, moved) = after_a_buy(6_000_000_000);
    let pool = opened(&moved);
    let pair = pool.pair();
    let later = Clock {
        slot: window(moved.clock.slot) + 4,
        ..moved.clock
    };
    let typed = GavelPool::at(moved.key, &moved.chain).unwrap();
    let bid = typed.amm().at_slot(moved.clock.slot).order(false).unwrap();
    assert!(bid.base > 0);
    assert_eq!(
        typed.amm().at_slot(later.slot).order(false).unwrap(),
        Default::default()
    );
    for amount in [1_000_000u64, 1_000_000_000, 100_000_000_000] {
        let now = pool
            .quote(&query(
                &moved,
                &moved.clock,
                pair.base.mint,
                amount,
                Mode::ExactIn,
            ))
            .unwrap();
        let next = pool
            .quote(&query(
                &moved,
                &later,
                pair.base.mint,
                amount,
                Mode::ExactIn,
            ))
            .unwrap();
        assert!(
            now.amount < next.amount,
            "{amount}: {} and {}",
            now.amount,
            next.amount
        );
        let spot = pool
            .at_spot(&query(
                &moved,
                &moved.clock,
                pair.base.mint,
                amount,
                Mode::ExactIn,
            ))
            .unwrap();
        let bound = pool.small_trade_bound(&query(
            &moved,
            &moved.clock,
            pair.base.mint,
            amount,
            Mode::ExactIn,
        ));
        assert!(now.amount <= spot + bound, "{amount}");
    }
}

/// **The small-trade bounds hold, and closely**: on the pool of 25 basis
/// points where an atom of the quote is worth hundreds of millions of the
/// base, the buys of the first thousand amounts come within the bound, the
/// nearest an atom under it (the curve's own floor takes that atom); and after a buy, the sales past the bid are paid
/// at most the one atom a sale's two roundings can leave over the answer,
/// and some are paid that atom.
#[test]
fn the_small_trade_bounds_hold_closely() {
    let r = recorded("lp-share");
    let pool = opened(&r);
    let pair = pool.pair();
    let (mut reached, mut nearest) = (0, u64::MAX);
    for amount in 1..=1_000u64 {
        let q = query(&r, &r.clock, pair.quote.mint, amount, Mode::ExactIn);
        let (quoted, spot, bound) = (
            pool.quote(&q).unwrap().amount,
            pool.at_spot(&q).unwrap(),
            pool.small_trade_bound(&q),
        );
        assert!(
            quoted <= spot + bound,
            "{amount}: {quoted} over {spot} and {bound}"
        );
        if bound > 0 {
            let gap = spot + bound - quoted;
            nearest = nearest.min(gap);
            reached += u32::from(gap == 0);
        }
    }
    assert_eq!(
        (reached, nearest),
        (0, 1),
        "buys that reach their bound, the nearest"
    );
    let (_, moved) = after_a_buy(6_000_000_000);
    let pool = opened(&moved);
    let pair = pool.pair();
    let typed = GavelPool::at(moved.key, &moved.chain).unwrap();
    let bid = typed.amm().at_slot(moved.clock.slot).order(false).unwrap();
    let (mut over, mut sales) = (0, 0);
    for step in 1..=2_000u64 {
        let amount = u64::try_from(bid.base).unwrap() + step * 997;
        let q = query(&moved, &moved.clock, pair.base.mint, amount, Mode::ExactIn);
        let (quoted, spot, bound) = (
            pool.quote(&q).unwrap().amount,
            pool.at_spot(&q).unwrap(),
            pool.small_trade_bound(&q),
        );
        assert_eq!(bound, 1, "{amount}");
        assert!(quoted <= spot + 1, "{amount}");
        over += u32::from(quoted == spot + 1);
        sales += 1;
    }
    assert_eq!(
        (sales, over),
        (2_000, 86),
        "sales past the bid, those paid an atom over the answer"
    );
    let _ = price::BPS;
}
