//! The module, from the outside: a registry's view of it, a pool written
//! by hand, and the pools recorded from mainnet (`data/README.md`), held
//! to the contract's checks (`dad_venue::check`) and to what the venue's
//! program paid on the same accounts in the conformance bench
//! (`data/swaps.in`).

use std::collections::HashMap;
use std::sync::Arc;

use dad_token::address::TOKEN_PROGRAM;
use dad_venue::{
    check, Account, Accounts, Address, Candidate, Clock, Decline, Held, LegReq, Mode, Pool, Query,
    Refusal, Registry, Role, Venue, Walk,
};
use dad_venue_saber::accounts::PoolState;
use dad_venue_saber::program::{self, PROGRAM};
use dad_venue_saber::{SaberPool, MODULE};

const fn key(n: u8) -> Address {
    Address::new_from_array([n; 32])
}

const POOL: Address = key(1);
const MINT_A: Address = key(2);
const MINT_B: Address = key(3);
const VAULT_A: Address = key(4);
const VAULT_B: Address = key(5);
const ADMIN_A: Address = key(6);
const ADMIN_B: Address = key(7);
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

/// A pool account of the program: `paused`, an amplification ramping from
/// 100 to 200 between `start` and `stop`, a fee of 4 in 10,000, half of it
/// the admin's.
fn pool_bytes(nonce: u8, paused: bool, start: i64, stop: i64) -> Vec<u8> {
    let mut d = vec![0u8; PoolState::LEN];
    d[0] = 1;
    d[PoolState::PAUSED_AT] = u8::from(paused);
    d[PoolState::NONCE_AT] = nonce;
    for (at, word) in [
        (PoolState::INITIAL_AMP_AT, 100u64.to_le_bytes()),
        (PoolState::TARGET_AMP_AT, 200u64.to_le_bytes()),
        (PoolState::START_RAMP_AT, start.to_le_bytes()),
        (PoolState::STOP_RAMP_AT, stop.to_le_bytes()),
    ] {
        d[at..at + 8].copy_from_slice(&word);
    }
    for (at, key) in [
        (PoolState::VAULT_A_AT, VAULT_A),
        (PoolState::VAULT_B_AT, VAULT_B),
        (PoolState::MINT_A_AT, MINT_A),
        (PoolState::MINT_B_AT, MINT_B),
        (PoolState::ADMIN_FEES_A_AT, ADMIN_A),
        (PoolState::ADMIN_FEES_B_AT, ADMIN_B),
    ] {
        d[at..at + 32].copy_from_slice(key.as_ref());
    }
    for (i, word) in [1u64, 2, 0, 1, 4, 10_000, 0, 1].iter().enumerate() {
        let at = PoolState::FEES_AT + 8 * i;
        d[at..at + 8].copy_from_slice(&word.to_le_bytes());
    }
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

/// The pool, its vaults holding a million A and three million B, its ramp
/// from `start` to `stop`.
fn chain_of(paused: bool, start: i64, stop: i64) -> Chain {
    let (authority, nonce) = dad_token::pda::find(&[POOL.as_ref()], &PROGRAM).unwrap();
    assert_eq!(program::authority(&POOL, nonce), Some(authority));
    Chain::default()
        .with(POOL, PROGRAM, pool_bytes(nonce, paused, start, stop))
        .with(
            VAULT_A,
            TOKEN_PROGRAM,
            token_account(&MINT_A, &authority, 1_000_000),
        )
        .with(
            VAULT_B,
            TOKEN_PROGRAM,
            token_account(&MINT_B, &authority, 3_000_000),
        )
        .with(ADMIN_A, TOKEN_PROGRAM, token_account(&MINT_A, &key(9), 0))
        .with(ADMIN_B, TOKEN_PROGRAM, token_account(&MINT_B, &key(9), 0))
}

fn chain() -> Chain {
    chain_of(false, 0, 0)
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
    let chain = chain();
    let pool = opened(&chain);
    for (input, output) in [(MINT_A, MINT_B), (MINT_B, MINT_A)] {
        let quoted = pool
            .quote(&query(&chain, input, 10_000, Mode::ExactIn))
            .unwrap();
        let req = request(input, output, 10_000, quoted.amount, Mode::ExactIn);
        check::descriptor(&MODULE, &*pool, &req, &OTHER_WALLET, &chain, &CLOCK).unwrap();
    }
    check::bytes(&MODULE, &*pool, &chain, &CLOCK).unwrap();
}

/// No quote beats the spot answer, both ways, over a ladder of amounts;
/// and a pool worked out answers as one that reads.
#[test]
fn the_spot_answer_and_the_worked_out_pool_hold() {
    let chain = chain();
    let pool = opened(&chain);
    let ladder = [1, 3, 10, 1_000, 10_049, 100_000, 999_999, u64::MAX];
    for input in [MINT_A, MINT_B] {
        check::spot(&*pool, &input, &ladder, Walk::WIDEST, &chain, &CLOCK).unwrap();
    }
    check::worked_out(&*pool, &ladder, &chain, &CLOCK).unwrap();
}

/// What the program cannot do or does not do now: zero, an exact output,
/// a paused pool, a clock before the ramp, an account not held.
#[test]
fn each_refusal_says_why() {
    let chain = chain();
    let pool = opened(&chain);
    assert!(matches!(
        pool.quote(&query(&chain, MINT_A, 0, Mode::ExactIn)),
        Err(Refusal::Degenerate(_))
    ));
    assert!(matches!(
        pool.quote(&query(&chain, MINT_A, 1_000, Mode::ExactOut)),
        Err(Refusal::Unsupported(_))
    ));
    assert!(matches!(
        pool.quote(&query(&chain, key(99), 1_000, Mode::ExactIn)),
        Err(Refusal::NotThePool)
    ));
    let req = request(MINT_A, MINT_B, 1_000, 900, Mode::ExactOut);
    assert!(matches!(
        pool.leg(&req, &chain, &CLOCK),
        Err(Decline::ExactOutShape(_))
    ));
    let paused = chain_of(true, 0, 0);
    let pool = opened(&paused);
    assert!(matches!(
        pool.quote(&query(&paused, MINT_A, 1_000, Mode::ExactIn)),
        Err(Refusal::Inactive(_))
    ));
    assert_eq!(
        MODULE.trading(Role::Pool, &pool_bytes(255, true, 0, 0)),
        Some(false)
    );
    let ahead = chain_of(false, CLOCK.unix_timestamp + 1, CLOCK.unix_timestamp + 100);
    let pool = opened(&ahead);
    assert!(matches!(
        pool.quote(&query(&ahead, MINT_A, 1_000, Mode::ExactIn)),
        Err(Refusal::Degenerate(_))
    ));
    let mut thin = chain.clone();
    thin.held.remove(&ADMIN_B);
    let pool = opened(&thin);
    assert_eq!(
        pool.quote(&query(&thin, MINT_A, 1_000, Mode::ExactIn)),
        Err(Refusal::NotHeld(ADMIN_B))
    );
    // The other way pays into A's admin-fee account, which is held.
    assert!(pool
        .quote(&query(&thin, MINT_B, 1_000, Mode::ExactIn))
        .is_ok());
}

/// **A ramp prices at the clock**: half way up from 100 to 200, a swap
/// pays as at 150, and once the ramp is over as at 200, which the pool
/// worked out with its reserves.
#[test]
fn the_ramp_prices_at_the_clock() {
    let half = |held: &Chain, now: i64| {
        let clock = Clock {
            unix_timestamp: now,
            ..CLOCK
        };
        opened(held)
            .quote(&Query {
                clock: &clock,
                ..query(held, MINT_A, 100_000, Mode::ExactIn)
            })
            .unwrap()
            .amount
    };
    let start = CLOCK.unix_timestamp - 50;
    let ramping = chain_of(false, start, start + 100);
    let flat = |amp: u64| {
        let mut bytes = pool_bytes(
            dad_token::pda::find(&[POOL.as_ref()], &PROGRAM).unwrap().1,
            false,
            0,
            0,
        );
        bytes[PoolState::TARGET_AMP_AT..][..8].copy_from_slice(&amp.to_le_bytes());
        let chain = chain_of(false, 0, 0).with(POOL, PROGRAM, bytes);
        half(&chain, CLOCK.unix_timestamp)
    };
    assert_eq!(half(&ramping, CLOCK.unix_timestamp), flat(150));
    assert_eq!(half(&ramping, start + 100), flat(200));
    assert_ne!(flat(150), flat(200));
}

/// A swap the program ran in the conformance bench (`data/swaps.in`): the
/// pool, whether A goes in, the amount, and what reached the recipient and
/// the fee the module stated.
type Swap = (&'static str, bool, u64, Result<(u64, u64), &'static str>);

const SWAPS: &[Swap] = &include!("data/swaps.in");

/// A recorded pool: its name, its address, its clock and its accounts.
type Recorded = (
    &'static str,
    &'static str,
    (u64, i64, u64),
    &'static [(&'static str, &'static str, &'static [u8])],
);

