//! The pool's parts in a pool frame, and a pool opened from them: what
//! travels is what the feed writes, and a pool opened from its frames
//! answers as the same pool opened from its accounts, as far as its frames
//! say.

use std::collections::HashMap;
use std::sync::Arc;

use dad_frame::{Atoms, Kind, PoolFrame};
use dad_venue::{Account, Address, Clock, Mode, Pool, Query, Quoted, Refusal, Venue, Walk};
use dad_venue_raydium_cpmm::accounts::PoolState;
use dad_venue_raydium_cpmm::frame::{Closure, RaydiumCpmmFrame, State};
use dad_venue_raydium_cpmm::program::AUTHORITY;
use dad_venue_raydium_cpmm::{CpmmPool, MODULE};

type Chain = HashMap<Address, Account>;

fn ask(
    pool: &dyn Pool,
    chain: &Chain,
    clock: &Clock,
    input: Address,
    amount: u64,
    mode: Mode,
) -> Result<Quoted, Refusal> {
    pool.quote(&Query {
        accounts: chain,
        clock,
        input,
        amount,
        mode,
        walk: Walk::WIDEST,
    })
}

/// A vault of the pool holding `amount`: a token account of `mint`, of
/// the pools' authority, that moves.
fn vault(mint: &Address, program: Address, amount: u64) -> Account {
    let mut data = vec![0u8; 165];
    data[..32].copy_from_slice(mint.as_ref());
    data[32..64].copy_from_slice(AUTHORITY.as_ref());
    data[64..72].copy_from_slice(&amount.to_le_bytes());
    data[108] = 1;
    Account {
        data: Arc::from(data),
        owner: program,
        lamports: 1,
    }
}

/// The swap's frame, its closure, the state before it, the pool's account
/// and the chain a reader of its frames holds: the pool's config and its
/// mints.
struct Opened {
    frame: PoolFrame<RaydiumCpmmFrame>,
    closure: Closure,
    before: State,
    account: PoolState,
    key: Address,
    held: Chain,
}

fn opened(swap: &FeedSwap) -> Opened {
    let frame: PoolFrame<RaydiumCpmmFrame> = serde_json::from_str(&swap.frame).unwrap();
    let closure = frame.closure.clone().unwrap();
    let before: State = serde_json::from_value(swap.before.clone()).unwrap();
    let key: Address = frame.pool.parse().unwrap();
    let account = PoolState::decode(&swap.accounts[&key].data).unwrap();
    let mut held = swap.accounts.clone();
    held.remove(&key);
    Opened {
        frame,
        closure,
        before,
        account,
        key,
        held,
    }
}

// --- the swaps of a feed's frames, judged by the program ----------------------------

/// One swap a feed's frames carry (`data/frames/`): the frame as the feed
/// wrote it, the pool's state before the swap, the clock, the swap, what
/// the program paid or took on chain, what the feed's earlier quoting code
/// answered, and the accounts a quote reads besides the frame.
struct FeedSwap {
    name: String,
    frame: String,
    before: serde_json::Value,
    clock: Clock,
    input: Address,
    amount: u64,
    mode: Mode,
    program: u64,
    earlier: Result<u64, String>,
    accounts: HashMap<Address, Account>,
}

fn feed_swaps() -> Vec<FeedSwap> {
    let store: serde_json::Value =
        serde_json::from_str(include_str!("data/frames/accounts.json")).unwrap();
    let hex = |text: &str| -> Vec<u8> {
        (0..text.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&text[i..i + 2], 16).unwrap())
            .collect()
    };
    let number = |v: &serde_json::Value| v.as_str().unwrap().parse::<u64>().unwrap();
    include_str!("data/frames/swaps.jsonl")
        .lines()
        .map(|line| {
            let r: serde_json::Value = serde_json::from_str(line).unwrap();
            let accounts = r["accounts"]
                .as_object()
                .unwrap()
                .iter()
                .map(|(key, id)| {
                    let held = &store[id.as_str().unwrap()];
                    let account = Account {
                        data: Arc::from(hex(held["data"].as_str().unwrap())),
                        owner: held["owner"].as_str().unwrap().parse().unwrap(),
                        lamports: 1,
                    };
                    (key.parse().unwrap(), account)
                })
                .collect();
            FeedSwap {
                name: r["name"].as_str().unwrap().to_string(),
                frame: r["frame"].as_str().unwrap().to_string(),
                before: r["before"].clone(),
                clock: Clock {
                    slot: r["clock"]["slot"].as_u64().unwrap(),
                    unix_timestamp: r["clock"]["unixTimestamp"].as_i64().unwrap(),
                    epoch: r["clock"]["epoch"].as_u64().unwrap(),
                },
                input: r["input"].as_str().unwrap().parse().unwrap(),
                amount: number(&r["amount"]),
                mode: match r["mode"].as_str().unwrap() {
                    "ExactIn" => Mode::ExactIn,
                    _ => Mode::ExactOut,
                },
                program: number(&r["program"]),
                earlier: match r["dadQuote"].get("amount") {
                    Some(amount) => Ok(number(amount)),
                    None => Err(r["dadQuote"]["refusal"].as_str().unwrap().to_string()),
                },
                accounts,
            }
        })
        .collect()
}

