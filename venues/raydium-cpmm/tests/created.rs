//! **A pool opened from the transaction its creation ran in**, reading
//! no account of its own nor its vaults: a launchpad's migrations into
//! CPMM on mainnet (`tests/data/created/`, see the folder's README), and
//! the first buys on their pools, which the program priced: the pool
//! opened from the migration pays each at the program's number.

use std::collections::HashMap;
use std::sync::Arc;

use dad_token::address::{TOKEN_2022_PROGRAM, WRAPPED_SOL_MINT};
use dad_venue::{Account, Address, Clock, Mode, Pool, Query, Quoted, Refusal, Walk};
use dad_venue_raydium_cpmm::frame::{Created, TypedClosure};
use dad_venue_raydium_cpmm::program::PROGRAM;
use dad_venue_raydium_cpmm::CpmmPool;
use serde_json::Value;

type Chain = HashMap<Address, Account>;

fn file(name: &str) -> Vec<u8> {
    std::fs::read(format!(
        "{}/tests/data/created/{name}",
        env!("CARGO_MANIFEST_DIR")
    ))
    .unwrap()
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

/// The two configs of these pools as mainnet held them: what their
/// quotes read. No pool, no vault, no mint.
fn configs() -> Chain {
    let mut chain = Chain::new();
    with(
        &mut chain,
        Address::from_str_const("CRRS5ieQmBrZjWhcj99JuGrT5tyuWDaGAXLXLFjbAtjQ"),
        PROGRAM,
        file("amm-config.bin"),
    );
    with(
        &mut chain,
        Address::from_str_const("627Jx6eN61TrdgMFSQt1QxvAmYWHXmzVA8M9FsKFtdkX"),
        PROGRAM,
        file("amm-config-sol.bin"),
    );
    chain
}

struct Migration {
    pool: Address,
    closure: TypedClosure,
    created: Created,
    block_time: i64,
}

fn migration(name: &str) -> Migration {
    let v: Value = serde_json::from_slice(&file(&format!("{name}.json"))).unwrap();
    let accounts: Vec<Address> = v["initializeAccounts"]
        .as_array()
        .unwrap()
        .iter()
        .map(|k| k.as_str().unwrap().parse().unwrap())
        .collect();
    let data = hex(v["initializeData"].as_str().unwrap());
    let decimals = |field: &str| v[field].as_u64().unwrap() as u8;
    let (closure, created) = Created::of_initialize(
        &data,
        &accounts,
        decimals("decimals0"),
        decimals("decimals1"),
    )
    .unwrap();
    let block_time = v["blockTime"].as_i64().unwrap();
    // The call opens the pool at 0: the program writes the second after
    // the block's.
    assert_eq!(created.open_time, 0);
    Migration {
        pool: v["pool"].as_str().unwrap().parse().unwrap(),
        closure,
        created: Created {
            vaults_after: [
                v["vault0After"].as_u64().unwrap(),
                v["vault1After"].as_u64().unwrap(),
            ],
            open_time: block_time as u64 + 1,
            ..created
        },
        block_time,
    }
}

fn ask(
    pool: &dyn Pool,
    chain: &Chain,
    time: i64,
    input: Address,
    amount: u64,
) -> Result<Quoted, Refusal> {
    pool.quote(&Query {
        accounts: chain,
        clock: &Clock {
            slot: 452_400_000,
            unix_timestamp: time,
            epoch: 1_047,
        },
        input,
        amount,
        mode: Mode::ExactIn,
        walk: Walk::WIDEST,
    })
}

/// **A curve quoted in SOL, migrated** (`2Ce1NVAm…`): wrapped SOL sorts
/// first, the creator's fee on token 0. The first buy, twelve slots on
/// (`4y1yJSTd…`): 0.08991 SOL, less 0.25 % and the creator's 1.25 % on the
/// input, bought 265,215,296,845. Before the second after the
/// migration's block the pool does not swap.
#[test]
fn the_first_buy_on_a_sol_migrations_pool_is_the_programs() {
    let m = migration("launchlab-cpmm-sol");
    assert_eq!(m.closure.token0_mint, WRAPPED_SOL_MINT);
    assert_eq!(m.created.creator_fee_on, Some(1));
    assert_eq!(m.created.vaults_after, m.created.put_in);
    let pool = CpmmPool::created(m.pool, &m.closure, &m.created, &configs()).unwrap();
    let bought = ask(
        &pool,
        &configs(),
        m.block_time + 6,
        WRAPPED_SOL_MINT,
        89_910_000,
    )
    .unwrap();
    assert_eq!(bought.amount, 265_215_296_845);
    assert!(matches!(
        ask(
            &pool,
            &configs(),
            m.block_time,
            WRAPPED_SOL_MINT,
            89_910_000
        ),
        Err(Refusal::Inactive(_))
    ));
}

/// A mint under Token-2022 with these extensions: decimals 6.
fn mint_2022(extensions: &[(u16, Vec<u8>)]) -> Vec<u8> {
    let mut d = vec![0u8; 166];
    d[44] = 6;
    d[45] = 1;
    d[165] = 1;
    for (kind, value) in extensions {
        d.extend_from_slice(&kind.to_le_bytes());
        d.extend_from_slice(&(value.len() as u16).to_le_bytes());
        d.extend_from_slice(value);
    }
    d
}

/// `TransferFeeConfig` at `bps` with no maximum, from epoch 0.
fn transfer_fee(bps: u16) -> (u16, Vec<u8>) {
    let mut v = vec![0u8; 72];
    for _ in 0..2 {
        v.extend_from_slice(&0u64.to_le_bytes());
        v.extend_from_slice(&u64::MAX.to_le_bytes());
        v.extend_from_slice(&bps.to_le_bytes());
    }
    (1, v)
}

/// **A curve whose coin takes 1 % of every transfer, migrated**
/// (`2VVB7hKy…`): the call put 206.9M of the coin in, its vault holds
/// 204.831M. The transaction shows a fee, and the pool reads the coin's
/// mint at every quote: without it, it names it. With it, the first buy
/// (`2Xv2aEno…`): 48,329,860 of the quote, its creator's fee on the
/// input, took 117,738,393,764 out of the vault, of which the mint
/// withholds 1 % from the buyer, rounded up (the vault was charged
/// 2,069,000,000,000 of 206.9M at the same rate, past any maximum that
/// would bind here).
#[test]
fn a_coin_with_a_transfer_fee_is_read_and_its_first_buy_is_the_programs() {
    let m = migration("launchlab-cpmm");
    assert_eq!(m.created.creator_fee_on, Some(2));
    assert_eq!(m.created.put_in[0], 206_900_000_000_000);
    assert_eq!(m.created.vaults_after[0], 204_831_000_000_000);
    let coin = m.closure.token0_mint;
    assert_eq!(m.closure.token0_program, TOKEN_2022_PROGRAM);
    let quote = m.closure.token1_mint;
    let mut chain = configs();
    let pool = CpmmPool::created(m.pool, &m.closure, &m.created, &chain).unwrap();
    let time = m.block_time + 6;
    assert_eq!(
        ask(&pool, &chain, time, quote, 48_329_860),
        Err(Refusal::NotHeld(coin))
    );
    with(
        &mut chain,
        coin,
        TOKEN_2022_PROGRAM,
        mint_2022(&[transfer_fee(100)]),
    );
    let out = 117_738_393_764u64;
    let withheld = out.div_ceil(100);
    assert_eq!(
        ask(&pool, &chain, time, quote, 48_329_860).map(|q| q.amount),
        Ok(out - withheld)
    );
}

/// **A leg of a pool opened from its creation reads its mints under
/// Token-2022** that the creation did not move whole, for what a swap
/// burns, and names one it does not hold.
#[test]
fn a_leg_reads_the_mints_it_was_not_opened_with() {
    use dad_venue::{Decline, LegReq};
    let m = migration("launchlab-cpmm");
    let coin = m.closure.token0_mint;
    let pool = CpmmPool::created(m.pool, &m.closure, &m.created, &configs()).unwrap();
    assert_eq!(pool.compute_units(), None);
    let trader = Address::new_from_array([50; 32]);
    let req = LegReq {
        trader,
        recipient: trader,
        payer: trader,
        input: m.closure.token1_mint,
        output: coin,
        amount_in: 48_329_860,
        amount_out: 1,
        slippage_bps: 100,
        mode: Mode::ExactIn,
        walk_steps: None,
        walk: Walk::WIDEST,
    };
    let clock = Clock {
        slot: 452_400_000,
        unix_timestamp: m.block_time + 6,
        epoch: 1_047,
    };
    assert_eq!(
        pool.leg(&req, &configs(), &clock).err(),
        Some(Decline::NotHeld(coin))
    );
    let mut chain = configs();
    with(
        &mut chain,
        coin,
        TOKEN_2022_PROGRAM,
        mint_2022(&[transfer_fee(100)]),
    );
    assert!(pool.leg(&req, &chain, &clock).unwrap().compute_units > 25_500);
    // Had the call moved the coin whole, the leg would read it only where
    // the caller holds it, and declare it at the costliest mint that
    // moves whole where it does not: over the mint above, with its
    // transfer fee, the leg otherwise the same.
    let whole = Created {
        vaults_after: [m.created.put_in[0], m.created.vaults_after[1]],
        ..m.created
    };
    let pool = CpmmPool::created(m.pool, &m.closure, &whole, &configs()).unwrap();
    let unread = pool.leg(&req, &configs(), &clock).unwrap();
    let read = pool.leg(&req, &chain, &clock).unwrap();
    assert!(unread.compute_units > read.compute_units);
    assert_eq!(
        dad_venue::Leg {
            compute_units: 0,
            ..unread
        },
        dad_venue::Leg {
            compute_units: 0,
            ..read
        }
    );
}

/// The pool from a typed closure is the pool from the closure's text.
#[test]
fn the_typed_closure_is_the_closures_text() {
    let m = migration("launchlab-cpmm-sol");
    let t = m.closure;
    let text = dad_venue_raydium_cpmm::frame::Closure {
        amm_config: t.amm_config.to_string(),
        observation_state: t.observation_state.to_string(),
        token0_mint: t.token0_mint.to_string(),
        token1_mint: t.token1_mint.to_string(),
        token0_vault: t.token0_vault.to_string(),
        token1_vault: t.token1_vault.to_string(),
        token0_program: t.token0_program.to_string(),
        token1_program: t.token1_program.to_string(),
        base_decimals: t.base_decimals,
        quote_decimals: t.quote_decimals,
    };
    assert_eq!(text.typed(), Ok(t));
}
