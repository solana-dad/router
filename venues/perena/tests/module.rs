//! The module, from the outside: a registry's view of it and a pool
//! written by hand, held to the contract's checks (`dad_venue::check`).

use std::collections::HashMap;
use std::sync::Arc;

use dad_token::address::TOKEN_PROGRAM;
use dad_venue::{
    check, Account, Accounts, Address, Candidate, Clock, Held, LegReq, Mode, Pool, Query, Refusal,
    Registry, Role, Venue, Walk,
};
use dad_venue_perena::accounts::{PoolState, CONFIG_PREFIX, PREFIX};
use dad_venue_perena::program::{CONFIG, PROGRAM};
use dad_venue_perena::MODULE;

const fn key(n: u8) -> Address {
    Address::new_from_array([n; 32])
}

const POOL: Address = key(1);
const MINT_A: Address = key(2);
const MINT_B: Address = key(3);
const TRADER: Address = key(50);
const OTHER_WALLET: Address = key(51);
const PAYER: Address = key(52);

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
    fn with(mut self, key: Address, owner: Address, data: Vec<u8>) -> Chain {
        self.held.insert(
            key,
            Account {
                data: Arc::from(data),
                owner,
                lamports: 1,
            },
        );
        self
    }
}

/// A pool's account, its numbers those of the pool of USDC and USDG when
/// the program was run on it: a fee of a hundredth of a percent.
fn pool_bytes(status: u8) -> Vec<u8> {
    let mut d = vec![0u8; PoolState::LEN];
    d[..8].copy_from_slice(&PREFIX);
    let coins = [
        (MINT_A, 3_878_893_261u64, 3_757_897_052u64),
        (MINT_B, 3_757_899_098, 3_878_891_215),
    ];
    for (i, (mint, x, y)) in coins.into_iter().enumerate() {
        let at = PoolState::COINS_AT + 368 * i;
        d[at + 32..at + 40].copy_from_slice(&x.to_le_bytes());
        d[at + 40..at + 48].copy_from_slice(&y.to_le_bytes());
        for (field, value) in [
            (48, 50_000u128),
            (64, 2_599_762),
            (80, 2_599_762),
            (96, 3_818_394_133),
        ] {
            d[at + field..at + field + 16].copy_from_slice(&value.to_le_bytes());
        }
        d[at + 144..at + 176].copy_from_slice(mint.as_ref());
        d[at + 176..at + 208].fill(20 + i as u8);
        d[at + 224] = 1;
        d[at + 228] = 1;
        d[at + 232] = 6;
    }
    d[PoolState::STATUS_AT] = status;
    d[PoolState::FEE_AT..PoolState::FEE_AT + 4].copy_from_slice(&9_999u32.to_le_bytes());
    d[PoolState::FEE_AT + 4..PoolState::FEE_AT + 8].copy_from_slice(&10_000u32.to_le_bytes());
    d[PoolState::COUNT_AT - 1] = 6;
    d[PoolState::COUNT_AT] = 2;
    d
}

/// The program's config, `mint` worth 1.161 units.
fn config_bytes(mint: Address) -> Vec<u8> {
    let mut d = vec![0u8; 1480];
    d[..8].copy_from_slice(&CONFIG_PREFIX);
    d[44..76].copy_from_slice(mint.as_ref());
    d[364..368].copy_from_slice(&1_161u32.to_le_bytes());
    d[404..408].copy_from_slice(&1_000u32.to_le_bytes());
    d
}

/// A mint of the token program, of six decimals.
fn mint_bytes() -> Vec<u8> {
    let mut d = vec![0u8; 82];
    d[44] = 6;
    d[45] = 1;
    d
}

fn chain_of(pool: Vec<u8>, rated: Address) -> Chain {
    Chain::default()
        .with(POOL, PROGRAM, pool)
        .with(CONFIG, PROGRAM, config_bytes(rated))
        .with(MINT_A, TOKEN_PROGRAM, mint_bytes())
        .with(MINT_B, TOKEN_PROGRAM, mint_bytes())
}

fn chain() -> Chain {
    chain_of(pool_bytes(16), key(90))
}

fn opened(chain: &Chain) -> Arc<dyn Pool> {
    MODULE.open(&Candidate::account(POOL), chain).unwrap()
}

