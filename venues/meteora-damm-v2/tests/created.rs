//! **A pool opened from the transaction that created it**, reading no
//! account of its own: a bonding curve's migration into DAMM v2 on mainnet,
//! and a pool an `initialize_customizable_pool` made with a dynamic fee
//! (`tests/data/created/`, see the folder's README). The pool the event
//! states is the account the program wrote, and the pool opened from the
//! migration pays the first buy after it at the program's number.

use std::collections::HashMap;
use std::sync::Arc;

use dad_token::address::{TOKEN_2022_PROGRAM, TOKEN_PROGRAM, WRAPPED_SOL_MINT};
use dad_venue::{Account, Address, Clock, Decline, Leg, LegReq, Mode, Pool, Query, Refusal, Walk};
use dad_venue_meteora_damm_v2::accounts::PoolState;
use dad_venue_meteora_damm_v2::frame::{Created, TypedClosure};
use dad_venue_meteora_damm_v2::program::PROGRAM;
use dad_venue_meteora_damm_v2::DammV2Pool;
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

struct Creation {
    pool: Address,
    closure: TypedClosure,
    created: Created,
}

fn creation(name: &str) -> Creation {
    let v: Value = serde_json::from_slice(&file(&format!("created/{name}.json"))).unwrap();
    let accounts: Vec<Address> = v["initializeAccounts"]
        .as_array()
        .unwrap()
        .iter()
        .map(|k| k.as_str().unwrap().parse().unwrap())
        .collect();
    let decimals = |field: &str| v[field].as_u64().unwrap() as u8;
    let (pool, closure) = TypedClosure::of_initialize(
        &hex(v["initializeData"].as_str().unwrap()),
        &accounts,
        decimals("decimalsA"),
        decimals("decimalsB"),
    )
    .unwrap();
    assert_eq!(pool, v["pool"].as_str().unwrap().parse().unwrap());
    let created = Created::of_event(&hex(v["event"].as_str().unwrap())).unwrap();
    Creation {
        pool,
        closure,
        created,
    }
}

fn opened(c: &Creation) -> DammV2Pool {
    DammV2Pool::created(c.pool, &c.closure, &c.created).unwrap()
}

/// The migration's pool at its activation, the second the migration
/// landed, in the slot after it.
const CLOCK: Clock = Clock {
    slot: 452_463_926,
    unix_timestamp: 1_790_904_991,
    epoch: 1_047,
};

fn buy(pool: &DammV2Pool, chain: &Chain, lamports: u64) -> Result<u64, Refusal> {
    pool.quote(&Query {
        accounts: chain,
        clock: &CLOCK,
        input: WRAPPED_SOL_MINT,
        amount: lamports,
        mode: Mode::ExactIn,
        walk: Walk::WIDEST,
    })
    .map(|q| q.amount)
}

const COIN: Address = Address::from_str_const("H6wjGmfDY8Mt86Dau7DMadZ1XJBHTsTaGw72udoSDxbz");

/// The migration's call and event: the pool, its keys, what it put in.
#[test]
fn a_migrations_call_names_the_pool() {
    let c = creation("dbc-migration");
    assert_eq!(
        c.pool,
        Address::from_str_const("4TJkrmBrk3a8hLDcavHPXzJ9Nnn6pMvLf88xyQ17ydKi")
    );
    assert_eq!(
        c.closure,
        TypedClosure {
            token_a_mint: COIN,
            token_b_mint: WRAPPED_SOL_MINT,
            token_a_vault: Address::from_str_const("2WGv1WbjZAM9hr2eSLQNXETXfc7uQmZW5zz7VMUoFPmP"),
            token_b_vault: Address::from_str_const("FQ4TZCqzHcHiGFgbCzrud4HHuhBymm32nsLpX9oKqbvm"),
            token_a_program: TOKEN_2022_PROGRAM,
            token_b_program: TOKEN_PROGRAM,
            base_decimals: 6,
            quote_decimals: 9,
        }
    );
    let e = &c.created.event;
    assert_eq!(
        (e.token_a_amount, e.token_b_amount),
        (25_908_080_269_639, 12_954_040_000)
    );
    assert_eq!(c.created.whole(), [true, true]);
    assert_eq!(c.created.base_fee.cliff_fee_numerator, 1_000_000, "0.1 %");
    assert_eq!(c.created.dynamic_fee, None);
}

