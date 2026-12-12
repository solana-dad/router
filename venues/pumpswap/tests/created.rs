//! **A pool opened from the transaction its `create_pool` ran in**,
//! reading no account of its own, nor its vaults, nor its mints where the
//! transaction shows them: Pump.fun's migrations of mainnet
//! (`tests/data/created/`, see the folder's README), and the first buys
//! on their pools, which the program priced: the pool opened from the
//! migration pays each at the program's number, to the atom.

use std::collections::HashMap;
use std::sync::Arc;

use dad_frame::{Atoms, SignedAtoms};
use dad_token::address::{TOKEN_2022_PROGRAM, TOKEN_PROGRAM, WRAPPED_SOL_MINT};
use dad_venue::{Account, Address, Clock, Mode, Pool, Query, Quoted, Refusal, Walk};
use dad_venue_pumpswap::frame::{Created, State, TypedClosure};
use dad_venue_pumpswap::program::{FEE_CONFIG, FEE_PROGRAM, GLOBAL_CONFIG, PROGRAM};
use dad_venue_pumpswap::{CreatorRate, PumpSwapPool};
use serde_json::Value;

type Chain = HashMap<Address, Account>;

fn file(name: &str) -> Vec<u8> {
    std::fs::read(format!("{}/tests/data/{name}", env!("CARGO_MANIFEST_DIR"))).unwrap()
}

fn hex(text: &str) -> Vec<u8> {
    (0..text.len())
        .step_by(2)
        .map(|at| u8::from_str_radix(&text[at..at + 2], 16).unwrap())
        .collect()
}

fn with(chain: &mut Chain, key: Address, owner: Address, data: Vec<u8>) {
    chain.insert(
        key,
        Account {
            data: Arc::from(data),
            owner,
            lamports: 1,
        },
    );
}

/// The program's config, and the fee program's as mainnet held it at
/// these migrations: what any pool's quotes read. No pool, no vault and
/// no mint.
fn configs() -> Chain {
    let mut chain = Chain::new();
    with(
        &mut chain,
        GLOBAL_CONFIG,
        PROGRAM,
        file("global-config.bin"),
    );
    with(
        &mut chain,
        FEE_CONFIG,
        FEE_PROGRAM,
        file("created/fee-config.bin"),
    );
    chain
}

/// The supply of every Pump.fun coin when its curve could still mint:
/// its mint can mint no more.
const PUMP_SUPPLY: u64 = 1_000_000_000_000_000;

struct Migration {
    pool: Address,
    closure: TypedClosure,
    created: Created,
    slot: u64,
}

fn migration(name: &str) -> Migration {
    let v: Value = serde_json::from_slice(&file(&format!("created/{name}.json"))).unwrap();
    let accounts: Vec<Address> = v["createPoolAccounts"]
        .as_array()
        .unwrap()
        .iter()
        .map(|k| k.as_str().unwrap().parse().unwrap())
        .collect();
    let data = hex(v["createPoolData"].as_str().unwrap());
    let decimals = |field: &str| v[field].as_u64().unwrap() as u8;
    let closure = TypedClosure::of_create_pool(
        &data,
        &accounts,
        decimals("baseDecimals"),
        decimals("quoteDecimals"),
    )
    .unwrap();
    let (base_in, quote_in, creator_fee_bps) = Created::of_create_pool(&data).unwrap();
    Migration {
        pool: accounts[0],
        closure,
        created: Created {
            base_in,
            quote_in,
            base_vault_after: v["baseVaultAfter"].as_u64(),
            quote_vault_after: v["quoteVaultAfter"].as_u64(),
            creator_fee_bps,
            lamports: v["poolLamportsAfter"].as_u64().unwrap(),
            data_len: v["poolSpace"].as_u64().unwrap() as usize,
            supply_ceiling: Some(PUMP_SUPPLY),
        },
        slot: v["slot"].as_u64().unwrap(),
    }
}

fn clock(slot: u64) -> Clock {
    Clock {
        slot: slot + 1,
        unix_timestamp: 1_790_000_000,
        epoch: slot / 432_000,
    }
}

fn buy(
    pool: &dyn Pool,
    chain: &Chain,
    slot: u64,
    input: Address,
    spend: u64,
) -> Result<Quoted, Refusal> {
    pool.quote(&Query {
        accounts: chain,
        clock: &clock(slot),
        input,
        amount: spend,
        mode: Mode::ExactIn,
        walk: Walk::WIDEST,
    })
}

