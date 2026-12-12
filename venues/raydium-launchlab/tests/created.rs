//! **A curve opened from the call that made it**, reading no account of
//! its own: three curves made on mainnet by `initialize_with_token_2022`
//! (`tests/data/created/`, see the folder's README), and the creator's buy
//! in the same transaction, which the program priced: the curve opened
//! from the call pays it at the program's number, its configs held.

use std::collections::HashMap;
use std::sync::Arc;

use dad_token::address::{TOKEN_2022_PROGRAM, TOKEN_PROGRAM, WRAPPED_SOL_MINT};
use dad_venue::{Account, Address, Clock, LegReq, Mode, Pool, Query, Refusal, Walk};
use dad_venue_raydium_launchlab::frame::{opening, Closure, Created};
use dad_venue_raydium_launchlab::program::PROGRAM;
use dad_venue_raydium_launchlab::LaunchLabPool;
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

/// Accounts recorded beside, each `<folder>/<address>.bin` with its owner.
fn chain(accounts: &[(&str, &str, Address)]) -> Chain {
    accounts
        .iter()
        .map(|(folder, address, owner)| {
            (
                address.parse().unwrap(),
                Account {
                    data: Arc::from(file(&format!("{folder}/{address}.bin"))),
                    owner: *owner,
                    lamports: 1,
                },
            )
        })
        .collect()
}

struct Case {
    v: Value,
    pool: Address,
    created: Created,
    clock: Clock,
}

fn case(name: &str) -> Case {
    let v: Value = serde_json::from_slice(&file(&format!("created/{name}.json"))).unwrap();
    let accounts: Vec<Address> = v["initializeAccounts"]
        .as_array()
        .unwrap()
        .iter()
        .map(|k| k.as_str().unwrap().parse().unwrap())
        .collect();
    let (pool, closure, created) = Created::of_initialize(
        &hex(v["initializeData"].as_str().unwrap()),
        &accounts,
        v["quoteDecimals"].as_u64().unwrap() as u8,
    )
    .unwrap();
    assert_eq!(pool, v["curve"].as_str().unwrap().parse().unwrap());
    assert_eq!(closure.base_mint, created.account.base_mint);
    let slot = v["slot"].as_u64().unwrap();
    Case {
        pool,
        created,
        clock: Clock {
            slot,
            unix_timestamp: 0,
            epoch: slot / 432_000,
        },
        v,
    }
}

fn number(c: &Case, field: &str) -> u64 {
    c.v[field].as_u64().unwrap()
}

fn buy(c: &Case, pool: &LaunchLabPool, chain: &Chain) -> Result<u64, Refusal> {
    pool.quote(&Query {
        accounts: chain,
        clock: &c.clock,
        input: pool.state().quote_mint,
        amount: number(c, "buyAmountIn"),
        mode: Mode::ExactIn,
        walk: Walk::WIDEST,
    })
    .map(|q| q.amount)
}

const XSTOCK_GLOBAL: &str = "Crvp3VHo4eqyARzFsnwygu3Y9aWgfy9zupQtcVVuZN2K";
const XSTOCK_QUOTE: &str = "Xsv9hRk1z5ystj9MhnA7Lq4vjSsLwzL2nxrwmwtD3re";
const TAXED_COIN: &str = "Hx7MSbbtqKhyXwXRK8bvpFgQ8v9vdDsAwSQGMLJywQ3p";

/// **The virtual reserves the program derives**: on each curve, those the
/// creator's buy logged, and on one made with no buy after it.
#[test]
fn a_curve_opens_on_the_reserves_the_program_derives() {
    for name in ["sol", "taxed", "xstock"] {
        let c = case(name);
        let a = &c.created.account;
        assert_eq!(
            (a.virtual_base, a.virtual_quote),
            (number(&c, "virtualBase"), number(&c, "virtualQuote")),
            "{name}"
        );
        assert_eq!((a.real_base, a.real_quote, a.status), (0, 0, 0));
    }
    // `Xsc9qv…`'s curve (`launchlab-nodev`): 4,384,230,066 raised.
    assert_eq!(
        opening(1_000_000_000_000_000, 793_100_000_000_000, 4_384_230_066, 0),
        Some((1_073_025_605_664_249, 1_547_419_312))
    );
    assert_eq!(opening(1_000, 1_000, 1, 0), None);
}