/// **The pool the event states is the account the program wrote**: every
/// field, those trading has moved since excepted (the pools' accounts as
/// mainnet held them later, the folder's README), and the protocol's
/// share, which the event does not state and a swap reads only on a
/// compounding pool. On the migration's pool, and on one with a dynamic
/// fee, its parameters in the event's order and its tracker at nothing.
#[test]
fn the_event_is_the_pools_account() {
    for (name, account) in [
        ("dbc-migration", "pool-4TJkrmBr.bin"),
        ("customizable", "pool-7AJXjLyW.bin"),
    ] {
        let c = creation(name);
        let held = PoolState::decode(&file(&format!("created/{account}"))).unwrap();
        let stated = c.created.account(&c.closure);
        let moved = PoolState {
            liquidity: stated.liquidity,
            sqrt_price: stated.sqrt_price,
            token_a_amount: stated.token_a_amount,
            token_b_amount: stated.token_b_amount,
            protocol_a_fee: 0,
            protocol_b_fee: 0,
            protocol_fee_percent: 0,
            dynamic_fee: held.dynamic_fee.map(|held| {
                let stated = stated.dynamic_fee.unwrap();
                dad_venue_meteora_damm_v2::accounts::DynamicFee {
                    last_update_timestamp: stated.last_update_timestamp,
                    sqrt_price_reference: stated.sqrt_price_reference,
                    volatility_accumulator: stated.volatility_accumulator,
                    volatility_reference: stated.volatility_reference,
                    ..held
                }
            }),
            ..held
        };
        assert_eq!(stated, moved, "{name}");
        assert_eq!(
            stated.dynamic_fee.is_some(),
            name == "customizable",
            "{name}"
        );
    }
}

/// **The first buy after the migration** (`ALbYh8Sq…`, the next slot):
/// 50,000 lamports for 99,899,614 of the coin, the program's number, on
/// the pool opened from the migration with nothing held. The coin is
/// under Token-2022, and the migration moved it whole into the pool:
/// its quote does not read it.
#[test]
fn the_migrations_pool_pays_the_first_buy() {
    let c = creation("dbc-migration");
    let pool = opened(&c);
    assert_eq!(buy(&pool, &Chain::new(), 50_000), Ok(99_899_614));
    // Before its second, the pool does not trade.
    let early = Clock {
        unix_timestamp: CLOCK.unix_timestamp - 1,
        ..CLOCK
    };
    assert!(pool
        .quote(&Query {
            accounts: &Chain::new(),
            clock: &early,
            input: WRAPPED_SOL_MINT,
            amount: 50_000,
            mode: Mode::ExactIn,
            walk: Walk::WIDEST,
        })
        .is_err());
}

/// **A mint the call did not move whole is read**: what left the payer
/// more than what the pool took in (a mint that withheld a fee), the
/// quote names the mint it does not hold, and prices on it held.
#[test]
fn a_mint_not_moved_whole_is_read_at_every_quote() {
    let mut c = creation("dbc-migration");
    c.created.event.total_amount_a += 1;
    assert_eq!(c.created.whole(), [false, true]);
    let pool = opened(&c);
    assert_eq!(
        buy(&pool, &Chain::new(), 50_000),
        Err(Refusal::NotHeld(COIN))
    );
    let mut chain = Chain::new();
    with(
        &mut chain,
        COIN,
        TOKEN_2022_PROGRAM,
        file("created/mint-H6wjGmfD.bin"),
    );
    assert_eq!(buy(&pool, &chain, 50_000), Ok(99_899_614));
}

fn request(input: Address, output: Address) -> LegReq {
    let trader = Address::new_from_array([7; 32]);
    LegReq {
        trader,
        recipient: trader,
        payer: trader,
        input,
        output,
        amount_in: 50_000,
        amount_out: 99_899_614,
        slippage_bps: 100,
        mode: Mode::ExactIn,
        walk_steps: None,
        walk: Walk::WIDEST,
    }
}

