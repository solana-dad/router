//! The pool's parts in a pool frame, and the pool its closure names: what
//! travels is what the feed writes, and the pool a frame names is quoted on
//! its account.

use std::collections::HashMap;
use std::sync::Arc;

use dad_frame::{Kind, PoolFrame};
use dad_venue::{Account, Address, Clock, Mode, Pool, Query, Quoted, Refusal, Venue, Walk};
use dad_venue_meteora_damm_v2::frame::{Closure, MeteoraDammV2Frame, State};
use dad_venue_meteora_damm_v2::{DammV2Pool, MODULE};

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
    let frame: PoolFrame<MeteoraDammV2Frame> = serde_json::from_str(&swap.frame).unwrap();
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
    // A deposit's state has neither the price nor the liquidity.
    let state = frame.state.clone().unwrap();
    let bare = State {
        sqrt_price: None,
        liquidity: None,
        ..state
    };
    let text = serde_json::to_string(&bare).unwrap();
    assert!(
        !text.contains("sqrtPrice") && !text.contains("liquidity"),
        "{text}"
    );
    let foreign = swap.frame.replace("\"MeteoraDammV2\"", "\"AnotherVenue\"");
    assert!(serde_json::from_str::<PoolFrame<MeteoraDammV2Frame>>(&foreign).is_err());
}

/// **Every swap of the feed's frames is the program's number**, quoted on
/// the pool its frame's closure names, opened from its account as read
/// before the swap, with its mints: what the trader received for an exact
/// input, what it paid for an exact output, to the atom. The frame's state
/// before is the account's. Each frame reads as this module's parts and is
/// written back byte for byte, and the hash the feed wrote is its
/// closure's. The feed's earlier quoting code answered the same number on
/// each.
#[test]
fn every_swap_of_the_feeds_frames_is_the_programs_number() {
    let swaps = feed_swaps();
    assert!(swaps.len() >= 40, "{}", swaps.len());
    for swap in &swaps {
        let name = &swap.name;
        let frame: PoolFrame<MeteoraDammV2Frame> = serde_json::from_str(&swap.frame).unwrap();
        assert_eq!(serde_json::to_string(&frame).unwrap(), swap.frame, "{name}");
        let closure = frame.closure.clone().unwrap();
        assert_eq!(closure.hash(&frame.pool).ok(), frame.closure_hash, "{name}");
        let key: Address = frame.pool.parse().unwrap();
        let pool = DammV2Pool::from_frame(key, &closure, &swap.accounts)
            .unwrap_or_else(|r| panic!("{name}: {r}"));
        let before: State = serde_json::from_value(swap.before.clone()).unwrap();
        let tracked = pool.tracked_reserves().unwrap();
        assert_eq!(
            (tracked.a, tracked.b),
            (before.token_a_amount.0, before.token_b_amount.0),
            "{name}"
        );
        let quoted = ask(
            &pool,
            &swap.accounts,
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

/// A closure that is not the account's pool's opens nothing, and nor does
/// a pool whose account is not held.
#[test]
fn another_pools_closure_opens_nothing() {
    let swap = feed_swaps().remove(0);
    let frame: PoolFrame<MeteoraDammV2Frame> = serde_json::from_str(&swap.frame).unwrap();
    let key: Address = frame.pool.parse().unwrap();
    let mut other = frame.closure.clone().unwrap();
    other.token_a_vault = other.token_b_vault.clone();
    assert_eq!(
        DammV2Pool::from_frame(key, &other, &swap.accounts).err(),
        Some(Refusal::Degenerate(
            "the closure is not the pool's account's"
        ))
    );
    let mut without = swap.accounts.clone();
    without.remove(&key);
    assert_eq!(
        DammV2Pool::from_frame(key, frame.closure.as_ref().unwrap(), &without).err(),
        Some(Refusal::NotHeld(key))
    );
}
