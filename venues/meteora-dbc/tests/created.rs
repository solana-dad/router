//! **A curve opened from the transaction that made it**, reading no
//! account of its own: curves made on mainnet (`tests/data/created/`, see
//! the folder's README), and the creator's buy in the same transaction,
//! which the program priced: the curve opened from the call, its event
//! and what the program minted pays it at the program's number, its
//! config held. A config the same transaction made is the one its call
//! says, byte for byte where a swap reads it, and the curve opened under
//! it reads nothing.

use std::collections::HashMap;
use std::sync::Arc;

use dad_token::address::{TOKEN_2022_PROGRAM, TOKEN_PROGRAM, WRAPPED_SOL_MINT};
use dad_venue::{Account, Address, Clock, Decline, Leg, LegReq, Mode, Pool, Query, Refusal, Walk};
use dad_venue_meteora_dbc::accounts::PoolConfig;
use dad_venue_meteora_dbc::frame::{Closure, Created, TypedClosure};
use dad_venue_meteora_dbc::program::PROGRAM;
use dad_venue_meteora_dbc::DbcPool;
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

struct Case {
    v: Value,
    pool: Address,
    closure: TypedClosure,
    created: Created,
    /// The curve's config as mainnet held it.
    configs: Chain,
}

fn keys(v: &Value) -> Vec<Address> {
    v.as_array()
        .unwrap()
        .iter()
        .map(|k| k.as_str().unwrap().parse().unwrap())
        .collect()
}

fn case(name: &str) -> Case {
    let v: Value = serde_json::from_slice(&file(&format!("{name}.json"))).unwrap();
    let accounts = keys(&v["initializeAccounts"]);
    let number = |field: &str| v[field].as_u64().unwrap();
    let (pool, closure, created) = Created::of_initialize(
        &hex(v["initializeData"].as_str().unwrap()),
        &accounts,
        &hex(v["event"].as_str().unwrap()),
        number("minted"),
        (number("baseDecimals") as u8, number("quoteDecimals") as u8),
    )
    .unwrap();
    assert_eq!(pool, v["curve"].as_str().unwrap().parse().unwrap());
    let mut configs = Chain::new();
    configs.insert(
        v["config"].as_str().unwrap().parse().unwrap(),
        Account {
            data: Arc::from(file(&format!("config-{name}.bin"))),
            owner: PROGRAM,
            lamports: 1,
        },
    );
    Case {
        v,
        pool,
        closure,
        created,
        configs,
    }
}

/// The curve at its activation, in the slot of its transaction.
fn clock(c: &Case) -> Clock {
    let slot = c.v["slot"].as_u64().unwrap();
    let point = c.created.account.activation_point;
    Clock {
        slot: slot.max(point),
        unix_timestamp: point as i64,
        epoch: slot / 432_000,
    }
}

fn buy(c: &Case, pool: &DbcPool, chain: &Chain) -> Result<u64, Refusal> {
    pool.quote(&Query {
        accounts: chain,
        clock: &clock(c),
        input: WRAPPED_SOL_MINT,
        amount: c.v["buyAmountIn"].as_u64().unwrap(),
        mode: Mode::ExactIn,
        walk: Walk::WIDEST,
    })
    .map(|q| q.amount)
}

/// **The creator's buy on a curve of SPL Token** (`dE8enVRQ…`): 0.1 SOL
/// for 11,670,821,950 of the coin, with nothing held but the config.
#[test]
fn a_curve_pays_the_creators_buy() {
    let c = case("sol");
    assert_eq!(c.created.programs, [TOKEN_PROGRAM, TOKEN_PROGRAM]);
    assert_eq!(c.created.account.base_reserve, 1_000_000_000_000_000);
    let pool = DbcPool::created(c.pool, &c.created, &c.configs).unwrap();
    assert_eq!(pool.state().sqrt_price, pool.config().sqrt_start_price);
    assert_eq!(buy(&c, &pool, &c.configs), Ok(11_670_821_950));
    assert_eq!(c.v["received"].as_u64(), Some(11_670_821_950));
    // Its config not held, the curve is not opened.
    assert_eq!(
        DbcPool::created(c.pool, &c.created, &Chain::new()).err(),
        Some(Refusal::NotHeld(c.closure.config))
    );
}