/// **A leg reads no mint the migration moved whole**: the pool opened
/// from the migration declares the coin, of Token-2022, at the costliest
/// mint that moves whole where the caller does not hold it, the leg
/// otherwise the one it builds with the coin held; and with it held
/// builds the leg of the pool opened from its account, to the compute it
/// declares. A coin the call did not move whole is read, and named.
#[test]
fn a_leg_of_a_created_pool_reads_no_mint_moved_whole() {
    let c = creation("dbc-migration");
    let pool = opened(&c);
    let req = request(WRAPPED_SOL_MINT, COIN);
    let unread = pool.leg(&req, &Chain::new(), &CLOCK).unwrap();
    let mut chain = Chain::new();
    with(
        &mut chain,
        COIN,
        TOKEN_2022_PROGRAM,
        file("created/mint-H6wjGmfD.bin"),
    );
    let leg: Leg = pool.leg(&req, &chain, &CLOCK).unwrap();
    assert!(unread.compute_units > leg.compute_units);
    assert_eq!(
        Leg {
            compute_units: 0,
            ..unread
        },
        Leg {
            compute_units: 0,
            ..leg.clone()
        }
    );
    with(
        &mut chain,
        c.pool,
        PROGRAM,
        file("created/pool-4TJkrmBr.bin"),
    );
    with(
        &mut chain,
        WRAPPED_SOL_MINT,
        TOKEN_PROGRAM,
        file("mint-So11111111111111111111111111111111111111112.bin"),
    );
    let from_account = DammV2Pool::from_typed_frame(c.pool, &c.closure, &chain).unwrap();
    assert_eq!(leg, from_account.leg(&req, &chain, &CLOCK).unwrap());
    let mut taxed = creation("dbc-migration");
    taxed.created.event.total_amount_a += 1;
    assert_eq!(
        opened(&taxed).leg(&req, &Chain::new(), &CLOCK).err(),
        Some(Decline::NotHeld(COIN))
    );
}

/// The pool from its account, held to the closure the call names, and the
/// closure's text to the same parts.
#[test]
fn the_calls_closure_is_the_accounts() {
    let c = creation("dbc-migration");
    let mut chain = Chain::new();
    with(
        &mut chain,
        c.pool,
        PROGRAM,
        file("created/pool-4TJkrmBr.bin"),
    );
    with(
        &mut chain,
        COIN,
        TOKEN_2022_PROGRAM,
        file("created/mint-H6wjGmfD.bin"),
    );
    with(
        &mut chain,
        WRAPPED_SOL_MINT,
        TOKEN_PROGRAM,
        file("mint-So11111111111111111111111111111111111111112.bin"),
    );
    assert!(DammV2Pool::from_typed_frame(c.pool, &c.closure, &chain).is_ok());
    let text = dad_venue_meteora_damm_v2::frame::Closure {
        token_a_mint: c.closure.token_a_mint.to_string(),
        token_b_mint: c.closure.token_b_mint.to_string(),
        token_a_vault: c.closure.token_a_vault.to_string(),
        token_b_vault: c.closure.token_b_vault.to_string(),
        token_a_program: c.closure.token_a_program.to_string(),
        token_b_program: c.closure.token_b_program.to_string(),
        base_decimals: 6,
        quote_decimals: 9,
    };
    assert_eq!(text.typed(), Ok(c.closure));
    let mut swapped = c.closure;
    swapped.token_a_vault = swapped.token_b_vault;
    assert_eq!(
        DammV2Pool::from_typed_frame(c.pool, &swapped, &chain).err(),
        Some(Refusal::Degenerate(
            "the closure is not the pool's account's"
        ))
    );
}

/// An event of another pool opens nothing, nor a compounding pool, whose
/// quote reads the protocol's share the event does not state.
#[test]
fn a_created_pool_is_held_to_its_event() {
    let c = creation("dbc-migration");
    let other = Address::new_from_array([3; 32]);
    assert!(matches!(
        DammV2Pool::created(other, &c.closure, &c.created),
        Err(Refusal::Degenerate(_))
    ));
    let mut compounding = c.created;
    compounding.event.collect_fee_mode = 2;
    assert!(matches!(
        DammV2Pool::created(c.pool, &c.closure, &compounding),
        Err(Refusal::Unsupported(_))
    ));
    assert_eq!(Created::of_event(&[0; 8]), None);
}
