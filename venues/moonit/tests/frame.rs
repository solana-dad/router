//! The curve's parts in a pool frame, and a curve opened from them: what
//! travels is what the feed writes, and a curve opened from its frames
//! answers as the same curve opened from its account, as far as its frames
//! say.

use std::collections::HashMap;
use std::sync::Arc;

use dad_frame::{Atoms, Kind, PoolFrame};
use dad_token::address::TOKEN_PROGRAM;
use dad_venue::{Account, Address, Clock, Mode, Pool, Query, Quoted, Refusal, Venue, Walk};
use dad_venue_moonit::accounts::CurveAccount;
use dad_venue_moonit::frame::{Closure, MoonitFrame, State};
use dad_venue_moonit::program::PROGRAM;
use dad_venue_moonit::{MoonitPool, MODULE};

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

/// The swap's frame, its closure, the state before it, the curve's account
/// as read after the swaps, the tokens its token account holds outside the
/// curve then, and the chain a reader of its frames holds.
struct Opened {
    frame: PoolFrame<MoonitFrame>,
    closure: Closure,
    before: State,
    account: CurveAccount,
    outside: u64,
    key: Address,
    held: Chain,
}

fn opened(swap: &FeedSwap) -> Opened {
    let frame: PoolFrame<MoonitFrame> = serde_json::from_str(&swap.frame).unwrap();
    let closure = frame.closure.clone().unwrap();
    let before: State = serde_json::from_value(swap.before.clone()).unwrap();
    let key: Address = frame.pool.parse().unwrap();
    let account = CurveAccount::decode(&swap.accounts[&key].data).unwrap();
    // The curve's token account: the one token account the line names.
    let balance = swap
        .accounts
        .values()
        .find(|held| held.owner == TOKEN_PROGRAM && held.data.len() == 165)
        .map(|held| u64::from_le_bytes(held.data[64..72].try_into().unwrap()))
        .unwrap();
    let mut held = swap.accounts.clone();
    held.retain(|k, account| *k != key && account.owner == PROGRAM || account.data.len() == 82);
    Opened {
        frame,
        closure,
        before,
        outside: balance - account.curve_amount,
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
fn a_curves_frames_read_as_its_parts_and_are_written_back_byte_for_byte() {
    let swap = feed_swaps().remove(0);
    let frame: PoolFrame<MoonitFrame> = serde_json::from_str(&swap.frame).unwrap();
    assert_eq!(frame.kind, Kind::Swap);
    assert_eq!(frame.venue, MODULE.info().name);
    assert_eq!(serde_json::to_string(&frame).unwrap(), swap.frame);
    let closure = frame.closure.clone().unwrap();
    let other = Closure {
        quote_decimals: closure.quote_decimals + 1,
        ..closure.clone()
    };
    assert_ne!(
        other.hash(&frame.pool).unwrap(),
        closure.hash(&frame.pool).unwrap()
    );
    let foreign = swap.frame.replace("\"Moonit\"", "\"AnotherVenue\"");
    assert!(serde_json::from_str::<PoolFrame<MoonitFrame>>(&foreign).is_err());
}

/// **Every trade of the feed's frames is the program's number**, quoted on
/// the curve opened from the frame's closure, the state before the trade,
/// the curve's account as read after the trades and the tokens its token
/// account held outside the curve then, with the program's config and the
/// coin's mint: what the trader received for an exact input, what it paid
/// for an exact output, to the atom; curves with tokens sent to them
/// outside a trade included. On a buy with SOL pinned on a line, it matches
/// the program's decimal arithmetic, where the feed's earlier code used
/// the exact inverse. Each frame reads as this module's parts
/// and is written back byte for byte, and the hash the feed wrote is its
/// closure's.
#[test]
fn every_trade_of_the_feeds_frames_is_the_programs_number() {
    let swaps = feed_swaps();
    assert!(swaps.len() >= 35, "{}", swaps.len());
    let (mut outside, mut line_buys) = (0, 0);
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
        let curve =
            MoonitPool::from_frame(o.key, &o.closure, &o.before, &o.account, o.outside, &o.held)
                .unwrap_or_else(|r| panic!("{name}: {r}"));
        let quoted = ask(
            &curve,
            &o.held,
            &swap.clock,
            swap.input,
            swap.amount,
            swap.mode,
        );
        outside += usize::from(o.outside > 0);
        if swap.earlier != Ok(swap.program) {
            // The earlier code answered a number off the program's.
            let earlier = *swap.earlier.as_ref().unwrap();
            let off = earlier.abs_diff(swap.program) as f64 / swap.program as f64;
            assert!(off < 3e-11, "{name}: {off}");
            line_buys += 1;
        }
        let quoted = quoted.unwrap_or_else(|r| panic!("{name}: {r}"));
        assert_eq!(quoted.amount, swap.program, "{name}");
    }
    assert!(outside > 0, "no curve with tokens outside it");
    assert_eq!(line_buys, 5);
}

/// The curve's account with `state` written in it, where `outside` tokens
/// sit outside the curve.
fn written(account: &Account, state: &State, outside: u64) -> Account {
    let mut data = account.data.to_vec();
    data[16..24].copy_from_slice(&(state.curve_amount.0 - outside).to_le_bytes());
    Account {
        data: data.into(),
        ..account.clone()
    }
}

/// **The curve opened from its frames quotes as the curve opened from its
/// account** at the same state, on each curve of the feed's frames at the
/// state before its trade: at every size from an atom to past what the
/// curve holds, each way and each mode.
#[test]
fn a_curve_from_its_frames_is_the_curve_from_its_account() {
    let mut compared = 0;
    for swap in feed_swaps() {
        let name = &swap.name;
        let o = opened(&swap);
        let framed =
            MoonitPool::from_frame(o.key, &o.closure, &o.before, &o.account, o.outside, &o.held)
                .unwrap();
        let mut chain = o.held.clone();
        chain.insert(o.key, written(&swap.accounts[&o.key], &o.before, o.outside));
        let from_account = MoonitPool::at(o.key, &chain).unwrap();
        assert_eq!(framed.state(), from_account.state(), "{name}");
        let pair = framed.pair();
        for input in [pair.base.mint, pair.quote.mint] {
            for mode in [Mode::ExactIn, Mode::ExactOut] {
                for amount in (0..64)
                    .step_by(3)
                    .map(|bits| 1u64 << bits)
                    .chain([u64::MAX])
                {
                    assert_eq!(
                        ask(&framed, &o.held, &swap.clock, input, amount, mode),
                        ask(&from_account, &chain, &swap.clock, input, amount, mode),
                        "{name} {input} {amount} {mode:?}"
                    );
                    compared += 1;
                }
            }
        }
    }
    assert!(compared > 1_000, "{compared}");
}

/// The next frame moves the curve; more outside it than its token account
/// holds opens nothing; a closure of another coin opens nothing.
#[test]
fn the_next_frame_moves_the_curve_and_another_curves_frames_open_nothing() {
    let swap = feed_swaps().remove(0);
    let o = opened(&swap);
    let curve =
        MoonitPool::from_frame(o.key, &o.closure, &o.before, &o.account, o.outside, &o.held)
            .unwrap();
    let mut next = o.before.clone();
    next.curve_amount = Atoms(next.curve_amount.0 - 1_000_000_000);
    let moved = curve.with_state(&next, o.outside).unwrap();
    assert_ne!(moved.state(), curve.state());
    assert!(curve.with_state(&o.before, u64::MAX).is_err());
    let mut other = o.closure.clone();
    other.mint = o.key.to_string();
    assert_eq!(
        MoonitPool::from_frame(o.key, &other, &o.before, &o.account, o.outside, &o.held).err(),
        Some(Refusal::Degenerate(
            "the closure is not the curve's account's"
        ))
    );
}
