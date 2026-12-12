//! The curve's parts in a pool frame, and a curve opened from them: what
//! travels is what the feed writes, and a curve opened from its frames
//! answers as the same curve opened from its accounts, as far as its frames
//! say.

use std::collections::HashMap;
use std::sync::Arc;

use dad_frame::{Atoms, ClosureError, Kind, PoolFrame};
use dad_venue::{Account, Address, Clock, Mode, Pool, Query, Quoted, Refusal, Venue, Walk};
use dad_venue_raydium_launchlab::accounts::PoolState;
use dad_venue_raydium_launchlab::frame::{Closure, RaydiumLaunchLabFrame, State};
use dad_venue_raydium_launchlab::{LaunchLabPool, MODULE};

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

/// The swap's frame, its closure, the state before it, the curve's
/// account and the chain a reader of its frames holds: the configs and the
/// mints.
struct Opened {
    frame: PoolFrame<RaydiumLaunchLabFrame>,
    closure: Closure,
    before: State,
    account: PoolState,
    key: Address,
    held: Chain,
}

fn opened(swap: &FeedSwap) -> Opened {
    let frame: PoolFrame<RaydiumLaunchLabFrame> = serde_json::from_str(&swap.frame).unwrap();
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
fn a_curves_frames_read_as_its_parts_and_are_written_back_byte_for_byte() {
    let swap = feed_swaps().remove(0);
    let frame: PoolFrame<RaydiumLaunchLabFrame> = serde_json::from_str(&swap.frame).unwrap();
    assert_eq!(frame.kind, Kind::Swap);
    // The feed spells the venue as the module's label.
    assert_eq!(frame.venue, MODULE.info().label);
    assert_eq!(serde_json::to_string(&frame).unwrap(), swap.frame);
    let closure = frame.closure.clone().unwrap();
    // A short form names neither fee recipient: no hash.
    let short = Closure {
        platform_fee_recipient: None,
        creator_fee_recipient: None,
        missing: vec!["platformFeeRecipient".into(), "creatorFeeRecipient".into()],
        ..closure.clone()
    };
    assert_eq!(short.hash(&frame.pool), Err(ClosureError::Incomplete));
    let text = serde_json::to_string(&short).unwrap();
    assert!(!text.contains("FeeRecipient\":"), "{text}");
    let foreign = swap
        .frame
        .replace("\"RaydiumLaunchpad\"", "\"AnotherVenue\"");
    assert!(serde_json::from_str::<PoolFrame<RaydiumLaunchLabFrame>>(&foreign).is_err());
}

/// **Every trade of the feed's frames is the program's number**, quoted on
/// the curve opened from the frame's closure, the state before the trade
/// and the curve's account, with its configs and its mints: what the
/// trader received for an exact input, what it paid for an exact output,
/// to the atom, Token-2022 transfer fees included. Each frame reads as this
/// module's parts and is written back byte for byte, and the hash the feed
/// wrote is its closure's. The feed's earlier quoting code answered the
/// same number on each.
#[test]
fn every_trade_of_the_feeds_frames_is_the_programs_number() {
    let swaps = feed_swaps();
    assert!(swaps.len() >= 40, "{}", swaps.len());
    let mut completing = Vec::new();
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
        let curve = LaunchLabPool::from_frame(o.key, &o.closure, &o.before, &o.account, &o.held)
            .unwrap_or_else(|r| panic!("{name}: {r}"));
        let quoted = ask(
            &curve,
            &o.held,
            &swap.clock,
            swap.input,
            swap.amount,
            swap.mode,
        );
        assert_eq!(swap.earlier, Ok(swap.program), "{name}");
        // A buy of more than the curve has left: the program fills it in
        // part and completes the curve.
        let left = o.before.total_base_sell.0 - o.before.real_base.0;
        let after = o.frame.state.as_ref().unwrap();
        if swap.input == o.account.quote_mint
            && swap.mode == Mode::ExactIn
            && after.real_base == after.total_base_sell
        {
            assert_eq!(o.frame.trade.as_ref().unwrap().out_amount.0, left, "{name}");
            assert!(left > 0, "{name}");
            completing.push(name.clone());
            assert_eq!(quoted, Err(Refusal::NoDepth), "{name}: not a full fill");
            let (spent, quote) = curve
                .quote_with_budget(&Query {
                    accounts: &o.held,
                    clock: &swap.clock,
                    input: swap.input,
                    amount: swap.amount,
                    mode: swap.mode,
                    walk: Walk::WIDEST,
                })
                .unwrap_or_else(|r| panic!("{name}: {r}"));
            assert_eq!(spent, o.frame.trade.as_ref().unwrap().in_amount.0, "{name}");
            assert!(spent < swap.amount, "{name}");
            assert_eq!(quote.amount, swap.program, "{name}");
            let fees = o.frame.fees.as_ref().unwrap();
            assert_eq!(
                quote.fee_amount,
                fees.protocol_fee.0 + fees.platform_fee.0 + fees.creator_fee.0,
                "{name}"
            );
        } else {
            let quoted = quoted.unwrap_or_else(|r| panic!("{name}: {r}"));
            assert_eq!(quoted.amount, swap.program, "{name}");
        }
    }
    assert_eq!(completing, ["buy_in_completes_the_curve_47jHLTft.json"]);
}

/// The curve's account with `state` written in it.
fn written(bytes: &[u8], state: &State) -> Vec<u8> {
    let mut d = bytes.to_vec();
    d[17] = state.pool_status;
    for (at, value) in [
        (29, state.total_base_sell),
        (37, state.virtual_base),
        (45, state.virtual_quote),
        (53, state.real_base),
        (61, state.real_quote),
    ] {
        d[at..at + 8].copy_from_slice(&value.0.to_le_bytes());
    }
    d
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
            LaunchLabPool::from_frame(o.key, &o.closure, &o.before, &o.account, &o.held).unwrap();
        let mut chain = swap.accounts.clone();
        let account = chain.get_mut(&o.key).unwrap();
        account.data = Arc::from(written(&account.data, &o.before));
        let from_account = LaunchLabPool::at(o.key, &chain).unwrap();
        assert_eq!(framed.state(), from_account.state(), "{name}");
        for input in [o.account.base_mint, o.account.quote_mint] {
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

/// The next frame moves the curve; a closure that is not the account's
/// curve's opens nothing.
#[test]
fn the_next_frame_moves_the_curve_and_another_curves_frames_open_nothing() {
    let swap = feed_swaps().remove(0);
    let o = opened(&swap);
    let curve =
        LaunchLabPool::from_frame(o.key, &o.closure, &o.before, &o.account, &o.held).unwrap();
    let mut next = o.before.clone();
    next.real_quote = Atoms(next.real_quote.0 * 2);
    let moved = curve.with_state(&next);
    let again = LaunchLabPool::from_frame(o.key, &o.closure, &next, &o.account, &o.held).unwrap();
    assert_eq!(moved.state(), again.state());
    assert_ne!(moved.state(), curve.state());
    let mut other = o.closure.clone();
    other.base_vault = other.quote_vault.clone();
    assert_eq!(
        LaunchLabPool::from_frame(o.key, &other, &o.before, &o.account, &o.held).err(),
        Some(Refusal::Degenerate(
            "the closure is not the curve's account's"
        ))
    );
}