/// **A migration with a boost**: `create_pool` put 84.99 SOL in, and the
/// boost moved 17.58 of it from the vault into the virtual reserve. The
/// first buy on the pool, the next slot (`zEKRALL6…`): 0.1995 SOL bought
/// 478,556,260,554 at 125 basis points, 2 + 93 + 30, its event's.
#[test]
fn the_first_buy_after_a_boosted_migration_is_the_programs() {
    let m = migration("pump-boost");
    assert_eq!(
        m.pool,
        Address::from_str_const("8TKphAhrgz9EMG29Vepk1rAkDJfW69UFe4Yb1xadBhnR")
    );
    assert_eq!(m.closure.base_token_program, TOKEN_2022_PROGRAM);
    assert_eq!(m.closure.quote_token_program, TOKEN_PROGRAM);
    assert!(!m.closure.is_mayhem_mode && !m.closure.is_cashback);
    assert_eq!(m.created.creator_fee_bps, 0);
    let state = m.created.state();
    assert_eq!(state.base_reserve, Atoms(206_900_000_000_000));
    assert_eq!(
        (state.quote_reserve, state.virtual_quote_reserves),
        (Atoms(67_405_854_788), Some(SignedAtoms(17_584_505_554)))
    );
    let pool = PumpSwapPool::created(m.pool, &m.closure, &m.created, &configs()).unwrap();
    let quoted = buy(&pool, &configs(), m.slot, WRAPPED_SOL_MINT, 199_500_000).unwrap();
    assert_eq!(quoted.amount, 478_556_260_554);
}

/// **A migration after Pump's upgrade of 2 October 2026**, and the first buy
/// on its pool, the next transaction of the block (`5mtaSiJU…`): 1 SOL
/// in, 2,376,720,170,421 out.
#[test]
fn the_first_buy_after_the_upgrade_is_the_programs() {
    let m = migration("pump-after-upgrade");
    let pool = PumpSwapPool::created(m.pool, &m.closure, &m.created, &configs()).unwrap();
    let quoted = buy(&pool, &configs(), m.slot, WRAPPED_SOL_MINT, 1_000_000_000).unwrap();
    assert_eq!(quoted.amount, 2_376_720_170_421);
}

/// **The same pool a few trades later** (`2swS7uRU…`, the same slot): on
/// its event's reserves before, 20,000 lamports bought 48,581,866. The
/// pool the migration opened, moved to that state, is the pool of its
/// frames there.
#[test]
fn the_pool_moved_to_a_later_state_is_the_programs() {
    let m = migration("pump-boost");
    let pool = PumpSwapPool::created(m.pool, &m.closure, &m.created, &configs()).unwrap();
    let later = State {
        base_reserve: Atoms(207_973_552_750_637),
        quote_reserve: Atoms(66_967_303_564),
        virtual_quote_reserves: Some(SignedAtoms(17_584_505_554)),
    };
    let moved = pool.with_state(&later, CreatorRate::Known(0)).unwrap();
    let quoted = buy(&moved, &configs(), m.slot, WRAPPED_SOL_MINT, 20_000).unwrap();
    assert_eq!(quoted.amount, 48_581_866);
}

/// **What the pool reads of its coin's mint**: nothing, where the
/// transaction shows the migration moved the coin whole into the vault
/// and the supply cannot have grown past the ceiling of a market cap's
/// first tier. A vault whose balance after is not what the call put in
/// shows nothing: the mint is read at every quote, and named where it is
/// not held. A ceiling past the first tier reads the mint's supply.
#[test]
fn the_coins_mint_is_read_only_where_the_transaction_does_not_show_it() {
    let m = migration("pump-boost");
    let chain = configs();
    let mint = m.closure.base_mint;
    let pool = PumpSwapPool::created(m.pool, &m.closure, &m.created, &chain).unwrap();
    assert!(buy(&pool, &chain, m.slot, WRAPPED_SOL_MINT, 199_500_000).is_ok());
    let unshown = Created {
        base_vault_after: Some(m.created.base_in - 1),
        ..m.created
    };
    let pool = PumpSwapPool::created(m.pool, &m.closure, &unshown, &chain).unwrap();
    assert_eq!(
        buy(&pool, &chain, m.slot, WRAPPED_SOL_MINT, 199_500_000),
        Err(Refusal::NotHeld(mint))
    );
    let unbounded = Created {
        supply_ceiling: None,
        ..m.created
    };
    let pool = PumpSwapPool::created(m.pool, &m.closure, &unbounded, &chain).unwrap();
    assert_eq!(
        buy(&pool, &chain, m.slot, WRAPPED_SOL_MINT, 199_500_000),
        Err(Refusal::NotHeld(mint))
    );
    // A ceiling ten times over puts the market cap past the first tier's
    // 420 SOL: which row is charged is the mint's to say.
    let past = Created {
        supply_ceiling: Some(10 * PUMP_SUPPLY),
        ..m.created
    };
    let pool = PumpSwapPool::created(m.pool, &m.closure, &past, &chain).unwrap();
    assert_eq!(
        buy(&pool, &chain, m.slot, WRAPPED_SOL_MINT, 199_500_000),
        Err(Refusal::NotHeld(mint))
    );
}

