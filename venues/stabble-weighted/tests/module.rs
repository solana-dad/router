//! The module, from the outside: a registry's view of it and pools of two
//! tokens and of three written by hand, held to the contract's checks
//! (`dad_venue::check`), whose power takes roots one way and none the
//! other.

use std::collections::HashMap;
use std::sync::Arc;

use dad_token::address::TOKEN_PROGRAM;
use dad_venue::{
    check, Account, Accounts, Address, Candidate, Clock, Decline, Held, LegReq, Mode, Pool, Query,
    Refusal, Registry, Role, Venue, Walk,
};
use dad_venue_stabble_stable::accounts::{VaultState, VAULT_PREFIX};
use dad_venue_stabble_weighted::accounts::{PoolState, PREFIX};
use dad_venue_stabble_weighted::program::{PROGRAM, VAULT_PROGRAM};
use dad_venue_stabble_weighted::MODULE;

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

/// A pool account of the program: `active`, 80 of a hundred A and 20 B,
/// a fee of 2%, a million of A against three million of B, six decimals
/// each.
fn pool_bytes(active: bool) -> Vec<u8> {
    let mut d = vec![0u8; PoolState::LEN];
    d[..8].copy_from_slice(&PREFIX);
    d[PoolState::VAULT_AT..PoolState::VAULT_AT + 32].copy_from_slice(VAULT.as_ref());
    d[PoolState::ACTIVE_AT] = u8::from(active);
    d[PoolState::FEE_AT..PoolState::FEE_AT + 8].copy_from_slice(&20_000_000u64.to_le_bytes());
    d[PoolState::TOKENS_AT..PoolState::TOKENS_AT + 4].copy_from_slice(&2u32.to_le_bytes());
    for (at, mint, balance, weight) in [
        (PoolState::MINT_A_AT, MINT_A, 1_000_000u64, 800_000_000u64),
        (PoolState::MINT_B_AT, MINT_B, 3_000_000, 200_000_000),
    ] {
        d[at..at + 32].copy_from_slice(mint.as_ref());
        d[at + 32] = 6;
        d[at + 33] = 1;
        d[at + 34..at + 42].copy_from_slice(&1_000u64.to_le_bytes());
        // Scaled to nine decimals.
        d[at + 42..at + 50].copy_from_slice(&(balance * 1_000_000_000).to_le_bytes());
        d[at + 50..at + 58].copy_from_slice(&weight.to_le_bytes());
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
    chain_of(pool_bytes(true), true)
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
    // Below the power's own quantum a sale is worth nothing.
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
/// another mint, more than 30% of a balance, a paused pool or vault, a
/// vault not held.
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
    let most = 300_000_000_000;
    assert!(pool
        .quote(&query(&chain, MINT_A, most, Mode::ExactIn))
        .is_ok());
    assert_eq!(
        pool.quote(&query(&chain, MINT_A, most + 1, Mode::ExactIn)),
        Err(Refusal::NoDepth)
    );
    let req = request(MINT_A, MINT_B, 1_000, 900, Mode::ExactOut);
    assert!(matches!(
        pool.leg(&req, &chain, &CLOCK),
        Err(Decline::ExactOutShape(_))
    ));
    let paused = chain_of(pool_bytes(false), true);
    let pool = opened(&paused);
    assert!(matches!(
        pool.quote(&query(&paused, MINT_A, 1_000, Mode::ExactIn)),
        Err(Refusal::Inactive(_))
    ));
    assert_eq!(MODULE.trading(Role::Pool, &pool_bytes(false)), Some(false));
    let vault_paused = chain_of(pool_bytes(true), false);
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

/// **A pool of three trades each two of its tokens**: three pairs, each
/// found by its mints, quoted both ways on its own two tokens whatever the
/// third has, and opened again as itself.
#[test]
fn a_pool_of_three_is_a_pool_a_pair() {
    const TRADED: u64 = 700_000_000;
    let mints = [MINT_A, MINT_B, key(7)];
    let of = |balances: [u64; 3]| {
        let mut d = pool_bytes(true);
        // A few bytes more than its tokens, as some pools have.
        d.resize(PoolState::LEN + PoolState::TOKEN_LEN + 16, 0);
        d[PoolState::TOKENS_AT] = 3;
        let weights = [600_000_000u64, 150_000_000, 250_000_000];
        for (place, ((mint, balance), weight)) in
            mints.iter().zip(balances).zip(weights).enumerate()
        {
            let at = PoolState::mint_at(place);
            let first = PoolState::MINT_A_AT;
            d.copy_within(first + 32..first + 42, at + 32);
            d[at..at + 32].copy_from_slice(mint.as_ref());
            d[at + 42..at + 50].copy_from_slice(&(balance * 1_000_000_000_000).to_le_bytes());
            d[at + 50..at + 58].copy_from_slice(&weight.to_le_bytes());
        }
        d
    };
    let d = of([100, 300, 200]);
    let chain = chain_of(d.clone(), true).with(mints[2], TOKEN_PROGRAM, mint_bytes());
    assert_eq!(MODULE.pairs(&d), 3);
    assert!(MODULE.names_pair(Role::Pool, &d, 3).is_none());
    for mint in &mints {
        let found = MODULE.scan(mint);
        assert!(found.iter().any(|scan| scan.matches(&PROGRAM, &d)));
    }
    check::bytes(&MODULE, &*opened(&chain), &chain, &CLOCK).unwrap();
    let ladder = [1, 1_000, 10_049, 100_000_000, 999_999_999, u64::MAX];
    for (pair, third) in [2, 1, 0].into_iter().enumerate() {
        let at = Candidate {
            pair: pair as u16,
            ..Candidate::account(POOL)
        };
        let pool = MODULE.open(&at, &chain).unwrap();
        let [first, second] = MODULE.names_pair(Role::Pool, &d, at.pair).unwrap().mints;
        assert_eq!(
            (pool.pair().base.mint, pool.pair().quote.mint),
            (first, second)
        );
        // The same pool with less of the token the pair does not trade.
        let mut balances = [100, 300, 200];
        balances[third] = 10;
        let other = chain.clone().with(POOL, PROGRAM, of(balances));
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
            assert_eq!(moved.amount, quoted.amount, "{pair}: priced on its two");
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
    let paused = chain_of(pool_bytes(true), false);
    assert!(matches!(
        pool.quote(&query(&paused, MINT_A, 1_000, Mode::ExactIn)),
        Err(Refusal::Inactive(_))
    ));
}