/// **A buy that completes the curve** (`39bhppMb…`): a coin of
/// Token-2022, and the creator's 499,000 lamports for 205,884,949,446,749,
/// the curve's last; its vault of the coin is what the program minted.
/// The coin, which the program made with no fee, is not read.
#[test]
fn the_buy_that_completes_a_curve_is_the_programs() {
    let c = case("complete");
    assert_eq!(c.created.programs, [TOKEN_2022_PROGRAM, TOKEN_PROGRAM]);
    let pool = DbcPool::created(c.pool, &c.created, &c.configs).unwrap();
    assert_eq!(buy(&c, &pool, &c.configs), Ok(205_884_949_446_749));
    assert_eq!(c.v["received"].as_u64(), Some(205_884_949_446_749));
}

/// **A leg reads no coin its config gives no fee** (`5jfzXcrz…`, a coin
/// of Token-2022 under a config its transaction made): the coin is
/// declared at the costliest mint that moves whole where the caller does
/// not hold it, the leg otherwise the one it builds with the coin held,
/// as mainnet holds it. Under a config that gives the coin a fee, the
/// leg reads it, and names it.
#[test]
fn a_leg_of_a_created_curve_reads_no_coin_without_a_fee() {
    let c = case("t22");
    let (key, config) = made(&c);
    let pool = DbcPool::created_under(c.pool, &c.created, (key, &config)).unwrap();
    let trader = Address::new_from_array([7; 32]);
    let req = LegReq {
        trader,
        recipient: trader,
        payer: trader,
        input: c.closure.quote_mint,
        output: c.closure.base_mint,
        amount_in: 543_575_552,
        amount_out: 1,
        slippage_bps: 100,
        mode: Mode::ExactIn,
        walk_steps: None,
        walk: Walk::WIDEST,
    };
    let nothing = Chain::new();
    let unread = pool.leg(&req, &nothing, &clock(&c)).unwrap();
    let mut held = Chain::new();
    held.insert(
        c.closure.base_mint,
        Account {
            data: Arc::from(file("coin-t22.bin")),
            owner: TOKEN_2022_PROGRAM,
            lamports: 1,
        },
    );
    let read = pool.leg(&req, &held, &clock(&c)).unwrap();
    assert!(unread.compute_units > read.compute_units);
    assert_eq!(
        Leg {
            compute_units: 0,
            ..unread
        },
        Leg {
            compute_units: 0,
            ..read
        }
    );
    let taxed = PoolConfig {
        base_transfer_fee: true,
        ..config
    };
    let pool = DbcPool::created_under(c.pool, &c.created, (key, &taxed)).unwrap();
    assert_eq!(
        pool.leg(&req, &nothing, &clock(&c)).err(),
        Some(Decline::NotHeld(c.closure.base_mint))
    );
}

/// The closure's text reads to the parts the call names; another call
/// or another curve's event reads to nothing.
#[test]
fn the_calls_closure_is_the_texts() {
    let c = case("sol");
    let k = &c.closure;
    let text = Closure {
        config: k.config.to_string(),
        base_mint: k.base_mint.to_string(),
        quote_mint: k.quote_mint.to_string(),
        base_vault: k.base_vault.to_string(),
        quote_vault: k.quote_vault.to_string(),
        base_token_program: k.base_token_program.to_string(),
        quote_token_program: k.quote_token_program.to_string(),
        base_decimals: k.base_decimals,
        quote_decimals: k.quote_decimals,
        transfer_hook_accounts: None,
    };
    assert_eq!(text.typed(), Ok(c.closure));
    let other = case("complete");
    assert_eq!(
        Created::of_initialize(
            &hex(c.v["initializeData"].as_str().unwrap()),
            &[c.closure.config; 16],
            &hex(other.v["event"].as_str().unwrap()),
            1,
            (6, 9),
        ),
        None
    );
}

/// The config the case's transaction made, as its call says.
fn made(c: &Case) -> (Address, PoolConfig) {
    Created::config_of(
        &hex(c.v["createConfigData"].as_str().unwrap()),
        &keys(&c.v["createConfigAccounts"]),
    )
    .unwrap()
}

/// The config as mainnet holds it.
fn held(c: &Case) -> PoolConfig {
    let key: Address = c.v["config"].as_str().unwrap().parse().unwrap();
    PoolConfig::decode(&c.configs[&key].data).unwrap()
}

/// **A config made in the transaction that made its curve is what its
/// call says** (`5jfzXcrz…`, a coin of Token-2022 quoted in a token with
/// a dynamic fee; `86jUp3yn…`, a coin of SPL Token quoted in USDT, four
/// segments): the config the call's parameters make, with the price the
/// curve stops at and the coin it must hold then derived as the program
/// derives them, is the config mainnet holds, in everything a swap reads.
#[test]
fn a_config_made_with_its_curve_is_the_one_mainnet_holds() {
    for name in ["t22", "usdt"] {
        let c = case(name);
        let (key, config) = made(&c);
        assert_eq!(key, c.closure.config, "{name}");
        assert_eq!(config, held(&c), "{name}");
        assert_eq!(config.quote_mint, c.closure.quote_mint, "{name}");
        assert!(!config.base_transfer_fee, "{name}");
    }
}

