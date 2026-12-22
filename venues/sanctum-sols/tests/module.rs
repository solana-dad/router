//! The module, from the outside: a registry's view of it and a pool
//! written by hand, held to the contract's checks (`dad_venue::check`).

use std::collections::HashMap;
use std::sync::Arc;

use dad_token::address::{TOKEN_PROGRAM, WRAPPED_SOL_MINT};
use dad_venue::{
    check, Account, Accounts, Address, Candidate, Clock, Decline, Held, LegReq, Mode, Pool, Query,
    Refusal, Registry, Role, Venue, Walk,
};
use dad_venue_sanctum_sols::accounts::PoolState;
use dad_venue_sanctum_sols::program::PROGRAM;
use dad_venue_sanctum_sols::MODULE;

const fn key(n: u8) -> Address {
    Address::new_from_array([n; 32])
}

const POOL: Address = key(1);
const TOKEN: Address = key(2);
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
    fn with(mut self, key: Address, owner: Address, lamports: u64, data: Vec<u8>) -> Chain {
        self.held.insert(
            key,
            Account {
                data: Arc::from(data),
                owner,
                lamports,
            },
        );
        self
    }
}

const RENT: u64 = 844_600;
const LIQUID: u64 = 5_000_000_000;
const STAKED: u64 = 7_000_000_000;

fn pool_bytes(mint: Address) -> Vec<u8> {
    let mut d = vec![0u8; PoolState::LEN];
    d[..32].copy_from_slice(mint.as_ref());
    d[160..168].copy_from_slice(&RENT.to_le_bytes());
    d[168..176].copy_from_slice(&STAKED.to_le_bytes());
    d[PoolState::VERSION_AT] = 1;
    d
}

/// A mint of nine decimals.
fn mint_bytes() -> Vec<u8> {
    let mut d = vec![0u8; 82];
    d[44] = 9;
    d[45] = 1;
    d
}

/// A pool whose account holds `lamports`, its token of `token_program`.
fn chain_of(lamports: u64, token_program: Address) -> Chain {
    Chain::default()
        .with(POOL, PROGRAM, lamports, pool_bytes(TOKEN))
        .with(TOKEN, token_program, 1, mint_bytes())
}

fn chain() -> Chain {
    chain_of(RENT + LIQUID, TOKEN_PROGRAM)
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
    for (input, output) in [(TOKEN, WRAPPED_SOL_MINT), (WRAPPED_SOL_MINT, TOKEN)] {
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
    for input in [TOKEN, WRAPPED_SOL_MINT] {
        check::spot(&*pool, &input, &ladder, Walk::WIDEST, &chain, &CLOCK).unwrap();
    }
    check::worked_out(&*pool, &ladder, &chain, &CLOCK).unwrap();
}

/// An atom for an atom, as far as the pool's own lamports go; what the
/// program cannot do is refused, and a leg asked for more than its amount
/// is declined.
#[test]
fn a_swap_pays_its_amount_or_says_why() {
    let chain = chain();
    let pool = opened(&chain);
    let ask = |input, amount, mode| {
        pool.quote(&query(&chain, input, amount, mode))
            .map(|quoted| quoted.amount)
    };
    let exact = |input, amount| ask(input, amount, Mode::ExactIn);
    assert_eq!(exact(TOKEN, 1), Ok(1));
    assert_eq!(exact(TOKEN, LIQUID), Ok(LIQUID));
    assert_eq!(exact(TOKEN, LIQUID + 1), Err(Refusal::NoDepth));
    let room = u64::MAX - RENT - LIQUID - STAKED;
    assert_eq!(exact(WRAPPED_SOL_MINT, room), Ok(room));
    assert_eq!(exact(WRAPPED_SOL_MINT, room + 1), Err(Refusal::NoDepth));
    assert!(matches!(exact(TOKEN, 0), Err(Refusal::Degenerate(_))));
    assert_eq!(exact(key(99), 1), Err(Refusal::NotThePool));
    assert!(matches!(
        ask(TOKEN, 1_000, Mode::ExactOut),
        Err(Refusal::Unsupported(_))
    ));

    let leg = |amount_out, mode| {
        let req = request(TOKEN, WRAPPED_SOL_MINT, 1_000, amount_out, mode);
        pool.leg(&req, &chain, &CLOCK)
    };
    assert!(leg(1_000, Mode::ExactIn).is_ok());
    assert!(matches!(leg(1_001, Mode::ExactIn), Err(Decline::Layout(_))));
    assert!(matches!(
        leg(900, Mode::ExactOut),
        Err(Decline::ExactOutShape(_))
    ));

    // Nothing over its rent: a pool that takes and does not give.
    let empty = chain_of(RENT, TOKEN_PROGRAM);
    let dry = opened(&empty);
    assert_eq!(
        dry.quote(&query(&empty, TOKEN, 1, Mode::ExactIn)),
        Err(Refusal::NoDepth)
    );
    assert!(dry
        .quote(&query(&empty, WRAPPED_SOL_MINT, 1, Mode::ExactIn))
        .is_ok());
}

/// Not opened: a token the program does not call the program of, one that
/// is SOL itself, an account not held.
#[test]
fn what_is_no_pool_is_not_opened() {
    let open = |chain: &Chain| {
        MODULE
            .open(&Candidate::account(POOL), chain)
            .map(|_| ())
            .unwrap_err()
    };
    let extended = chain_of(RENT, dad_token::address::TOKEN_2022_PROGRAM);
    assert!(matches!(open(&extended), Refusal::Unsupported(_)));
    let of_sol = Chain::default().with(POOL, PROGRAM, 1, pool_bytes(WRAPPED_SOL_MINT));
    assert!(matches!(open(&of_sol), Refusal::Degenerate(_)));
    open(&Chain::default());
    assert_eq!(MODULE.trading(Role::Pool, &pool_bytes(TOKEN)), Some(true));
    assert_eq!(
        MODULE.trading(Role::Pool, &pool_bytes(WRAPPED_SOL_MINT)),
        None
    );
}
