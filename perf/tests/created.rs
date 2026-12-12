//! **A pool opened from the transaction that made it allocates nothing**:
//! reading what the call or its event states, opening the pool from it,
//! quoting the first buy after it and working out the leg's limit, on
//! each module that opens one so. The cases are the modules' own
//! (`venues/<module>/tests/data/created/`), each to the program's number;
//! the accounts their quotes read are held, read from files before the
//! count.

#![forbid(unsafe_code)]

use std::collections::HashMap;
use std::sync::Arc;

use dad_perf::count::counted;
use dad_token::address::{RENT_SYSVAR, TOKEN_2022_PROGRAM, WRAPPED_SOL_MINT};
use dad_venue::{Account, Address, Clock, LegReq, Mode, Pool, Query, Walk};
use serde_json::Value;

type Chain = HashMap<Address, Account>;

fn file(path: &str) -> Vec<u8> {
    std::fs::read(format!("{}/../venues/{path}", env!("CARGO_MANIFEST_DIR"))).unwrap()
}

fn json(path: &str) -> Value {
    serde_json::from_slice(&file(path)).unwrap()
}

fn hex(text: &str) -> Vec<u8> {
    (0..text.len())
        .step_by(2)
        .map(|at| u8::from_str_radix(&text[at..at + 2], 16).unwrap())
        .collect()
}

fn keys(v: &Value) -> Vec<Address> {
    v.as_array()
        .unwrap()
        .iter()
        .map(|k| k.as_str().unwrap().parse().unwrap())
        .collect()
}

fn held(chain: &mut Chain, key: Address, owner: Address, path: &str) {
    chain.insert(
        key,
        Account {
            data: Arc::from(file(path)),
            owner,
            lamports: 1,
        },
    );
}

/// What a buy of `amount` of `input` on `pool` comes to, and the limit
/// of its leg: what a caller computes before it builds.
fn bought(pool: &dyn Pool, chain: &Chain, clock: &Clock, input: Address, amount: u64) -> u64 {
    let quoted = pool
        .quote(&Query {
            accounts: chain,
            clock,
            input,
            amount,
            mode: Mode::ExactIn,
            walk: Walk::WIDEST,
        })
        .unwrap();
    let trader = Address::new_from_array([7; 32]);
    let req = LegReq {
        trader,
        recipient: trader,
        payer: trader,
        input,
        output: pool.pair().other(&input).unwrap().mint,
        amount_in: amount,
        amount_out: quoted.amount,
        slippage_bps: 100,
        mode: Mode::ExactIn,
        walk_steps: None,
        walk: Walk::WIDEST,
    };
    assert!(req.min_out() <= quoted.amount);
    quoted.amount
}

/// Asserts `f` allocates nothing, and gives what it returns.
fn none<T>(what: &str, f: impl FnOnce() -> T) -> T {
    let (out, count) = counted(f);
    assert_eq!(count.allocations, 0, "{what}: {} bytes", count.bytes);
    out
}