/// **The first buy on a curve whose config its transaction made**
/// (`3b8Cnajq…`, six slots after it): 543,575,552 of the quote for
/// 41,368,194,384,540 of the coin, priced by the curve opened from the
/// transaction alone, nothing held: neither its config nor its account,
/// nor its coin, nor its quote, of SPL Token.
#[test]
fn a_curve_under_a_config_of_its_transaction_pays_the_first_buy() {
    let c = case("t22");
    assert_eq!(c.created.programs, [TOKEN_2022_PROGRAM, TOKEN_PROGRAM]);
    let (key, config) = made(&c);
    let nothing = Chain::new();
    let pool = DbcPool::created_under(c.pool, &c.created, (key, &config)).unwrap();
    assert_eq!(
        Ok(pool.clone()),
        DbcPool::created(c.pool, &c.created, &c.configs)
    );
    let buy = &c.v["firstBuy"];
    let slot = buy["slot"].as_u64().unwrap();
    let quoted = pool.quote(&Query {
        accounts: &nothing,
        clock: &Clock {
            slot,
            unix_timestamp: buy["unixTimestamp"].as_i64().unwrap(),
            epoch: slot / 432_000,
        },
        input: c.closure.quote_mint,
        amount: buy["amountIn"].as_u64().unwrap(),
        mode: Mode::ExactIn,
        walk: Walk::WIDEST,
    });
    assert_eq!(
        quoted.map(|q| q.amount),
        Ok(buy["output"].as_u64().unwrap())
    );
    assert_eq!(buy["output"].as_u64(), Some(41_368_194_384_540));
    // Under a config that gave the coin a transfer fee, a quote reads it.
    let taxed = PoolConfig {
        base_transfer_fee: true,
        ..config
    };
    let pool = DbcPool::created_under(c.pool, &c.created, (key, &taxed)).unwrap();
    assert_eq!(
        pool.quote(&Query {
            accounts: &nothing,
            clock: &Clock {
                slot,
                unix_timestamp: buy["unixTimestamp"].as_i64().unwrap(),
                epoch: slot / 432_000,
            },
            input: c.closure.quote_mint,
            amount: buy["amountIn"].as_u64().unwrap(),
            mode: Mode::ExactIn,
            walk: Walk::WIDEST,
        })
        .err(),
        Some(Refusal::NotHeld(c.closure.base_mint))
    );
}

/// **A curve in USDT under the config its transaction made**: the same
/// curve as under the config mainnet holds, and none under another
/// curve's config.
#[test]
fn a_curve_opens_under_its_own_config_alone() {
    let c = case("usdt");
    assert_eq!(c.created.programs, [TOKEN_PROGRAM, TOKEN_PROGRAM]);
    let (key, config) = made(&c);
    assert_eq!(
        DbcPool::created_under(c.pool, &c.created, (key, &config)),
        DbcPool::created(c.pool, &c.created, &c.configs)
    );
    let other = case("t22");
    let (key, config) = made(&other);
    assert_eq!(
        DbcPool::created_under(c.pool, &c.created, (key, &config)).err(),
        Some(Refusal::Degenerate("the config is not the curve's"))
    );
}

/// **`create_config2`**: the same parameters and a transfer fee for the
/// coin, which the config then gives it; none where the call passes
/// none. A call cut short, or with a byte past its end, is no config.
#[test]
fn a_config_of_the_second_call_says_its_coins_transfer_fee() {
    let c = case("usdt");
    let data = hex(c.v["createConfigData"].as_str().unwrap());
    let accounts = keys(&c.v["createConfigAccounts"]);
    let second = |tail: &[u8]| {
        let mut call = vec![9, 202, 24, 203, 143, 212, 252, 81];
        call.extend_from_slice(&data[8..]);
        call.extend_from_slice(tail);
        Created::config_of(&call, &accounts)
    };
    let (_, untaxed) = made(&c);
    let (_, taxed) = second(&[1, 100, 0, 0, 0]).unwrap();
    assert!(taxed.base_transfer_fee);
    assert_eq!(
        PoolConfig {
            base_transfer_fee: false,
            ..taxed
        },
        untaxed
    );
    assert_eq!(second(&[0]).map(|(_, c)| c), Some(untaxed));
    assert_eq!(second(&[]), None);
    assert_eq!(second(&[0, 0]), None);
    assert_eq!(Created::config_of(&data[..data.len() - 1], &accounts), None);
}