/// **The creator's buy on a curve quoted in wrapped SOL** (`3x1QVWcZ…`):
/// 0.1 SOL for 3,520,354,694,549 of the coin, with nothing held but the
/// two configs. The coin is of Token-2022 and the call gave it no fee: it
/// is not read.
#[test]
fn a_curve_in_sol_pays_the_creators_buy() {
    let c = case("sol");
    assert!(c.created.base_untaxed);
    assert_eq!(c.created.programs, [TOKEN_2022_PROGRAM, TOKEN_PROGRAM]);
    let configs = chain(&[
        (
            "sol",
            "6s1xP3hpbAfFoNtUNF8mfHsjr2Bd97JxFJRWLbL6aHuX",
            PROGRAM,
        ),
        (
            "xstock",
            "4E876qZTE9FJMrBzgVtBrSrzz2TLivB5Y5QXPjB4gZL7",
            PROGRAM,
        ),
    ]);
    let pool = LaunchLabPool::created(c.pool, &c.created, &configs).unwrap();
    assert_eq!(pool.state().quote_mint, WRAPPED_SOL_MINT);
    assert_eq!(buy(&c, &pool, &configs), Ok(number(&c, "received")));
    assert_eq!(number(&c, "received"), 3_520_354_694_549);
    // A curve whose configs are not held opens nothing.
    assert!(matches!(
        LaunchLabPool::created(c.pool, &c.created, &Chain::new()),
        Err(Refusal::NotHeld(_))
    ));
}

/// **A quote of Token-2022 is read at every quote** (`qrXpy5Ax…`, a curve
/// quoted in a stock token): the quote names it where it is not held, and
/// with it held pays the creator's buy, 31,327,506 of the stock for
/// 34,245,820,178,012 of the coin.
#[test]
fn a_quote_of_token_2022_is_read() {
    let c = case("xstock");
    let configs = chain(&[
        ("created", XSTOCK_GLOBAL, PROGRAM),
        (
            "xstock",
            "4E876qZTE9FJMrBzgVtBrSrzz2TLivB5Y5QXPjB4gZL7",
            PROGRAM,
        ),
    ]);
    let pool = LaunchLabPool::created(c.pool, &c.created, &configs).unwrap();
    assert_eq!(
        buy(&c, &pool, &configs),
        Err(Refusal::NotHeld(XSTOCK_QUOTE.parse().unwrap()))
    );
    let mut held = configs.clone();
    held.extend(chain(&[("created", XSTOCK_QUOTE, TOKEN_2022_PROGRAM)]));
    assert_eq!(buy(&c, &pool, &held), Ok(number(&c, "received")));
    assert_eq!(number(&c, "received"), 34_245_820_178_012);
}

/// **A coin the call gave a fee is read** (`2rnCVX6i…`): a curve quoted
/// in a token that withholds on every transfer, its coin made with a fee
/// of 1 %. The quote names the coin where it is not held; with both mints
/// held it pays the creator's buy at what reached the wallet, 72,786,986
/// of the quote for 22,351,274,008,444 of the coin (22,577,044,452,974
/// out of the vault, less the coin's fee).
#[test]
fn a_coin_with_a_fee_is_read() {
    let c = case("taxed");
    assert!(!c.created.base_untaxed);
    let mut configs = chain(&[
        (
            "taxed-quote",
            "BAaaPFw56GwxoFUEUPvNWmWpeTNATC2dxorbmigfDnhX",
            PROGRAM,
        ),
        (
            "taxed-quote",
            "6BwHHDg3u1854jC8PDLXvR4spTcLNaoBxLJNGC4nTESt",
            PROGRAM,
        ),
        (
            "taxed-quote",
            "Pren1FvFX6J3E4kXhJuCiAD5aDmGEb7qJRncwA8Lkhw",
            TOKEN_2022_PROGRAM,
        ),
    ]);
    // The quote's fee as the transaction shows it in force: 3 % of the
    // 72,786,986 sent, 70,603,376 reached the vault. The quote's mint was
    // recorded later, its fee changed since: its two schedules are written
    // back to 300 basis points.
    let quote: Address = "Pren1FvFX6J3E4kXhJuCiAD5aDmGEb7qJRncwA8Lkhw"
        .parse()
        .unwrap();
    let mint = configs.get_mut(&quote).unwrap();
    let mut data = mint.data.to_vec();
    for at in [299, 317] {
        data[at..at + 2].copy_from_slice(&300u16.to_le_bytes());
    }
    mint.data = Arc::from(data);
    let pool = LaunchLabPool::created(c.pool, &c.created, &configs).unwrap();
    assert_eq!(
        buy(&c, &pool, &configs),
        Err(Refusal::NotHeld(TAXED_COIN.parse().unwrap()))
    );
    let mut held = configs.clone();
    held.extend(chain(&[("created", TAXED_COIN, TOKEN_2022_PROGRAM)]));
    assert_eq!(buy(&c, &pool, &held), Ok(number(&c, "received")));
    assert_eq!(number(&c, "received"), 22_351_274_008_444);
}