fn query<'a>(chain: &'a Chain, input: Address, amount: u64, mode: Mode) -> Query<'a> {
    Query {
        accounts: chain,
        clock: &CLOCK,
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

/// What the account says before the pool is opened, held to the pool
/// opened from it, and the descriptor's facts held to the legs it builds.
#[test]
fn the_descriptor_and_the_bytes_hold() {
    const AMOUNT: u64 = 100_000_000;
    let chain = chain();
    let pool = opened(&chain);
    for (input, output) in [(MINT_A, MINT_B), (MINT_B, MINT_A)] {
        let quoted = pool
            .quote(&query(&chain, input, AMOUNT, Mode::ExactIn))
            .unwrap();
        let req = request(input, output, AMOUNT, quoted.amount, Mode::ExactIn);
        check::descriptor(&MODULE, &*pool, &req, &OTHER_WALLET, &chain, &CLOCK).unwrap();
    }
    check::bytes(&MODULE, &*pool, &chain, &CLOCK).unwrap();
}

/// **A pool of three coins is a pair of each two of them**, each priced on
/// its own two and swapped by their places; it has no fourth.
#[test]
fn a_pool_of_three_trades_each_two_of_its_coins() {
    const MINT_C: Address = key(4);
    let mut bytes = pool_bytes(16);
    let second = PoolState::COINS_AT + 368;
    bytes.copy_within(second..second + 368, second + 368);
    bytes[PoolState::MINTS_AT[2]..][..32].copy_from_slice(MINT_C.as_ref());
    bytes[PoolState::COUNT_AT] = 3;
    assert_eq!(MODULE.pairs(&bytes), 3);
    let chain = chain_of(bytes.clone(), key(90)).with(MINT_C, TOKEN_PROGRAM, mint_bytes());
    let at = |pair| Candidate {
        pair,
        ..Candidate::account(POOL)
    };
    for (pair, mints, places) in [
        (0, [MINT_A, MINT_B], [0, 1]),
        (1, [MINT_A, MINT_C], [0, 2]),
        (2, [MINT_B, MINT_C], [1, 2]),
    ] {
        let named = MODULE.names_pair(Role::Pool, &bytes, pair).unwrap();
        assert_eq!(named.mints, mints);
        let pool = MODULE.open(&at(pair), &chain).unwrap();
        let again = pool.reopen(&chain).unwrap().unwrap();
        for pool in [pool, again] {
            assert_eq!([pool.pair().base.mint, pool.pair().quote.mint], mints);
            let quoted = pool.quote(&query(&chain, mints[0], 1_000_000, Mode::ExactIn));
            assert!(quoted.is_ok());
            let req = request(mints[0], mints[1], 1_000, 900, Mode::ExactIn);
            let leg = pool.leg(&req, &chain, &CLOCK).unwrap();
            assert_eq!(leg.swap.data[8..10], places);
        }
    }
    assert!(MODULE.open(&at(3), &chain).is_err());
}

/// No quote beats the spot answer by more than the bound the pool
/// declares, both ways, over a ladder of amounts; and a pool worked out
/// answers as one that reads.
#[test]
fn the_spot_answer_and_the_worked_out_pool_hold() {
    let chain = chain();
    let pool = opened(&chain);
    let ladder = [1, 3, 10, 1_000, 10_049, 100_000_000, 999_999_999, u64::MAX];
    for input in [MINT_A, MINT_B] {
        check::spot(&*pool, &input, &ladder, Walk::WIDEST, &chain, &CLOCK).unwrap();
    }
    check::worked_out(&*pool, &ladder, &chain, &CLOCK).unwrap();
}

/// What the program cannot do or does not do now: zero, another mint,
/// more than a reserve holds, a paused pool, a coin with a rate, an
/// account not held.
#[test]
fn each_refusal_says_why() {
    let chain = chain();
    let pool = opened(&chain);
    let ask = |chain: &Chain, input, amount, mode| {
        opened(chain)
            .quote(&query(chain, input, amount, mode))
            .map(|quoted| quoted.amount)
    };
    let exact = |chain: &Chain| ask(chain, MINT_A, 1_000_000, Mode::ExactIn);
    // What the program paid on the pool this one is written from.
    assert_eq!(exact(&chain), Ok(999_762));
    assert_eq!(ask(&chain, MINT_A, 1, Mode::ExactOut), Ok(3));
    for mode in [Mode::ExactIn, Mode::ExactOut] {
        assert!(matches!(
            ask(&chain, MINT_A, 0, mode),
            Err(Refusal::Degenerate(_))
        ));
        assert_eq!(ask(&chain, key(99), 1, mode), Err(Refusal::NotThePool));
        assert_eq!(ask(&chain, MINT_A, 1 << 40, mode), Err(Refusal::NoDepth));
    }

    let paused = chain_of(pool_bytes(17), key(90));
    assert!(matches!(exact(&paused), Err(Refusal::Inactive(_))));
    assert_eq!(MODULE.trading(Role::Pool, &pool_bytes(17)), Some(false));
    assert_eq!(MODULE.trading(Role::Pool, &pool_bytes(16)), Some(true));
    let req = request(MINT_A, MINT_B, 1_000, 900, Mode::ExactIn);
    assert!(opened(&paused).leg(&req, &paused, &CLOCK).is_err());

    let rated = chain_of(pool_bytes(16), MINT_B);
    assert!(matches!(exact(&rated), Err(Refusal::Unsupported(_))));

    let mut unread = chain.clone();
    unread.held.remove(&CONFIG);
    assert_eq!(
        pool.quote(&query(&unread, MINT_A, 1_000, Mode::ExactIn)),
        Err(Refusal::NotHeld(CONFIG))
    );
}