#[test]
fn a_pump_curve_from_its_create() {
    use dad_venue_pumpfun::decode::{CreateEvent, TradeEvent};
    use dad_venue_pumpfun::frame::{Created, State, TypedClosure};
    use dad_venue_pumpfun::program::{FEE_CONFIG, FEE_PROGRAM, GLOBAL, PROGRAM};
    use dad_venue_pumpfun::Curve;
    let dir = "pumpfun/tests/data/created";
    let mut chain = Chain::new();
    held(&mut chain, GLOBAL, PROGRAM, &format!("{dir}/global.bin"));
    held(
        &mut chain,
        FEE_CONFIG,
        FEE_PROGRAM,
        &format!("{dir}/fee-config.bin"),
    );
    let mut rent = 6_960u64.to_le_bytes().to_vec();
    rent.extend_from_slice(&2.0f64.to_le_bytes());
    rent.push(50);
    chain.insert(
        RENT_SYSVAR,
        Account {
            data: Arc::from(rent),
            owner: Address::default(),
            lamports: 1,
        },
    );
    let pump = Address::from_str_const("pumpCmXqMfrsAkQ5r49WcJnRayYRqmXz6ae8H7H9Dfn");
    held(
        &mut chain,
        pump,
        TOKEN_2022_PROGRAM,
        &format!("{dir}/pump-mint.bin"),
    );
    let v = json(&format!("{dir}/custom-pair.json"));
    let event = CreateEvent::read(&hex(v["createEvent"].as_str().unwrap())).unwrap();
    let trade = TradeEvent::read(&hex(v["tradeEvent"].as_str().unwrap())).unwrap();
    let curve_key: Address = v["curve"].as_str().unwrap().parse().unwrap();
    let vault = v["curveVaultAfter"].as_u64().unwrap() + trade.token_amount;
    let (lamports, data_len) = (
        v["curveLamportsAfter"].as_u64().unwrap(),
        v["curveSpace"].as_u64().unwrap() as usize,
    );
    let buy = hex(v["buyData"].as_str().unwrap());
    let spend = u64::from_le_bytes(buy[8..16].try_into().unwrap());
    let slot = v["slot"].as_u64().unwrap();
    let clock = Clock {
        slot,
        unix_timestamp: trade.timestamp,
        epoch: slot / 432_000,
    };
    // The curve as the create left it, as a frame states it.
    let state: State = serde_json::from_value(serde_json::json!({
        "virtualTokenReserves": event.virtual_token_reserves.unwrap().to_string(),
        "virtualQuoteReserves": event.virtual_quote_reserves.unwrap().to_string(),
        "realTokenReserves": event.real_token_reserves.unwrap().to_string(),
        "realQuoteReserves": "0",
        "complete": false,
        "baseVault": vault.to_string(),
    }))
    .unwrap();
    let out = none("pumpfun", || {
        let closure = TypedClosure::of_create(&event, TOKEN_2022_PROGRAM, 6, 6).unwrap();
        let created = Created {
            slot,
            exempt: event.creator.unwrap(),
            creator_fee_bps: event.creator_fee_bps.unwrap_or(0),
            lamports,
            data_len,
            held_fees: 0,
        };
        let curve = Curve::created(curve_key, &closure, &state, &created).unwrap();
        bought(&curve, &chain, &clock, pump, spend)
    });
    assert_eq!(out, 139_137_224_511_317);
}

#[test]
fn a_pump_pool_from_its_create_pool() {
    use dad_venue_pumpswap::frame::{Created, TypedClosure};
    use dad_venue_pumpswap::program::{FEE_CONFIG, FEE_PROGRAM, GLOBAL_CONFIG, PROGRAM};
    use dad_venue_pumpswap::PumpSwapPool;
    let mut chain = Chain::new();
    let data = "pumpswap/tests/data";
    held(
        &mut chain,
        GLOBAL_CONFIG,
        PROGRAM,
        &format!("{data}/global-config.bin"),
    );
    held(
        &mut chain,
        FEE_CONFIG,
        FEE_PROGRAM,
        &format!("{data}/created/fee-config.bin"),
    );
    let v = json(&format!("{data}/created/pump-boost.json"));
    let accounts = keys(&v["createPoolAccounts"]);
    let call = hex(v["createPoolData"].as_str().unwrap());
    let number = |field: &str| v[field].as_u64();
    let slot = number("slot").unwrap();
    let clock = Clock {
        slot: slot + 1,
        unix_timestamp: 1_790_000_000,
        epoch: slot / 432_000,
    };
    let out = none("pumpswap", || {
        let closure = TypedClosure::of_create_pool(&call, &accounts, 6, 9).unwrap();
        let (base_in, quote_in, creator_fee_bps) = Created::of_create_pool(&call).unwrap();
        let created = Created {
            base_in,
            quote_in,
            base_vault_after: number("baseVaultAfter"),
            quote_vault_after: number("quoteVaultAfter"),
            creator_fee_bps,
            lamports: number("poolLamportsAfter").unwrap(),
            data_len: number("poolSpace").unwrap() as usize,
            supply_ceiling: Some(1_000_000_000_000_000),
        };
        let pool = PumpSwapPool::created(accounts[0], &closure, &created, &chain).unwrap();
        bought(&pool, &chain, &clock, WRAPPED_SOL_MINT, 199_500_000)
    });
    assert_eq!(out, 478_556_260_554);
}

