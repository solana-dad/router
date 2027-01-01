//! The module, from the outside: curves recorded from mainnet
//! (`data/README.md`), each trade held to what the program moved on the same
//! accounts in the conformance bench (`data/swaps.in`), and the contract's
//! checks (`dad_venue::check`).

use std::collections::HashMap;
use std::sync::Arc;

use dad_token::address::TOKEN_PROGRAM;
use dad_venue::{
    check, Account, Accounts, Address, Candidate, Clock, Decline, Held, Kept, LegReq, Mode, Moved,
    Pool, Query, Refusal, Registry, Role, Venue, Walk,
};
use dad_venue_virtuals::accounts::{state, CurveState};
use dad_venue_virtuals::price::gross_of;
use dad_venue_virtuals::program::{self, PLATFORM_VAULT, PROGRAM, VIRTUAL_MINT};
use dad_venue_virtuals::{
    VirtualsPool, BUMP_UNITS, BUY_COMPUTE_UNITS, GRADUATING_BUY_COMPUTE_UNITS, MODULE,
};

/// A recorded curve: its name in `data/README.md`, its account, the
/// account's bytes, and those of its vaults, its coins' first.
type Curve = (
    &'static str,
    &'static str,
    &'static [u8],
    [&'static [u8]; 2],
);

const CURVES: [Curve; 5] = [
    (
        "deep",
        "BhTapnBj8rvzDacSgnftMooiUydNuzp6BBspsGBkHMYc",
        include_bytes!("data/deep-curve.bin"),
        [
            include_bytes!("data/deep-coins.bin"),
            include_bytes!("data/deep-virtual.bin"),
        ],
    ),
    (
        "searched",
        "C8HKCnv9UAvDNq7FNMkkeDg39EncMwbLhCHSUwARcj5G",
        include_bytes!("data/searched-curve.bin"),
        [
            include_bytes!("data/searched-coins.bin"),
            include_bytes!("data/searched-virtual.bin"),
        ],
    ),
    (
        "thin",
        "FV5n3q1gbipQAd1KmJ8z5hRYRJXfA9X9nmDYYiCUvUxJ",
        include_bytes!("data/thin-curve.bin"),
        [
            include_bytes!("data/thin-coins.bin"),
            include_bytes!("data/thin-virtual.bin"),
        ],
    ),
    (
        "unlaunched",
        "17Ed69QPKCLiVL22C2qzz5ic5xAGGnD4dpnfKcZTKcD",
        include_bytes!("data/unlaunched-curve.bin"),
        [&[], &[]],
    ),
    (
        "moved",
        "Sp7nkQUYx4c2Bcr1eJ7ehdpzszMrPhjGXtRDtYp5X3z",
        include_bytes!("data/moved-curve.bin"),
        [&[], &[]],
    ),
];

/// The curves that trade.
const TRADING: [&str; 3] = ["deep", "searched", "thin"];

/// A trade the program ran: the curve, whether it is a buy, the coins, the
/// VIRTUAL the trader gave or kept, and the fee in it.
type Row = (&'static str, bool, u64, u64, u64);

const SWAPS: &[Row] = &include!("data/swaps.in");

const TRADER: Address = Address::new_from_array([50; 32]);
const OTHER_WALLET: Address = Address::new_from_array([51; 32]);

const CLOCK: Clock = Clock {
    slot: 1,
    unix_timestamp: 1_700_000_000,
    epoch: 1,
};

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

impl Chain {
    fn put(&mut self, key: Address, owner: Address, data: &[u8]) {
        let account = Account {
            data: Arc::from(data),
            owner,
            lamports: 1,
        };
        self.held.insert(key, account);
    }
}

fn recorded(name: &str) -> &'static Curve {
    CURVES.iter().find(|curve| curve.0 == name).unwrap()
}

fn key(name: &str) -> Address {
    recorded(name).1.parse().unwrap()
}

fn coin(name: &str) -> Address {
    CurveState::decode(recorded(name).2).unwrap().mint
}

/// The curve's vaults, its coins' first.
fn vaults(name: &str) -> [Address; 2] {
    [coin(name), VIRTUAL_MINT].map(|mint| program::vault(&key(name), &mint).unwrap().0)
}

/// What the curve's account and its vaults are on chain.
fn chain(name: &str) -> Chain {
    let mut chain = Chain::default();
    chain.put(key(name), PROGRAM, recorded(name).2);
    for (vault, data) in vaults(name).into_iter().zip(recorded(name).3) {
        if !data.is_empty() {
            chain.put(vault, TOKEN_PROGRAM, data);
        }
    }
    chain
}

/// The same with other balances: `coins`, `virtuals`.
fn holding(name: &str, balances: [u64; 2]) -> Chain {
    let mut chain = chain(name);
    for ((vault, data), balance) in vaults(name).into_iter().zip(recorded(name).3).zip(balances) {
        let mut data = data.to_vec();
        data[64..72].copy_from_slice(&balance.to_le_bytes());
        chain.put(vault, TOKEN_PROGRAM, &data);
    }
    chain
}

fn opened(name: &str) -> Arc<dyn Pool> {
    MODULE
        .open(&Candidate::account(key(name)), &chain(name))
        .unwrap()
}

fn input(name: &str, buy: bool) -> Address {
    if buy {
        VIRTUAL_MINT
    } else {
        coin(name)
    }
}

/// The amount the program pins: what a buy receives, what a sale gives.
fn pinned(buy: bool) -> Mode {
    if buy {
        Mode::ExactOut
    } else {
        Mode::ExactIn
    }
}

fn query(chain: &Chain, input: Address, amount: u64, mode: Mode) -> Query<'_> {
    Query {
        accounts: chain,
        clock: &CLOCK,
        input,
        amount,
        mode,
        walk: Walk::WIDEST,
    }
}

