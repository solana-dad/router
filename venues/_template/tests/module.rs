//! The module, from the outside: a registry's view of it, and a pool
//! written by hand, held to the contract's checks (`dad_venue::check`).
//!
//! Template: a real module's tests open pools recorded from mainnet
//! (`data/README.md` says which, at which slot), hold every quote to what
//! the venue's program paid on the same accounts in the conformance bench
//! (`data/swaps.in`), and pin each refusal and decline with its reason. The
//! checks below stay: they are what a review runs first.

use std::collections::HashMap;
use std::sync::Arc;

use dad_token::address::TOKEN_PROGRAM;
use dad_venue::{
    check, Account, Accounts, Address, Candidate, Clock, Decline, Held, LegReq, Mode, Pool, Query,
    Refusal, Registry, Role, Venue, Walk,
};
use dad_venue_template::accounts::{PoolState, DISCRIMINATOR};
use dad_venue_template::program::{self, PROGRAM};
use dad_venue_template::MODULE;

const fn key(n: u8) -> Address {
    Address::new_from_array([n; 32])
}

const POOL: Address = key(1);
const BASE: Address = key(2);
const QUOTE: Address = key(3);
const BASE_VAULT: Address = key(4);
const QUOTE_VAULT: Address = key(5);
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

/// A pool account of the made-up program: `status` and a fee of 25 in
/// 10,000.
fn pool_bytes(status: u8, bump: u8) -> Vec<u8> {
    let mut d = vec![0u8; PoolState::LEN];
    d[..8].copy_from_slice(&DISCRIMINATOR);
    for (at, key) in [
        (PoolState::BASE_MINT_AT, BASE),
        (PoolState::QUOTE_MINT_AT, QUOTE),
        (PoolState::BASE_VAULT_AT, BASE_VAULT),
        (PoolState::QUOTE_VAULT_AT, QUOTE_VAULT),
    ] {
        d[at..at + 32].copy_from_slice(key.as_ref());
    }
    d[PoolState::FEE_NUMERATOR_AT..][..8].copy_from_slice(&25u64.to_le_bytes());
    d[PoolState::FEE_DENOMINATOR_AT..][..8].copy_from_slice(&10_000u64.to_le_bytes());
    d[PoolState::STATUS_AT] = status;
    d[PoolState::BUMP_AT] = bump;
    d
}

/// A token account of the token program: `mint`, `owner`, `amount`.
fn token_account(mint: &Address, owner: &Address, amount: u64) -> Vec<u8> {
    let mut d = vec![0u8; 165];
    d[..32].copy_from_slice(mint.as_ref());
    d[32..64].copy_from_slice(owner.as_ref());
    d[64..72].copy_from_slice(&amount.to_le_bytes());
    d[108] = 1;
    d
}

/// The pool with `status`, its vaults holding a million base and three
/// million quote.
fn chain(status: u8) -> Chain {
    let (authority, bump) =
        dad_token::pda::find(&[program::seed::AUTHORITY, POOL.as_ref()], &PROGRAM).unwrap();
    Chain::default()
        .with(POOL, PROGRAM, pool_bytes(status, bump))
        .with(
            BASE_VAULT,
            TOKEN_PROGRAM,
            token_account(&BASE, &authority, 1_000_000),
        )
        .with(
            QUOTE_VAULT,
            TOKEN_PROGRAM,
            token_account(&QUOTE, &authority, 3_000_000),
        )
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
    let chain = chain(0);
    let pool = opened(&chain);
    let quoted = pool
        .quote(&query(&chain, BASE, 10_000, Mode::ExactIn))
        .unwrap();
    let req = LegReq {
        trader: TRADER,
        recipient: TRADER,
        payer: PAYER,
        input: BASE,
        output: QUOTE,
        amount_in: 10_000,
        amount_out: quoted.amount,
        slippage_bps: 0,
        mode: Mode::ExactIn,
        walk_steps: None,
        walk: Walk::WIDEST,
    };
    check::descriptor(&MODULE, &*pool, &req, &OTHER_WALLET, &chain, &CLOCK).unwrap();
    check::bytes(&MODULE, &*pool, &chain, &CLOCK).unwrap();
}

/// No quote beats the spot answer, both ways, over a ladder of amounts.
#[test]
fn the_spot_answer_holds() {
    let chain = chain(0);
    let pool = opened(&chain);
    let ladder = [1, 10, 1_000, 10_000, 100_000, 999_999, u64::MAX];
    for input in [BASE, QUOTE] {
        check::spot(&*pool, &input, &ladder, Walk::WIDEST, &chain, &CLOCK).unwrap();
    }
}

/// What the pool works out is what it reads, on its accounts and on each
/// state one of them can move to.
#[test]
fn what_is_worked_out_is_what_is_read() {
    let chain = chain(0);
    let pool = opened(&chain);
    check::worked_out(&*pool, &[1, 1_000, 500_000], &chain, &CLOCK).unwrap();
}

/// A paused pool answers no quote, and its account says it does not trade.
#[test]
fn a_paused_pool_is_inactive() {
    let chain = chain(1);
    assert_eq!(MODULE.trading(Role::Pool, &pool_bytes(1, 0)), Some(false));
    let pool = opened(&chain);
    assert!(matches!(
        pool.quote(&query(&chain, BASE, 1_000, Mode::ExactIn)),
        Err(Refusal::Inactive(_))
    ));
}

/// The program pins no output: an exact-out quote is unsupported and an
/// exact-out leg is declined for its shape.
#[test]
fn an_exact_output_is_neither_quoted_nor_built() {
    let chain = chain(0);
    let pool = opened(&chain);
    assert!(matches!(
        pool.quote(&query(&chain, BASE, 1_000, Mode::ExactOut)),
        Err(Refusal::Unsupported(_))
    ));
    let req = LegReq {
        trader: TRADER,
        recipient: TRADER,
        payer: PAYER,
        input: BASE,
        output: QUOTE,
        amount_in: 1_000,
        amount_out: 1_000,
        slippage_bps: 0,
        mode: Mode::ExactOut,
        walk_steps: None,
        walk: Walk::WIDEST,
    };
    assert!(matches!(
        pool.leg(&req, &chain, &CLOCK),
        Err(Decline::ExactOutShape(_))
    ));
}

/// A vault the caller does not hold is refused with its address, never
/// priced as empty.
#[test]
fn a_vault_not_held_is_named() {
    let mut chain = chain(0);
    chain.held.remove(&QUOTE_VAULT);
    let pool = opened(&chain);
    assert_eq!(
        pool.quote(&query(&chain, BASE, 1_000, Mode::ExactIn)),
        Err(Refusal::NotHeld(QUOTE_VAULT))
    );
}

/// A vault the pool's authority does not hold is no reserve of the pool:
/// the program would refuse the swap, and the module prices nothing.
#[test]
fn a_vault_of_another_authority_is_refused() {
    let chain = chain(0).with(
        QUOTE_VAULT,
        TOKEN_PROGRAM,
        token_account(&QUOTE, &OTHER_WALLET, 3_000_000),
    );
    let pool = opened(&chain);
    assert!(matches!(
        pool.quote(&query(&chain, BASE, 1_000, Mode::ExactIn)),
        Err(Refusal::Degenerate(_))
    ));
}
