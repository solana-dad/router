//! The curve's parts in a pool frame, and a curve opened from them: what
//! travels is what the feed writes, and a curve opened from its frames
//! answers as the same curve opened from its accounts, as far as its frames
//! say.

use std::collections::HashMap;
use std::sync::Arc;

use dad_frame::{Big, Kind, PoolFrame};
use dad_venue::{Account, Address, Clock, Mode, Pool, Query, Quoted, Refusal, Venue, Walk};
use dad_venue_meteora_dbc::accounts::VirtualPool;
use dad_venue_meteora_dbc::frame::{Closure, MeteoraDbcFrame, State};
use dad_venue_meteora_dbc::{DbcPool, MODULE};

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

/// Where the curve's account keeps its price and the quote it tracks.
const QUOTE_RESERVE_AT: usize = 240;
const SQRT_PRICE_AT: usize = 280;

/// The swap's frame, its closure, the state before it, the curve's account
/// with another price and quote reserve than that state's, and the chain a
/// reader of its frames holds: the config and the mints.
struct Opened {
    frame: PoolFrame<MeteoraDbcFrame>,
    closure: Closure,
    before: State,
    elsewhere: VirtualPool,
    key: Address,
    held: Chain,
}

fn opened(swap: &FeedSwap) -> Opened {
    let frame: PoolFrame<MeteoraDbcFrame> = serde_json::from_str(&swap.frame).unwrap();
    let closure = frame.closure.clone().unwrap();
    let before: State = serde_json::from_value(swap.before.clone()).unwrap();
    let key: Address = frame.pool.parse().unwrap();
    let mut bytes = swap.accounts[&key].data.to_vec();
    bytes[QUOTE_RESERVE_AT..QUOTE_RESERVE_AT + 8].copy_from_slice(&1u64.to_le_bytes());
    bytes[SQRT_PRICE_AT..SQRT_PRICE_AT + 16].copy_from_slice(&(1u128 << 64).to_le_bytes());
    let elsewhere = VirtualPool::decode(&bytes).unwrap();
    let mut held = swap.accounts.clone();
    held.remove(&key);
    Opened {
        frame,
        closure,
        before,
        elsewhere,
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
fn a_curves_frames_read_as_its_parts_and_are_written_back_byte_for_byte() {
    let swap = feed_swaps().remove(0);
    let frame: PoolFrame<MeteoraDbcFrame> = serde_json::from_str(&swap.frame).unwrap();
    assert_eq!(frame.kind, Kind::Swap);
    assert_eq!(frame.venue, MODULE.info().name);
    assert_eq!(serde_json::to_string(&frame).unwrap(), swap.frame);
    let closure = frame.closure.clone().unwrap();
    let hash = closure.hash(&frame.pool).unwrap();
    // The accounts a coin's transfer program needs enter the hash after
    // everything else, and only where there are some.
    let hooked = Closure {
        transfer_hook_accounts: Some(vec![closure.config.clone()]),
        ..closure.clone()
    };
    assert_ne!(hooked.hash(&frame.pool).unwrap(), hash);
    let text = serde_json::to_string(&closure).unwrap();
    assert!(!text.contains("transferHook"), "{text}");
    let foreign = swap.frame.replace("\"MeteoraDbc\"", "\"AnotherVenue\"");
    assert!(serde_json::from_str::<PoolFrame<MeteoraDbcFrame>>(&foreign).is_err());
}

/// **Every swap of the feed's frames is the program's number**, quoted on
/// the curve opened from the frame's closure, the state before the swap and
/// the curve's account as its holder had it then, written with another
/// price and quote reserve which the frame's state replaces, with its
/// config and its mints: what the trader received for an exact input, to
/// the atom, on fee schedules, dynamic fees and rate limiters. Each frame
/// reads as this module's parts and is written back byte for byte, and the
/// hash the feed wrote is its closure's. The feed's earlier quoting code
/// answered the same number on each.
#[test]
fn every_swap_of_the_feeds_frames_is_the_programs_number() {
    let swaps = feed_swaps();
    assert!(swaps.len() >= 90, "{}", swaps.len());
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
        // The buy that completes its curve reads the vault of the coin:
        // before the buy it held what the frame's state after says it holds
        // and what the buy paid out of it.
        let mut before = o.before.clone();
        let after = o.frame.state.as_ref().and_then(|state| state.base_vault);
        if let (None, Some(after), Mode::ExactIn) = (before.base_vault, after, swap.mode) {
            if swap.input == o.closure.quote_mint.parse::<Address>().unwrap() {
                before.base_vault = Some(dad_frame::Atoms(after.0 + swap.program));
            }
        }
        let curve = DbcPool::from_frame(o.key, &o.closure, &before, &o.elsewhere, &o.held)
            .unwrap_or_else(|r| panic!("{name}: {r}"));
        let quoted = ask(
            &curve,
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

/// **The curve opened from its frames quotes as the curve opened from its
/// account** at the same state, on each curve of the feed's frames at the
/// state before its swap: at every size from an atom to past what the
/// curve holds, each way and each mode.
#[test]
fn a_curve_from_its_frames_is_the_curve_from_its_account() {
    let mut compared = 0;
    for swap in feed_swaps() {
        let name = &swap.name;
        let o = opened(&swap);
        let framed =
            DbcPool::from_frame(o.key, &o.closure, &o.before, &o.elsewhere, &o.held).unwrap();
        let from_account = DbcPool::at(o.key, &swap.accounts).unwrap();
        assert_eq!(framed.state(), from_account.state(), "{name}");
        let pair = framed.pair();
        for input in [pair.base.mint, pair.quote.mint] {
            for mode in [Mode::ExactIn, Mode::ExactOut] {
                for amount in (0..64)
                    .step_by(3)
                    .map(|bits| 1u64 << bits)
                    .chain([u64::MAX])
                {
                    let from_frames = ask(&framed, &o.held, &swap.clock, input, amount, mode);
                    let account = ask(
                        &from_account,
                        &swap.accounts,
                        &swap.clock,
                        input,
                        amount,
                        mode,
                    );
                    // The swap that completes the curve reads its vault of
                    // the coin: the frame's state carries it or not, and the
                    // reader of the frames holds no such account.
                    if from_frames == Err(Refusal::NotHeld(o.elsewhere.base_vault)) {
                        continue;
                    }
                    assert_eq!(from_frames, account, "{name} {input} {amount} {mode:?}");
                    compared += 1;
                }
            }
        }
    }
    assert!(compared > 1_000, "{compared}");
}

/// The next frame moves the curve; a closure that is not the account's
/// curve's opens nothing.
#[test]
fn the_next_frame_moves_the_curve_and_another_curves_frames_open_nothing() {
    let swap = feed_swaps().remove(0);
    let o = opened(&swap);
    let curve = DbcPool::from_frame(o.key, &o.closure, &o.before, &o.elsewhere, &o.held).unwrap();
    let mut next = o.before.clone();
    next.sqrt_price = Big(next.sqrt_price.0 + next.sqrt_price.0 / 10);
    let moved = curve.with_state(&next);
    let again = DbcPool::from_frame(o.key, &o.closure, &next, &o.elsewhere, &o.held).unwrap();
    assert_eq!(moved.state(), again.state());
    assert_ne!(moved.state(), curve.state());
    let mut other = o.closure.clone();
    other.base_vault = other.quote_vault.clone();
    assert_eq!(
        DbcPool::from_frame(o.key, &other, &o.before, &o.elsewhere, &o.held).err(),
        Some(Refusal::Degenerate(
            "the closure is not the curve's account's"
        ))
    );
}