const POOLS: &[Recorded] = &include!("data/cases.in");

fn address(text: &str) -> Address {
    text.parse().unwrap()
}

/// A recorded pool, as a caller holding its accounts sees it.
fn recorded(name: &str) -> (Address, Chain, Clock) {
    let (_, pool, (slot, unix_timestamp, epoch), accounts) = POOLS
        .iter()
        .find(|(n, ..)| *n == name)
        .unwrap_or_else(|| panic!("no recorded pool {name}"));
    let chain = accounts
        .iter()
        .fold(Chain::default(), |chain, (key, owner, data)| {
            chain.with(address(key), address(owner), data.to_vec())
        });
    let clock = Clock {
        slot: *slot,
        unix_timestamp: *unix_timestamp,
        epoch: *epoch,
    };
    (address(pool), chain, clock)
}

/// **Every quote of a recorded pool is what the program paid on the same
/// accounts**, to the atom, with the fee; and where the module has no
/// number the program refused the swap, or it was past a transaction.
#[test]
fn every_recorded_swap_is_quoted_as_the_program_paid() {
    let mut held = 0;
    for (name, a_in, amount, paid) in SWAPS {
        let (key, chain, clock) = recorded(name);
        let pool = SaberPool::at(key, &chain).unwrap();
        let state = pool.state();
        let input = if *a_in { state.a.mint } else { state.b.mint };
        let quoted = pool.quote(&Query {
            accounts: &chain,
            clock: &clock,
            input,
            amount: *amount,
            mode: Mode::ExactIn,
            walk: Walk::WIDEST,
        });
        let what = format!("{name}: {amount}, A in: {a_in}");
        match (paid, quoted) {
            (Ok((out, fee)), Ok(quoted)) => {
                assert_eq!((quoted.amount, quoted.fee_amount), (*out, *fee), "{what}")
            }
            (Err("no_depth"), Err(Refusal::NoDepth)) => {}
            (Err("unsupported"), Err(Refusal::Unsupported(_))) => {}
            (paid, quoted) => panic!("{what}: paid {paid:?}, quoted {quoted:?}"),
        }
        held += 1;
    }
    assert_eq!(held, 96);
}

/// The contract's checks on every recorded pool, both ways.
#[test]
fn every_recorded_pool_holds_the_checks() {
    for (name, ..) in POOLS {
        let (key, chain, clock) = recorded(name);
        let pool = MODULE.open(&Candidate::account(key), &chain).unwrap();
        check::bytes(&MODULE, &*pool, &chain, &clock).unwrap_or_else(|why| panic!("{name}: {why}"));
        check::worked_out(&*pool, &[1, 1_000_000, 1_000_000_000], &chain, &clock)
            .unwrap_or_else(|why| panic!("{name}: {why}"));
        if *name != "paused" {
            let pair = pool.pair();
            for input in [pair.base.mint, pair.quote.mint] {
                check::spot(
                    &*pool,
                    &input,
                    &[1, 1_000, 1_000_000, 1_000_000_000],
                    Walk::WIDEST,
                    &chain,
                    &clock,
                )
                .unwrap_or_else(|why| panic!("{name}: {input}: {why}"));
            }
        }
    }
}
