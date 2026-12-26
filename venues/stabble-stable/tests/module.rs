//! The module, from the outside: a registry's view of it and pools of two
//! tokens and of four written by hand, held to the contract's checks
//! (`dad_venue::check`); and an amplification that ramps, priced at the
//! clock, which no recorded pool did.

use std::collections::HashMap;
use std::sync::Arc;

use dad_token::address::TOKEN_PROGRAM;
use dad_venue::{
    check, Account, Accounts, Address, Candidate, Clock, Decline, Held, LegReq, Mode, Pool, Query,
    Refusal, Registry, Role, Venue, Walk,
};
use dad_venue_stabble_stable::accounts::{PoolState, VaultState, PREFIX, VAULT_PREFIX};
use dad_venue_stabble_stable::program::{PROGRAM, VAULT_PROGRAM};
use dad_venue_stabble_stable::MODULE;

const fn key(n: u8) -> Address {
    Address::new_from_array([n; 32])
}

const POOL: Address = key(1);
const MINT_A: Address = key(2);
const MINT_B: Address = key(3);
const VAULT: Address = key(4);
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

/// A pool account of the program: `active`, an amplification from
/// `initial` to `target` between `start` and `stop`, a fee of 0.04%, a
/// million of A against three million of B, six decimals each.
fn pool_bytes(active: bool, initial: u16, target: u16, start: i64, stop: i64) -> Vec<u8> {
    let mut d = vec![0u8; PoolState::LEN];
    d[..8].copy_from_slice(&PREFIX);
    d[PoolState::VAULT_AT..PoolState::VAULT_AT + 32].copy_from_slice(VAULT.as_ref());
    d[PoolState::ACTIVE_AT] = u8::from(active);
    d[PoolState::INITIAL_AMP_AT..PoolState::INITIAL_AMP_AT + 2]
        .copy_from_slice(&initial.to_le_bytes());
    d[PoolState::TARGET_AMP_AT..PoolState::TARGET_AMP_AT + 2]
        .copy_from_slice(&target.to_le_bytes());
    d[PoolState::RAMP_START_AT..PoolState::RAMP_START_AT + 8].copy_from_slice(&start.to_le_bytes());
    d[PoolState::RAMP_STOP_AT..PoolState::RAMP_STOP_AT + 8].copy_from_slice(&stop.to_le_bytes());
    d[PoolState::FEE_AT..PoolState::FEE_AT + 8].copy_from_slice(&400_000u64.to_le_bytes());
    d[PoolState::TOKENS_AT..PoolState::TOKENS_AT + 4].copy_from_slice(&2u32.to_le_bytes());
    for (at, mint, balance) in [
        (PoolState::MINT_A_AT, MINT_A, 1_000_000u64),
        (PoolState::MINT_B_AT, MINT_B, 3_000_000),
    ] {
        d[at..at + 32].copy_from_slice(mint.as_ref());
        d[at + 32] = 6;
        d[at + 33] = 1;
        d[at + 34..at + 42].copy_from_slice(&1_000u64.to_le_bytes());
        // Scaled to nine decimals.
        d[at + 42..at + 50].copy_from_slice(&(balance * 1_000_000_000).to_le_bytes());
    }
    d
}

/// A vault of the vault program: `active`, the bump of its authority.
fn vault_bytes(active: bool) -> Vec<u8> {
    let (_, bump) =
        dad_token::pda::find(&[b"vault_authority", VAULT.as_ref()], &VAULT_PROGRAM).unwrap();
    let mut d = vec![0u8; 147];
    d[..8].copy_from_slice(&VAULT_PREFIX);
    d[VaultState::WITHDRAW_AUTHORITY_AT..VaultState::WITHDRAW_AUTHORITY_AT + 32]
        .copy_from_slice(key(5).as_ref());
    d[VaultState::AUTHORITY_BUMP_AT] = bump;
    d[VaultState::ACTIVE_AT] = u8::from(active);
    d[VaultState::BENEFICIARY_AT..VaultState::BENEFICIARY_AT + 32].copy_from_slice(key(6).as_ref());
    d
}

/// A mint of the token program, of six decimals.
fn mint_bytes() -> Vec<u8> {
    let mut d = vec![0u8; 82];
    d[44] = 6;
    d[45] = 1;
    d
}

fn chain_of(pool: Vec<u8>, vault_active: bool) -> Chain {
    Chain::default()
        .with(POOL, PROGRAM, pool)
        .with(VAULT, VAULT_PROGRAM, vault_bytes(vault_active))
        .with(MINT_A, TOKEN_PROGRAM, mint_bytes())
        .with(MINT_B, TOKEN_PROGRAM, mint_bytes())
}

fn chain() -> Chain {
    chain_of(pool_bytes(true, 100, 100, 0, 0), true)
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
/// another mint, a paused pool or vault, a vault not held.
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
    let paused = chain_of(pool_bytes(false, 100, 100, 0, 0), true);
    let pool = opened(&paused);
    assert!(matches!(
        pool.quote(&query(&paused, MINT_A, 1_000, Mode::ExactIn)),
        Err(Refusal::Inactive(_))
    ));
    assert_eq!(
        MODULE.trading(Role::Pool, &pool_bytes(false, 100, 100, 0, 0)),
        Some(false)
    );
    let vault_paused = chain_of(pool_bytes(true, 100, 100, 0, 0), false);
    let pool = opened(&vault_paused);
    assert!(matches!(
        pool.quote(&query(&vault_paused, MINT_A, 1_000, Mode::ExactIn)),
        Err(Refusal::Inactive(_))
    ));
    let mut thin = chain.clone();
    thin.held.remove(&VAULT);
    let pool = opened(&thin);
    assert_eq!(
        pool.quote(&query(&thin, MINT_A, 1_000, Mode::ExactIn)),
        Err(Refusal::NotHeld(VAULT))
    );
}