/// **A leg reads no coin the call made without a fee**: on the curve
/// quoted in SOL, the coin, of Token-2022, is declared at the costliest
/// mint that moves whole where the caller does not hold it, the leg
/// otherwise the one it builds with the coin held, as mainnet holds it.
/// A coin the call does not show made without a fee is read, and named.
#[test]
fn a_leg_of_a_created_curve_reads_no_coin_made_without_a_fee() {
    let c = case("sol");
    let configs = chain(&[
        (
            "sol",
            "6s1xP3hpbAfFoNtUNF8mfHsjr2Bd97JxFJRWLbL6aHuX",
            PROGRAM,
        ),
        (
            "xstock",
            "4E876qZTE9FJMrBzgVtBrSrzz2TLivB5Y5QXPjB4gZL7",
            PROGRAM,
        ),
        // What the leg's rent of the fee vaults is read at.
        (
            "sol",
            "So11111111111111111111111111111111111111112",
            TOKEN_PROGRAM,
        ),
    ]);
    let pool = LaunchLabPool::created(c.pool, &c.created, &configs).unwrap();
    let trader = Address::new_from_array([7; 32]);
    let coin = pool.state().base_mint;
    let req = LegReq {
        trader,
        recipient: trader,
        payer: trader,
        input: WRAPPED_SOL_MINT,
        output: coin,
        amount_in: 100_000_000,
        amount_out: 3_520_354_694_549,
        slippage_bps: 100,
        mode: Mode::ExactIn,
        walk_steps: None,
        walk: Walk::WIDEST,
    };
    let unread = pool.leg(&req, &configs, &c.clock).unwrap();
    let mut held = configs.clone();
    held.insert(
        coin,
        Account {
            data: Arc::from(file(
                "created/C4amisWU26jrn4fNCj4t4EQnEjBJYCDTTFrkqgxX5LDy.bin",
            )),
            owner: TOKEN_2022_PROGRAM,
            lamports: 1,
        },
    );
    let read = pool.leg(&req, &held, &c.clock).unwrap();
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
    let unshown = Created {
        base_untaxed: false,
        ..c.created
    };
    let pool = LaunchLabPool::created(c.pool, &unshown, &configs).unwrap();
    assert_eq!(
        pool.leg(&req, &configs, &c.clock).err(),
        Some(dad_venue::Decline::NotHeld(coin))
    );
}

/// The closure's text reads to the parts the call names.
#[test]
fn the_calls_closure_is_the_texts() {
    let c = case("sol");
    let a = &c.created.account;
    let text = Closure {
        global_config: a.global_config.to_string(),
        platform_config: a.platform_config.to_string(),
        base_mint: a.base_mint.to_string(),
        quote_mint: a.quote_mint.to_string(),
        base_vault: a.base_vault.to_string(),
        quote_vault: a.quote_vault.to_string(),
        base_token_program: TOKEN_2022_PROGRAM.to_string(),
        quote_token_program: TOKEN_PROGRAM.to_string(),
        platform_fee_recipient: None,
        creator_fee_recipient: None,
        base_decimals: 6,
        quote_decimals: 9,
        missing: Vec::new(),
    };
    let accounts: Vec<Address> = c.v["initializeAccounts"]
        .as_array()
        .unwrap()
        .iter()
        .map(|k| k.as_str().unwrap().parse().unwrap())
        .collect();
    let (_, closure, _) =
        Created::of_initialize(&hex(c.v["initializeData"].as_str().unwrap()), &accounts, 9)
            .unwrap();
    assert_eq!(text.typed(), Ok(closure));
    assert_eq!(Created::of_initialize(&[0; 8], &accounts, 9), None);
}