#[test]
fn a_constant_product_pool_from_its_initialize() {
    use dad_venue_raydium_cpmm::frame::Created;
    use dad_venue_raydium_cpmm::program::PROGRAM;
    use dad_venue_raydium_cpmm::CpmmPool;
    let data = "raydium-cpmm/tests/data/created";
    let mut chain = Chain::new();
    held(
        &mut chain,
        Address::from_str_const("627Jx6eN61TrdgMFSQt1QxvAmYWHXmzVA8M9FsKFtdkX"),
        PROGRAM,
        &format!("{data}/amm-config-sol.bin"),
    );
    let v = json(&format!("{data}/launchlab-cpmm-sol.json"));
    let accounts = keys(&v["initializeAccounts"]);
    let call = hex(v["initializeData"].as_str().unwrap());
    let number = |field: &str| v[field].as_u64().unwrap();
    let (block_time, after) = (
        number("blockTime"),
        [number("vault0After"), number("vault1After")],
    );
    let pool_key: Address = v["pool"].as_str().unwrap().parse().unwrap();
    let decimals = (number("decimals0") as u8, number("decimals1") as u8);
    let clock = Clock {
        slot: 452_400_000,
        unix_timestamp: block_time as i64 + 6,
        epoch: 1_047,
    };
    let out = none("raydium-cpmm", || {
        let (closure, created) =
            Created::of_initialize(&call, &accounts, decimals.0, decimals.1).unwrap();
        let created = Created {
            vaults_after: after,
            open_time: block_time + 1,
            ..created
        };
        let pool = CpmmPool::created(pool_key, &closure, &created, &chain).unwrap();
        bought(&pool, &chain, &clock, WRAPPED_SOL_MINT, 89_910_000)
    });
    assert_eq!(out, 265_215_296_845);
}

#[test]
fn a_concentrated_pool_from_its_event() {
    use dad_venue_meteora_damm_v2::frame::{Created, TypedClosure};
    use dad_venue_meteora_damm_v2::DammV2Pool;
    let v = json("meteora-damm-v2/tests/data/created/dbc-migration.json");
    let accounts = keys(&v["initializeAccounts"]);
    let call = hex(v["initializeData"].as_str().unwrap());
    let event = hex(v["event"].as_str().unwrap());
    let clock = Clock {
        slot: 452_463_926,
        unix_timestamp: 1_790_904_991,
        epoch: 1_047,
    };
    let chain = Chain::new();
    let out = none("meteora-damm-v2", || {
        let (pool, closure) = TypedClosure::of_initialize(&call, &accounts, 6, 9).unwrap();
        let created = Created::of_event(&event).unwrap();
        let pool = DammV2Pool::created(pool, &closure, &created).unwrap();
        bought(&pool, &chain, &clock, WRAPPED_SOL_MINT, 50_000)
    });
    assert_eq!(out, 99_899_614);
}