/// **A Mayhem coin's migration**: no boost, the vault the whole quote, and
/// the market cap on the program's fixed supply, whatever the mint holds.
/// **A Custom Pairs curve's**: the pool's own creator rate, 200, the
/// call's.
#[test]
fn a_mayhem_and_a_custom_pairs_migration_open_as_the_call_made_them() {
    let m = migration("pump-mayhem");
    assert!(m.closure.is_mayhem_mode);
    assert_eq!(
        m.created.state().virtual_quote_reserves,
        Some(SignedAtoms(0))
    );
    let unbounded = Created {
        supply_ceiling: None,
        ..m.created
    };
    let pool = PumpSwapPool::created(m.pool, &m.closure, &unbounded, &configs()).unwrap();
    assert!(buy(&pool, &configs(), m.slot, WRAPPED_SOL_MINT, 10_000_000).is_ok());

    let m = migration("pump-custom-quote");
    assert_eq!(
        m.closure.quote_mint,
        Address::from_str_const("A7bdiYdS5GjqGFtxf17ppRHtDKPkkRqbKtR27dxvQXaS")
    );
    assert_eq!(m.created.creator_fee_bps, 200);
    assert!(PumpSwapPool::created(m.pool, &m.closure, &m.created, &configs()).is_ok());
}

/// The pool from a typed closure is the pool from the closure's text.
#[test]
fn the_typed_closure_is_the_closures_text() {
    let m = migration("pump-boost");
    let t = m.closure;
    let text = dad_venue_pumpswap::frame::Closure {
        base_mint: t.base_mint.to_string(),
        quote_mint: t.quote_mint.to_string(),
        pool_base_vault: t.pool_base_vault.to_string(),
        pool_quote_vault: t.pool_quote_vault.to_string(),
        coin_creator: t.coin_creator.to_string(),
        base_token_program: t.base_token_program.to_string(),
        quote_token_program: t.quote_token_program.to_string(),
        is_cashback: t.is_cashback,
        is_mayhem_mode: Some(t.is_mayhem_mode),
        base_decimals: t.base_decimals,
        quote_decimals: t.quote_decimals,
        missing: Vec::new(),
    };
    assert_eq!(text.typed(), Ok(t));
    let unsaid = dad_venue_pumpswap::frame::Closure {
        is_mayhem_mode: None,
        ..text
    };
    assert!(unsaid.typed().is_err());
}

/// A mint of the token program with no extension to read.
fn plain_mint() -> Vec<u8> {
    let mut mint = vec![0u8; 82];
    mint[44] = 9;
    mint[45] = 1;
    mint
}

/// **A leg of a pool opened from its migration reads neither mint**: the
/// wrapped SOL is of SPL Token, one number whatever its bytes; the coin,
/// of Token-2022, is a coin of the launchpad's, its metadata in its mint
/// and immutable, which the migration moved whole. Where the caller does
/// not hold it, the leg declares it at the costliest such a coin can be;
/// where it does, at what it is, the leg otherwise the same. A coin the
/// transaction does not show moved whole is read, and named.
#[test]
fn a_leg_of_a_created_pool_reads_no_mint_it_was_shown() {
    use dad_venue::{Decline, Leg, LegReq};
    let m = migration("pump-boost");
    let chain = configs();
    let pool = PumpSwapPool::created(m.pool, &m.closure, &m.created, &chain).unwrap();
    let trader = Address::new_from_array([50; 32]);
    let req = LegReq {
        trader,
        recipient: trader,
        payer: trader,
        input: WRAPPED_SOL_MINT,
        output: m.closure.base_mint,
        amount_in: 199_500_000,
        amount_out: 478_556_260_554,
        slippage_bps: 100,
        mode: Mode::ExactIn,
        walk_steps: None,
        walk: Walk::WIDEST,
    };
    let unread = pool.leg(&req, &chain, &clock(m.slot)).unwrap();
    // The coin's mint as mainnet holds it, and the wrapped SOL mint.
    let mut held = chain.clone();
    with(
        &mut held,
        m.closure.base_mint,
        TOKEN_2022_PROGRAM,
        file("created/pump-boost-coin.bin"),
    );
    with(&mut held, WRAPPED_SOL_MINT, TOKEN_PROGRAM, plain_mint());
    let read = pool.leg(&req, &held, &clock(m.slot)).unwrap();
    assert_eq!(
        Leg {
            compute_units: 0,
            ..unread.clone()
        },
        Leg {
            compute_units: 0,
            ..read.clone()
        }
    );
    assert!(unread.compute_units > read.compute_units);
    assert!(unread.compute_units - read.compute_units < 1_000);
    let unshown = Created {
        base_vault_after: Some(m.created.base_in - 1),
        ..m.created
    };
    let pool = PumpSwapPool::created(m.pool, &m.closure, &unshown, &chain).unwrap();
    assert_eq!(
        pool.leg(&req, &chain, &clock(m.slot)).err(),
        Some(Decline::NotHeld(m.closure.base_mint))
    );
}
