//! The module, from the outside: a registry's view of it and a pair
//! written by hand, held to the contract's checks (`dad_venue::check`).

use std::collections::HashMap;
use std::sync::Arc;

use dad_token::address::TOKEN_PROGRAM;
use dad_venue::{
    check, Account, Accounts, Address, Candidate, Clock, Decline, Held, LegReq, Mode, Pool, Query,
    Refusal, Registry, Role, Venue, Walk,
};
use dad_venue_stableswap::accounts::{Exchange, PairState, EXCHANGE_PREFIX, PREFIX};
use dad_venue_stableswap::program::{Token, EXCHANGE, PROGRAM};
use dad_venue_stableswap::MODULE;

const fn key(n: u8) -> Address {
    Address::new_from_array([n; 32])
}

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

/// A pair's account: X and Y, the fee each way in basis points.
fn pair_bytes(x_to_y: i16, y_to_x: i16) -> Vec<u8> {
    let mut d = vec![0u8; PairState::LEN];
    d[..8].copy_from_slice(&PREFIX);
    d[PairState::MINT_X_AT..PairState::MINT_X_AT + 32].copy_from_slice(MINT_A.as_ref());
    d[PairState::MINT_Y_AT..PairState::MINT_Y_AT + 32].copy_from_slice(MINT_B.as_ref());
    d[PairState::X_TO_Y_AT..PairState::X_TO_Y_AT + 2].copy_from_slice(&x_to_y.to_le_bytes());
    d[PairState::Y_TO_X_AT..PairState::Y_TO_X_AT + 2].copy_from_slice(&y_to_x.to_le_bytes());
    d[84] = at_its_seeds().1;
    d
}

/// The exchange's account.
fn exchange_bytes(frozen: bool) -> Vec<u8> {
    let mut d = vec![0u8; Exchange::LEN];
    d[..8].copy_from_slice(&EXCHANGE_PREFIX);
    d[Exchange::FROZEN_AT] = u8::from(frozen);
    d
}

/// The address of the pair of A and B, and its bump.
fn at_its_seeds() -> (Address, u8) {
    let seeds: [&[u8]; 3] = [b"pair_state", MINT_A.as_ref(), MINT_B.as_ref()];
    dad_token::pda::find(&seeds, &PROGRAM).unwrap()
}

/// A token account of `mint` that holds `amount`.
fn vault_bytes(mint: Address, amount: u64) -> Vec<u8> {
    let mut d = vec![0u8; 165];
    d[..32].copy_from_slice(mint.as_ref());
    d[32..64].copy_from_slice(key(7).as_ref());
    d[64..72].copy_from_slice(&amount.to_le_bytes());
    d[108] = 1;
    d
}

/// A mint of the token program, of six decimals.
fn mint_bytes() -> Vec<u8> {
    let mut d = vec![0u8; 82];
    d[44] = 6;
    d[45] = 1;
    d
}

/// What each vault holds.
const HELD: u64 = 5_000_000_000;

fn chain_of(pair: Vec<u8>, frozen: bool) -> Chain {
    let mut chain = Chain::default().with(at_its_seeds().0, PROGRAM, pair).with(
        EXCHANGE,
        PROGRAM,
        exchange_bytes(frozen),
    );
    for mint in [MINT_A, MINT_B] {
        let vault = Token::of(&mint).unwrap().vault;
        chain = chain.with(mint, TOKEN_PROGRAM, mint_bytes()).with(
            vault,
            TOKEN_PROGRAM,
            vault_bytes(mint, HELD),
        );
    }
    chain
}

fn chain() -> Chain {
    chain_of(pair_bytes(8, 12), false)
}

fn opened(chain: &Chain) -> Arc<dyn Pool> {
    MODULE
        .open(&Candidate::account(at_its_seeds().0), chain)
        .unwrap()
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

/// What the program cannot do or does not do now: zero, an exact output,
/// another mint, more than the vault holds, a fee below nothing one way,
/// a frozen exchange, an account not held, a pair away from its address.
#[test]
fn each_refusal_says_why() {
    let chain = chain();
    let pool = opened(&chain);
    let ask = |pool: &dyn Pool, chain: &Chain, input, amount, mode| {
        pool.quote(&query(chain, input, amount, mode))
            .map(|quoted| quoted.amount)
    };
    let exact =
        |pool: &dyn Pool, chain: &Chain, input| ask(pool, chain, input, 1_000_000, Mode::ExactIn);
    assert_eq!(exact(&*pool, &chain, MINT_A), Ok(999_200));
    assert_eq!(exact(&*pool, &chain, MINT_B), Ok(998_800));
    assert!(matches!(
        ask(&*pool, &chain, MINT_A, 0, Mode::ExactIn),
        Err(Refusal::Degenerate(_))
    ));
    assert!(matches!(
        ask(&*pool, &chain, MINT_A, 1_000, Mode::ExactOut),
        Err(Refusal::Unsupported(_))
    ));
    assert_eq!(exact(&*pool, &chain, key(99)), Err(Refusal::NotThePool));
    assert_eq!(
        ask(&*pool, &chain, MINT_A, HELD + HELD / 100, Mode::ExactIn),
        Err(Refusal::NoDepth)
    );
    let req = request(MINT_A, MINT_B, 1_000, 900, Mode::ExactOut);
    assert!(matches!(
        pool.leg(&req, &chain, &CLOCK),
        Err(Decline::ExactOutShape(_))
    ));

    // A fee below nothing stops its way and leaves the other.
    let below = chain_of(pair_bytes(-1, 12), false);
    let one_way = opened(&below);
    assert!(matches!(
        exact(&*one_way, &below, MINT_A),
        Err(Refusal::Inactive(_))
    ));
    assert_eq!(exact(&*one_way, &below, MINT_B), Ok(998_800));
    assert_eq!(MODULE.trading(Role::Pool, &pair_bytes(-1, 12)), Some(true));
    assert_eq!(MODULE.trading(Role::Pool, &pair_bytes(-1, -3)), Some(false));

    let frozen = chain_of(pair_bytes(8, 12), true);
    assert!(matches!(
        exact(&*opened(&frozen), &frozen, MINT_A),
        Err(Refusal::Inactive(_))
    ));

    let mut unread = chain.clone();
    unread.held.remove(&EXCHANGE);
    assert_eq!(
        exact(&*pool, &unread, MINT_A),
        Err(Refusal::NotHeld(EXCHANGE))
    );

    let elsewhere = chain.with(key(60), PROGRAM, pair_bytes(8, 12));
    assert!(matches!(
        MODULE.open(&Candidate::account(key(60)), &elsewhere),
        Err(Refusal::Degenerate(_))
    ));
}