#[test]
fn a_launch_curve_from_its_initialize() {
    use dad_venue_raydium_launchlab::frame::Created;
    use dad_venue_raydium_launchlab::program::PROGRAM;
    use dad_venue_raydium_launchlab::LaunchLabPool;
    let data = "raydium-launchlab/tests/data";
    let mut chain = Chain::new();
    held(
        &mut chain,
        Address::from_str_const("6s1xP3hpbAfFoNtUNF8mfHsjr2Bd97JxFJRWLbL6aHuX"),
        PROGRAM,
        &format!("{data}/sol/6s1xP3hpbAfFoNtUNF8mfHsjr2Bd97JxFJRWLbL6aHuX.bin"),
    );
    held(
        &mut chain,
        Address::from_str_const("4E876qZTE9FJMrBzgVtBrSrzz2TLivB5Y5QXPjB4gZL7"),
        PROGRAM,
        &format!("{data}/xstock/4E876qZTE9FJMrBzgVtBrSrzz2TLivB5Y5QXPjB4gZL7.bin"),
    );
    let v = json(&format!("{data}/created/sol.json"));
    let accounts = keys(&v["initializeAccounts"]);
    let call = hex(v["initializeData"].as_str().unwrap());
    let slot = v["slot"].as_u64().unwrap();
    let clock = Clock {
        slot,
        unix_timestamp: 0,
        epoch: slot / 432_000,
    };
    let out = none("raydium-launchlab", || {
        let (pool, _, created) = Created::of_initialize(&call, &accounts, 9).unwrap();
        let curve = LaunchLabPool::created(pool, &created, &chain).unwrap();
        bought(&curve, &chain, &clock, WRAPPED_SOL_MINT, 100_000_000)
    });
    assert_eq!(out, 3_520_354_694_549);
}

#[test]
fn a_bonding_curve_from_its_initialize() {
    use dad_venue_meteora_dbc::frame::Created;
    use dad_venue_meteora_dbc::program::PROGRAM;
    use dad_venue_meteora_dbc::DbcPool;
    let data = "meteora-dbc/tests/data/created";
    let v = json(&format!("{data}/sol.json"));
    let mut chain = Chain::new();
    held(
        &mut chain,
        v["config"].as_str().unwrap().parse().unwrap(),
        PROGRAM,
        &format!("{data}/config-sol.bin"),
    );
    let accounts = keys(&v["initializeAccounts"]);
    let call = hex(v["initializeData"].as_str().unwrap());
    let event = hex(v["event"].as_str().unwrap());
    let minted = v["minted"].as_u64().unwrap();
    let slot = v["slot"].as_u64().unwrap();
    let out = none("meteora-dbc", || {
        let (pool, _, created) =
            Created::of_initialize(&call, &accounts, &event, minted, (6, 9)).unwrap();
        let clock = Clock {
            slot,
            unix_timestamp: created.account.activation_point as i64,
            epoch: slot / 432_000,
        };
        let curve = DbcPool::created(pool, &created, &chain).unwrap();
        bought(&curve, &chain, &clock, WRAPPED_SOL_MINT, 100_000_000)
    });
    assert_eq!(out, 11_670_821_950);
}

#[test]
fn a_bonding_curve_under_the_config_of_its_transaction() {
    use dad_venue_meteora_dbc::frame::Created;
    use dad_venue_meteora_dbc::DbcPool;
    let v = json("meteora-dbc/tests/data/created/t22.json");
    let chain = Chain::new();
    let config_accounts = keys(&v["createConfigAccounts"]);
    let config_call = hex(v["createConfigData"].as_str().unwrap());
    let accounts = keys(&v["initializeAccounts"]);
    let call = hex(v["initializeData"].as_str().unwrap());
    let event = hex(v["event"].as_str().unwrap());
    let minted = v["minted"].as_u64().unwrap();
    let buy = &v["firstBuy"];
    let slot = buy["slot"].as_u64().unwrap();
    let clock = Clock {
        slot,
        unix_timestamp: buy["unixTimestamp"].as_i64().unwrap(),
        epoch: slot / 432_000,
    };
    let amount = buy["amountIn"].as_u64().unwrap();
    let out = none("meteora-dbc, its config in the transaction", || {
        let (key, config) = Created::config_of(&config_call, &config_accounts).unwrap();
        let (pool, closure, created) =
            Created::of_initialize(&call, &accounts, &event, minted, (6, 6)).unwrap();
        let curve = DbcPool::created_under(pool, &created, (key, &config)).unwrap();
        bought(&curve, &chain, &clock, closure.quote_mint, amount)
    });
    assert_eq!(out, 41_368_194_384_540);
}