#[test]
fn a_pools_frames_read_as_its_parts_and_are_written_back_byte_for_byte() {
    let swap = feed_swaps().remove(0);
    let frame: PoolFrame<RaydiumCpmmFrame> = serde_json::from_str(&swap.frame).unwrap();
    assert_eq!(frame.kind, Kind::Swap);
    assert_eq!(frame.venue, MODULE.info().name);
    assert_eq!(serde_json::to_string(&frame).unwrap(), swap.frame);
    let closure = frame.closure.clone().unwrap();
    let other = Closure {
        base_decimals: closure.base_decimals + 1,
        ..closure.clone()
    };
    assert_ne!(
        other.hash(&frame.pool).unwrap(),
        closure.hash(&frame.pool).unwrap()
    );
    let foreign = swap.frame.replace("\"RaydiumCpmm\"", "\"AnotherVenue\"");
    assert!(serde_json::from_str::<PoolFrame<RaydiumCpmmFrame>>(&foreign).is_err());
}

/// **Every swap of the feed's frames is the program's number**, quoted on
/// the pool opened from the frame's closure, the state before the swap and
/// the pool's account, with its config and its mints: what the trader
/// received for an exact input, what it paid for an exact output, to the
/// atom, Token-2022 transfer fees and the creator fee on either side
/// included. Each frame reads as this module's parts and is written back
/// byte for byte, and the hash the feed wrote is its closure's. The feed's
/// earlier quoting code answered the same number on each.
#[test]
fn every_swap_of_the_feeds_frames_is_the_programs_number() {
    let swaps = feed_swaps();
    assert!(swaps.len() >= 40, "{}", swaps.len());
    for swap in &swaps {
        let name = &swap.name;
        let o = opened(swap);
        assert_eq!(
            serde_json::to_string(&o.frame).unwrap(),
            swap.frame,
            "{name}"
        );
        assert_eq!(
            o.closure.hash(&o.frame.pool).ok(),
            o.frame.closure_hash,
            "{name}"
        );
        let pool = CpmmPool::from_frame(o.key, &o.closure, &o.before, &o.account, &o.held)
            .unwrap_or_else(|r| panic!("{name}: {r}"));
        let quoted = ask(
            &pool,
            &o.held,
            &swap.clock,
            swap.input,
            swap.amount,
            swap.mode,
        )
        .unwrap_or_else(|r| panic!("{name}: {r}"));
        assert_eq!(quoted.amount, swap.program, "{name}");
        assert_eq!(swap.earlier, Ok(swap.program), "{name}");
    }
}

/// **The pool opened from its frames quotes as the pool opened from its
/// accounts**, on each pool of the feed's frames at the state before its
/// swap, its vaults holding that state's reserves and the fees its account
/// says it owes: at every size from an atom to past what the pool holds,
/// each way and each mode, the vaults not held.
#[test]
fn a_pool_from_its_frames_is_the_pool_from_its_accounts() {
    let mut compared = 0;
    for swap in feed_swaps() {
        let name = &swap.name;
        let o = opened(&swap);
        let framed =
            CpmmPool::from_frame(o.key, &o.closure, &o.before, &o.account, &o.held).unwrap();
        let (owed_0, owed_1) = o.account.owed().unwrap();
        let mut chain = swap.accounts.clone();
        chain.insert(
            o.account.token_0_vault,
            vault(
                &o.account.token_0_mint,
                o.account.token_0_program,
                o.before.reserve0.0 + owed_0,
            ),
        );
        chain.insert(
            o.account.token_1_vault,
            vault(
                &o.account.token_1_mint,
                o.account.token_1_program,
                o.before.reserve1.0 + owed_1,
            ),
        );
        let from_accounts = CpmmPool::at(o.key, &chain).unwrap();
        assert_eq!(framed.pair(), from_accounts.pair(), "{name}");
        for input in [o.account.token_0_mint, o.account.token_1_mint] {
            for mode in [Mode::ExactIn, Mode::ExactOut] {
                for amount in (0..64)
                    .step_by(3)
                    .map(|bits| 1u64 << bits)
                    .chain([u64::MAX])
                {
                    assert_eq!(
                        ask(&framed, &o.held, &swap.clock, input, amount, mode),
                        ask(&from_accounts, &chain, &swap.clock, input, amount, mode),
                        "{name} {input} {amount} {mode:?}"
                    );
                    compared += 1;
                }
            }
        }
        assert!(
            !framed
                .reads(&o.account.token_0_mint, Walk::WIDEST, &o.held)
                .contains(&o.account.token_0_vault),
            "{name}"
        );
    }
    assert!(compared > 1_000, "{compared}");
}

/// The next frame moves the pool; a closure that is not the account's
/// pool's opens nothing.
#[test]
fn the_next_frame_moves_the_pool_and_another_pools_frames_open_nothing() {
    let swap = feed_swaps().remove(0);
    let o = opened(&swap);
    let pool = CpmmPool::from_frame(o.key, &o.closure, &o.before, &o.account, &o.held).unwrap();
    let mut next = o.before.clone();
    next.reserve0 = Atoms(next.reserve0.0 * 2);
    next.reserve1 = Atoms(next.reserve1.0 * 2);
    let moved = pool.with_state(&next);
    let again = CpmmPool::from_frame(o.key, &o.closure, &next, &o.account, &o.held).unwrap();
    let quote = |pool: &CpmmPool| {
        ask(
            pool,
            &o.held,
            &swap.clock,
            swap.input,
            swap.amount,
            Mode::ExactIn,
        )
    };
    assert_eq!(quote(&moved), quote(&again));
    assert_ne!(quote(&moved), quote(&pool));
    let mut other = o.closure.clone();
    other.amm_config = other.token0_vault.clone();
    assert_eq!(
        CpmmPool::from_frame(o.key, &other, &o.before, &o.account, &o.held).err(),
        Some(Refusal::Degenerate(
            "the closure is not the pool's account's"
        ))
    );
}