fn request(name: &str, buy: bool, amount_in: u64, amount_out: u64, mode: Mode) -> LegReq {
    LegReq {
        trader: TRADER,
        recipient: TRADER,
        payer: TRADER,
        input: input(name, buy),
        output: input(name, !buy),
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

/// **Every trade the program ran is priced to the atom**: the VIRTUAL it
/// moved and its fee.
#[test]
fn every_trade_the_program_ran_is_priced_to_the_atom() {
    for &(name, buy, coins, moved, fee) in SWAPS {
        let chain = chain(name);
        let quoted = opened(name)
            .quote(&query(&chain, input(name, buy), coins, pinned(buy)))
            .unwrap_or_else(|refusal| panic!("{name}: {coins}, buy {buy}: {refusal}"));
        assert_eq!(
            (quoted.amount, quoted.fee_amount, quoted.fee_mint),
            (moved, fee, VIRTUAL_MINT),
            "{name}: {coins}, buy {buy}"
        );
    }
    assert_eq!(SWAPS.len(), 40);
}

/// **An amount to spend is quoted at the most coins it pays for**, on every
/// trade the program ran: what a buy moved is quoted the coins it received
/// or more, one coin's atom more costs more, and what is spent is the
/// amount or an atom of VIRTUAL less. The leg asks for the quote's coins and
/// lets the route write what it may pay.
#[test]
fn an_amount_to_spend_buys_the_most_it_pays_for() {
    let mut left = [0; 2];
    for &(name, _, coins, moved, _) in SWAPS.iter().filter(|row| row.1) {
        let (chain, key) = (chain(name), key(name));
        let pool = VirtualsPool::at(key, &chain).unwrap();
        for budget in [moved, moved + 1, moved + 100] {
            let q = query(&chain, VIRTUAL_MINT, budget, Mode::ExactIn);
            let (most, trade) = pool.traded(&q).unwrap();
            let quoted = pool.quote(&q).unwrap();
            assert_eq!((quoted.amount, quoted.fee_amount), (most, trade.fee));
            assert!(most >= coins, "{name}: {budget}");
            let cost = |coins| pool.quote(&query(&chain, VIRTUAL_MINT, coins, Mode::ExactOut));
            assert_eq!(cost(most).unwrap().amount, trade.amount);
            assert!(cost(most + 1).map_or(true, |more| more.amount > budget));
            left[usize::try_from(budget - trade.amount).unwrap()] += 1;

            let req = request(name, true, budget, most, Mode::ExactIn);
            let leg = pool.leg(&req, &chain, &CLOCK).unwrap();
            assert_eq!(leg.swap.data[8..16], most.to_le_bytes());
            assert_eq!(leg.swap.data[16..24], budget.to_le_bytes());
            assert_eq!(leg.amount_in_at, Some(16));
        }
    }
    println!("{left:?}");
    assert!(left[0] > 0 && left[1] > 0);
    let (chain, pool) = (chain("deep"), opened("deep"));
    let keeps = |input| pool.keeps_input(&query(&chain, input, 1_000_000, Mode::ExactIn));
    assert_eq!(keeps(VIRTUAL_MINT), Kept::Lots);
    assert_eq!(keeps(coin("deep")), Kept::Nothing);
    assert!(!pool.requires_swap_program(&VIRTUAL_MINT, Mode::ExactIn));
}

/// What a curve's account says before it is opened, held to the curve
/// opened from it, the descriptor's facts to the sale it builds, and what
/// it works out to what it reads.
#[test]
fn the_descriptor_and_the_bytes_hold() {
    for name in TRADING {
        let (chain, pool) = (chain(name), opened(name));
        let coins = 10_000_000_000;
        let quoted = pool
            .quote(&query(&chain, coin(name), coins, Mode::ExactIn))
            .unwrap();
        let req = request(name, false, coins, quoted.amount, Mode::ExactIn);
        check::descriptor(&MODULE, &*pool, &req, &OTHER_WALLET, &chain, &CLOCK)
            .unwrap_or_else(|why| panic!("{name}: {why}"));
        let spent = quoted.amount;
        let bought = pool
            .quote(&query(&chain, VIRTUAL_MINT, spent, Mode::ExactIn))
            .unwrap();
        let req = request(name, true, spent, bought.amount, Mode::ExactIn);
        check::descriptor(&MODULE, &*pool, &req, &OTHER_WALLET, &chain, &CLOCK)
            .unwrap_or_else(|why| panic!("{name}: a buy: {why}"));
        check::bytes(&MODULE, &*pool, &chain, &CLOCK).unwrap();
        check::worked_out(&*pool, &[1, 1_000_003, 100_000_000], &chain, &CLOCK).unwrap();
        assert_eq!(
            MODULE.trading(Role::Pool, recorded(name).2),
            Some(true),
            "{name}"
        );
        assert_eq!(MODULE.derive(&coin(name))[0].pool, key(name));
    }
}

/// **No trade beats the spot answer by more than the bound the curve
/// declares**, both ways, over a ladder of amounts and of balances; and
/// trades come to the bound, so that a looser one fails.
#[test]
fn the_spot_answer_holds() {
    let mut nearest = [0; 2];
    // Of the buys of a given input: how near its bound one comes.
    let mut nearest_to_spend = u64::MAX;
    let opening = 6_000_000_000_000u64;
    let k = u128::from(opening) * 1_000_000_000_000_000;
    for held in [
        1,
        1_000_000,
        391_225_916_413,
        5_502_036_855_668,
        41_999_694_824_217,
    ] {
        let coins = u64::try_from(k / u128::from(opening + held)).unwrap();
        let chain = holding("deep", [coins, held]);
        let pool = MODULE
            .open(&Candidate::account(key("deep")), &chain)
            .unwrap();
        for (buy, mode) in [
            (true, Mode::ExactOut),
            (true, Mode::ExactIn),
            (false, Mode::ExactIn),
        ] {
            for amount in (0..50).flat_map(|i| [1u64 << i, (1u64 << i) + 77]).chain([
                999,
                1_000_003,
                333_333_333_333,
            ]) {
                let q = query(&chain, input("deep", buy), amount, mode);
                let Ok(quoted) = pool.quote(&q) else {
                    continue;
                };
                let (spot, bound) = (pool.at_spot(&q).unwrap(), pool.small_trade_bound(&q));
                let over = if mode == Mode::ExactOut {
                    spot.saturating_sub(quoted.amount)
                } else {
                    quoted.amount.saturating_sub(spot)
                };
                assert!(
                    over <= bound,
                    "{held} held, buy {buy}, {amount}: {} against {spot}, past {bound}",
                    quoted.amount
                );
                if buy && mode == Mode::ExactIn {
                    if bound > 0 {
                        nearest_to_spend = nearest_to_spend.min(bound - over);
                    }
                } else {
                    nearest[usize::from(buy)] = nearest[usize::from(buy)].max(over);
                }
            }
        }
    }
    assert_eq!(nearest, [1, 1], "a sale's and a buy's, in atoms");
    println!("{nearest_to_spend} coins under the bound");
    assert!(nearest_to_spend <= 2);
}

/// A curve that never launched and one that moved to its pool are
/// inactive, for a quote, a leg and the account's bytes; so is one that
/// graduated. Each says whether it moved, and the one that did what it
/// raised: seven times the VIRTUAL it was priced as made with.
#[test]
fn a_curve_that_does_not_trade_is_inactive() {
    let mut graduated = recorded("deep").2.to_vec();
    graduated[CurveState::STATE_AT] = state::GRADUATED;
    let state = CurveState::decode(recorded("moved").2).unwrap();
    let raised = state.virtual_quote * 7;
    for (name, data, moved) in [
        ("unlaunched", recorded("unlaunched").2, Moved::Unsaid),
        ("moved", recorded("moved").2, Moved::Landed { raised }),
        ("deep", &graduated, Moved::Waits),
    ] {
        let mut chain = chain(name);
        chain.put(key(name), PROGRAM, data);
        let pool = MODULE.open(&Candidate::account(key(name)), &chain).unwrap();
        assert_eq!(MODULE.trading(Role::Pool, data), Some(false), "{name}");
        assert_eq!(pool.moved(), moved, "{name}");
        for buy in [true, false] {
            assert!(matches!(
                pool.quote(&query(&chain, input(name, buy), 1_000, pinned(buy))),
                Err(Refusal::Inactive(_))
            ));
            let req = request(name, buy, 1_000, 1_000, pinned(buy));
            assert!(matches!(
                pool.leg(&req, &chain, &CLOCK),
                Err(Decline::Layout(_))
            ));
        }
    }
}

/// **The vaults are read, and said when they are not held**: a quote of a
/// curve without one names it.
#[test]
fn a_vault_that_is_not_held_is_named() {
    for vault in vaults("deep") {
        let mut chain = chain("deep");
        let pool = opened("deep");
        chain.held.remove(&vault);
        for buy in [true, false] {
            let q = query(&chain, input("deep", buy), 1_000_000, pinned(buy));
            assert_eq!(pool.quote(&q), Err(Refusal::NotHeld(vault)));
            assert_eq!(pool.at_spot(&q), Err(Refusal::NotHeld(vault)));
        }
    }
}

/// **A sale's output is not pinned**: it is not quoted, no leg is built for
/// it, and the rate alone is answered. A buy is quoted by either side.
#[test]
fn a_sale_is_quoted_by_its_input_alone() {
    let (chain, pool) = (chain("deep"), opened("deep"));
    let sale = query(&chain, coin("deep"), 1_000_000, Mode::ExactOut);
    assert!(matches!(pool.quote(&sale), Err(Refusal::Unsupported(_))));
    assert!(pool.at_spot(&sale).is_ok());
    assert_eq!(pool.small_trade_bound(&sale), 0);
    assert!(pool.quotes_exact_out(&VIRTUAL_MINT));
    assert!(!pool.quotes_exact_out(&coin("deep")));
    let leg = pool.leg(
        &request("deep", false, 9, 7, Mode::ExactOut),
        &chain,
        &CLOCK,
    );
    assert!(matches!(leg, Err(Decline::ExactOutShape(_))));
    // An atom of VIRTUAL buys coins; nothing buys none.
    let least = |amount| pool.quote(&query(&chain, VIRTUAL_MINT, amount, Mode::ExactIn));
    assert!(least(1).is_ok());
    assert!(matches!(least(0), Err(Refusal::Degenerate(_))));
}

/// The leg names the program's ten accounts, the trader the one signer, and
/// writes the coins and then the limit: a buy's ceiling as it is, a sale's
/// minimum before the fee.
#[test]
fn the_leg_is_the_programs_trade() {
    let (chain, pool) = (chain("deep"), opened("deep"));
    for (buy, given, received, words) in [
        (true, 5_000, 1_000_000, [1_000_000, 5_000]),
        (false, 1_000_000, 5_000, [1_000_000, gross_of(5_000)]),
    ] {
        let leg = pool
            .leg(
                &request("deep", buy, given, received, pinned(buy)),
                &chain,
                &CLOCK,
            )
            .unwrap();
        assert_eq!(leg.swap.accounts.len(), 10);
        assert_eq!(leg.swap.accounts[7].pubkey, PLATFORM_VAULT);
        let signers: Vec<_> = leg.swap.accounts.iter().filter(|a| a.is_signer).collect();
        assert_eq!((signers.len(), signers[0].pubkey), (1, TRADER));
        let word = |at: usize| u64::from_le_bytes(leg.swap.data[at..at + 8].try_into().unwrap());
        assert_eq!([word(8), word(16)], words);
        assert_eq!(leg.amount_in_at, (!buy).then_some(8));
    }
}

/// **A buy is declared at what it burns**: more where it may graduate the
/// curve, and what the program spends to find the curve's vaults.
#[test]
fn a_buys_units_are_its_own() {
    let state = CurveState::decode(recorded("searched").2).unwrap();
    let coins = 200_000_000_000_000;
    let searched = 9 * BUMP_UNITS;
    for (left, units) in [
        (state.graduates_at * 2, BUY_COMPUTE_UNITS),
        (state.graduates_at + 1, GRADUATING_BUY_COMPUTE_UNITS),
        (state.graduates_at, GRADUATING_BUY_COMPUTE_UNITS),
    ] {
        let chain = holding("searched", [left + coins, 1_000_000]);
        let leg = opened("searched")
            .leg(
                &request("searched", true, u64::MAX, coins, Mode::ExactOut),
                &chain,
                &CLOCK,
            )
            .unwrap();
        assert_eq!(leg.compute_units, units + searched, "{left} left");
    }
}