/// **A ramp prices at the clock**, by whole minutes: a hundred minutes
/// into a ramp of two hundred from 100 to 200, a swap pays as at 150;
/// once the ramp is over, as at 200; and before it starts, as at 100.
#[test]
fn the_ramp_prices_at_the_clock() {
    let paid = |held: &Chain| {
        opened(held)
            .quote(&query(held, MINT_A, 900_000_000_000, Mode::ExactIn))
            .unwrap()
            .amount
    };
    let flat = |amp: u16| paid(&chain_of(pool_bytes(true, amp, amp, 0, 0), true));
    let now = CLOCK.unix_timestamp;
    // A hundred minutes and 59 seconds in: the minute not yet whole.
    let ramping = chain_of(
        pool_bytes(true, 100, 200, now - 6_059, now - 6_059 + 12_000),
        true,
    );
    assert_eq!(paid(&ramping), flat(150));
    let over = chain_of(pool_bytes(true, 100, 200, now - 200, now - 100), true);
    assert_eq!(paid(&over), flat(200));
    let ahead = chain_of(pool_bytes(true, 100, 200, now + 100, now + 200), true);
    assert_eq!(paid(&ahead), flat(100));
    assert_ne!(flat(100), flat(150));
    assert_ne!(flat(150), flat(200));
}

/// **A pool of four trades each two of its tokens**: six pairs, each found
/// by its mints, quoted both ways on the balances of all four, and opened
/// again as itself.
#[test]
fn a_pool_of_four_is_a_pool_a_pair() {
    // Not a whole unit of the balances: a trade that only swaps two of them
    // pays one for one whatever the others are.
    const TRADED: u64 = 700_000_000_000;
    let mints = [MINT_A, MINT_B, key(7), key(8)];
    let mut d = pool_bytes(true, 100, 100, 0, 0);
    // A few bytes more than its tokens, as some pools have.
    d.resize(PoolState::LEN + 2 * PoolState::TOKEN_LEN + 16, 0);
    d[PoolState::TOKENS_AT] = 4;
    for (place, (mint, balance)) in mints.iter().zip([1u64, 3, 2, 5]).enumerate() {
        let at = PoolState::mint_at(place);
        d.copy_within(
            PoolState::MINT_A_AT + 32..PoolState::MINT_A_AT + 42,
            at + 32,
        );
        d[at..at + 32].copy_from_slice(mint.as_ref());
        d[at + 42..at + 50].copy_from_slice(&(balance * 1_000_000_000_000_000).to_le_bytes());
    }
    let chain = chain_of(d.clone(), true)
        .with(mints[2], TOKEN_PROGRAM, mint_bytes())
        .with(mints[3], TOKEN_PROGRAM, mint_bytes());
    assert_eq!(MODULE.pairs(&d), 6);
    assert!(MODULE.names_pair(Role::Pool, &d, 6).is_none());
    for mint in &mints {
        let found = MODULE.scan(mint);
        assert!(found.iter().any(|scan| scan.matches(&PROGRAM, &d)));
    }
    check::bytes(&MODULE, &*opened(&chain), &chain, &CLOCK).unwrap();
    let ladder = [1, 1_000, 100_000_000, 999_999_999_999];
    // The same pool with less of its last token.
    let mut less = d.clone();
    let last = PoolState::mint_at(3) + 42;
    less[last..last + 8].copy_from_slice(&1_000_000_000_000_000u64.to_le_bytes());
    let other = chain.clone().with(POOL, PROGRAM, less);
    for pair in 0..6 {
        let at = Candidate {
            pair,
            ..Candidate::account(POOL)
        };
        let pool = MODULE.open(&at, &chain).unwrap();
        let [first, second] = MODULE.names_pair(Role::Pool, &d, pair).unwrap().mints;
        assert_eq!(
            (pool.pair().base.mint, pool.pair().quote.mint),
            (first, second)
        );
        let again = pool.reopen(&other).unwrap().unwrap();
        assert_eq!(again.pair(), pool.pair());
        for (input, output) in [(first, second), (second, first)] {
            check::spot(&*pool, &input, &ladder, Walk::WIDEST, &chain, &CLOCK).unwrap();
            let quoted = pool
                .quote(&query(&chain, input, TRADED, Mode::ExactIn))
                .unwrap();
            assert_eq!(quoted.fee_mint, output);
            let moved = again
                .quote(&query(&other, input, TRADED, Mode::ExactIn))
                .unwrap();
            assert_ne!(moved.amount, quoted.amount, "{pair}: priced on all four");
        }
        check::worked_out(&*pool, &ladder, &chain, &CLOCK).unwrap();
    }
}

/// **The vault is shared**, the pool and its mints are not: one paused
/// stops the pool opened before.
///
/// Red (not shared, the trait's default): each write of a vault opened
/// every pool that sits in it again.
#[test]
fn the_vault_is_shared_and_read_as_it_is() {
    let pool = opened(&chain());
    assert!(pool.shared(&VAULT));
    for key in [POOL, MINT_A, MINT_B] {
        assert!(!pool.shared(&key), "{key}");
    }
    let paused = chain_of(pool_bytes(true, 100, 100, 0, 0), false);
    assert!(matches!(
        pool.quote(&query(&paused, MINT_A, 1_000, Mode::ExactIn)),
        Err(Refusal::Inactive(_))
    ));
}
