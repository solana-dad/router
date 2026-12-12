//! The pool's parts in a pool frame, and a pool opened from them: what
//! travels is what the feed writes, and a pool opened from its frames
//! answers as the same pool opened from its accounts, as far as its frames
//! say.

use std::collections::HashMap;
use std::sync::Arc;

use dad_frame::{Atoms, Kind, PoolFrame};
use dad_token::address::TOKEN_PROGRAM;
use dad_venue::{
    Account, Accounts, Address, Clock, Held, LegReq, Mode, Pool, Query, Quoted, Refusal, Venue,
    Walk,
};
use dad_venue_raydium_v4::accounts::AmmInfo;
use dad_venue_raydium_v4::frame::{Closure, RaydiumV4Frame, State};
use dad_venue_raydium_v4::program::PROGRAM;
use dad_venue_raydium_v4::{V4Pool, MODULE};

type Vault = (&'static str, &'static [u8]);
type Recorded = (
    &'static str,
    &'static str,
    &'static [u8],
    Vault,
    Vault,
    (u64, i64, u64),
);
const POOLS: &[Recorded] = &include!("data/cases.in");

type Answer = Result<(u64, u64), &'static str>;
type Swap = (
    &'static str,
    &'static [(u8, usize, &'static [u8])],
    i64,
    bool,
    bool,
    u64,
    Answer,
);
const SWAPS: &[Swap] = &include!("data/swaps.in");

type Chain = HashMap<Address, Account>;

/// Nothing held: what a pool opened from its frames quotes with.
struct Nothing;

impl Accounts for Nothing {
    fn get(&self, _: &Address) -> Held {
        Held::NotHeld
    }
}

fn at(s: &str) -> Address {
    s.parse().unwrap()
}

/// A recorded pool's chain, its address and the clock it was read at.
fn recorded(name: &str) -> (Chain, Address, Clock) {
    let (_, pool, bytes, coin_vault, pc_vault, (slot, unix_timestamp, epoch)) = POOLS
        .iter()
        .find(|recorded| recorded.0 == name)
        .unwrap_or_else(|| panic!("no recorded pool {name}"));
    let account = |owner: Address, data: &[u8]| Account {
        data: Arc::from(data),
        owner,
        lamports: 1,
    };
    let chain = Chain::from([
        (at(pool), account(PROGRAM, bytes)),
        (at(coin_vault.0), account(TOKEN_PROGRAM, coin_vault.1)),
        (at(pc_vault.0), account(TOKEN_PROGRAM, pc_vault.1)),
    ]);
    let clock = Clock {
        slot: *slot,
        unix_timestamp: *unix_timestamp,
        epoch: *epoch,
    };
    (chain, at(pool), clock)
}

fn balance(chain: &Chain, vault: &Address) -> u64 {
    u64::from_le_bytes(chain[vault].data[64..72].try_into().unwrap())
}

/// The closure a feed writes of the pool `chain` holds.
fn closure(info: &AmmInfo) -> Closure {
    Closure {
        base_vault: info.coin_vault.to_string(),
        quote_vault: info.pc_vault.to_string(),
        base_mint: info.coin_mint.to_string(),
        quote_mint: info.pc_mint.to_string(),
        base_decimals: 6,
        quote_decimals: 9,
    }
}

/// The state a feed writes of the pool `chain` holds: each vault less what
/// the pool owes out of it, and the vaults. `None` where a vault holds
/// less than that: no transaction leaves such a state, and no frame says
/// it.
fn state(chain: &Chain, info: &AmmInfo) -> Option<State> {
    let (coin, pc) = (
        balance(chain, &info.coin_vault),
        balance(chain, &info.pc_vault),
    );
    Some(State {
        coin_reserve: Atoms(coin.checked_sub(info.need_take_pnl_coin)?),
        pc_reserve: Atoms(pc.checked_sub(info.need_take_pnl_pc)?),
        coin_vault: Some(Atoms(coin)),
        pc_vault: Some(Atoms(pc)),
    })
}

fn from_frame(chain: &Chain, key: Address) -> Option<V4Pool> {
    let info = AmmInfo::decode(&chain[&key].data).unwrap();
    let state = state(chain, &info)?;
    Some(V4Pool::from_frame(key, &closure(&info), &state, &info).unwrap())
}

fn ask(
    pool: &dyn Pool,
    accounts: &dyn Accounts,
    clock: &Clock,
    input: Address,
    amount: u64,
    mode: Mode,
) -> Result<Quoted, Refusal> {
    pool.quote(&Query {
        accounts,
        clock,
        input,
        amount,
        mode,
        walk: Walk::WIDEST,
    })
}

// --- what travels -----------------------------------------------------------------

/// The first swap of the feed's frames (`data/frames/swaps.jsonl`).
fn a_swaps_frame() -> String {
    feed_swaps().remove(0).frame
}

#[test]
fn a_pools_frames_read_as_its_parts_and_are_written_back_byte_for_byte() {
    let text = a_swaps_frame();
    let frame: PoolFrame<RaydiumV4Frame> = serde_json::from_str(&text).unwrap();
    assert_eq!(frame.kind, Kind::Swap);
    assert_eq!(frame.venue, MODULE.info().name);
    assert_eq!(serde_json::to_string(&frame).unwrap(), text);
    // The hash the feed wrote is the closure's.
    let closure = frame.closure.as_ref().unwrap();
    assert_eq!(Some(closure.hash(&frame.pool).unwrap()), frame.closure_hash);
    // Any field of it moves the hash.
    let other = Closure {
        quote_decimals: closure.quote_decimals + 1,
        ..closure.clone()
    };
    assert_ne!(
        other.hash(&frame.pool).unwrap(),
        closure.hash(&frame.pool).unwrap()
    );
    // A state without the vaults is written without them.
    let state = frame.state.clone().unwrap();
    let bare = State {
        coin_vault: None,
        pc_vault: None,
        ..state.clone()
    };
    let text = serde_json::to_string(&bare).unwrap();
    assert!(!text.contains("Vault"), "{text}");
    assert_eq!(serde_json::from_str::<State>(&text).unwrap(), bare);
    // A frame of another venue is not this pool's.
    let foreign = text.replace("\"RaydiumV4\"", "\"AnotherVenue\"");
    assert!(serde_json::from_str::<PoolFrame<RaydiumV4Frame>>(&foreign).is_err());
}

// --- a pool opened from its frames ------------------------------------------------

/// **Every swap the program ran in the bench is the quote of the pool
/// opened from its frames**, which reads no account: what it paid or took
/// and the fee, and the same refusal where the module had no number. But
/// for what the frames do not say: a frozen vault, which the pool opened
/// from its account sees and the program stops at, and a vault that holds
/// less than the fees the pool owes, which no frame states.
#[test]
fn the_programs_answers_are_the_quotes_of_the_pool_opened_from_its_frames() {
    let (mut numbers, mut refusals, mut unseen) = (0, 0, HashMap::new());
    for (name, patches, unix_timestamp, coin_in, exact_in, amount, answer) in SWAPS {
        let (mut chain, key, clock) = recorded(name);
        let info = AmmInfo::decode(&chain[&key].data).unwrap();
        for (which, at, bytes) in *patches {
            let account = match which {
                0 => key,
                1 => info.coin_vault,
                2 => info.pc_vault,
                other => panic!("no account {other}"),
            };
            let held = chain.get_mut(&account).unwrap();
            let mut data = held.data.to_vec();
            data[*at..*at + bytes.len()].copy_from_slice(bytes);
            held.data = Arc::from(data);
        }
        let clock = Clock {
            unix_timestamp: *unix_timestamp,
            ..clock
        };
        let info = AmmInfo::decode(&chain[&key].data).unwrap();
        let input = if *coin_in {
            info.coin_mint
        } else {
            info.pc_mint
        };
        let mode = if *exact_in {
            Mode::ExactIn
        } else {
            Mode::ExactOut
        };
        let what = format!("{name} {patches:?} {unix_timestamp} {input} {amount} {mode:?}");
        let frozen = [info.coin_vault, info.pc_vault]
            .iter()
            .any(|vault| chain[vault].data[108] == 2);
        let Some(pool) = from_frame(&chain, key) else {
            assert_eq!(answer.err(), Some("degenerate"), "{what}");
            *unseen.entry("owes more than a vault holds").or_insert(0) += 1;
            continue;
        };
        let quoted = ask(&pool, &Nothing, &clock, input, *amount, mode);
        match answer {
            Ok((paid, fee)) => {
                assert_eq!(
                    quoted,
                    Ok(Quoted {
                        amount: *paid,
                        fee_amount: *fee,
                        fee_mint: input,
                        walk_steps: None,
                    }),
                    "{what}"
                );
                numbers += 1;
            }
            // What the pool would answer past the freeze is its own.
            Err("inactive") if frozen => {
                *unseen.entry("a frozen vault").or_insert(0) += 1;
            }
            Err(label) => {
                assert_eq!(
                    quoted.as_ref().map_err(Refusal::label),
                    Err(*label),
                    "{what}"
                );
                refusals += 1;
            }
        }
    }
    assert_eq!((numbers, refusals), (804, 494));
    assert_eq!(
        unseen,
        HashMap::from([("owes more than a vault holds", 24), ("a frozen vault", 28)])
    );
}

/// **The pool opened from its frames quotes as the pool opened from its
/// accounts**, on every recorded pool, at every size from an atom to past
/// what the pool holds, each way and each mode; and builds the same leg.
#[test]
fn a_pool_from_its_frames_is_the_pool_from_its_accounts() {
    let mut compared = 0;
    for (name, ..) in POOLS {
        let (chain, key, clock) = recorded(name);
        let Some(framed) = from_frame(&chain, key) else {
            continue;
        };
        let opened = V4Pool::at(key, &chain).unwrap();
        assert_eq!(framed.pair(), opened.pair(), "{name}");
        // The frozen vault is the one thing the frames do not say.
        let info = AmmInfo::decode(&chain[&key].data).unwrap();
        if [info.coin_vault, info.pc_vault]
            .iter()
            .any(|vault| chain[vault].data[108] == 2)
        {
            continue;
        }
        for input in [info.coin_mint, info.pc_mint] {
            for mode in [Mode::ExactIn, Mode::ExactOut] {
                for amount in (0..64)
                    .map(|bits| 1u64 << bits)
                    .chain([u64::MAX, 3, 999_999])
                {
                    assert_eq!(
                        ask(&framed, &Nothing, &clock, input, amount, mode),
                        ask(&opened, &chain, &clock, input, amount, mode),
                        "{name} {input} {amount} {mode:?}"
                    );
                    assert_eq!(
                        framed.at_spot(&Query {
                            accounts: &Nothing,
                            clock: &clock,
                            input,
                            amount,
                            mode,
                            walk: Walk::WIDEST,
                        }),
                        opened.at_spot(&Query {
                            accounts: &chain,
                            clock: &clock,
                            input,
                            amount,
                            mode,
                            walk: Walk::WIDEST,
                        }),
                        "{name} {input} {amount} {mode:?}"
                    );
                    compared += 1;
                }
            }
            let trader = Address::new_from_array([50; 32]);
            let req = LegReq {
                trader,
                recipient: trader,
                payer: trader,
                input,
                output: framed.pair().other(&input).unwrap().mint,
                amount_in: 1_000,
                amount_out: 1,
                slippage_bps: 100,
                mode: Mode::ExactIn,
                walk_steps: None,
                walk: Walk::WIDEST,
            };
            assert_eq!(
                framed.leg(&req, &Nothing, &clock).map(|leg| leg.swap),
                opened.leg(&req, &chain, &clock).map(|leg| leg.swap),
                "{name}"
            );
        }
        // It reads nothing.
        assert!(framed
            .reads(&info.coin_mint, Walk::WIDEST, &Nothing)
            .is_empty());
    }
    assert!(compared > 1_000, "{compared}");
}

/// The next frame moves the pool, and nothing else of it.
#[test]
fn the_next_frame_moves_the_pool() {
    let (chain, key, clock) = recorded("sol-usdc");
    let info = AmmInfo::decode(&chain[&key].data).unwrap();
    let pool = from_frame(&chain, key).unwrap();
    let mut next = state(&chain, &info).unwrap();
    next.coin_reserve = Atoms(next.coin_reserve.0 * 2);
    let moved = pool.with_state(&next);
    let quote = |pool: &V4Pool| {
        ask(
            pool,
            &Nothing,
            &clock,
            info.pc_mint,
            1_000_000,
            Mode::ExactIn,
        )
    };
    assert!(quote(&moved).unwrap().amount > quote(&pool).unwrap().amount);
    let again = V4Pool::from_frame(key, &closure(&info), &next, &info).unwrap();
    assert_eq!(quote(&moved), quote(&again));
}

/// A closure that is not the account's pool's opens nothing: the frames
/// and the account are of two pools.
#[test]
fn the_frames_of_another_pool_open_nothing() {
    let (chain, key, _) = recorded("sol-usdc");
    let info = AmmInfo::decode(&chain[&key].data).unwrap();
    let state = state(&chain, &info).unwrap();
    let mut other = closure(&info);
    other.base_vault = other.quote_vault.clone();
    assert_eq!(
        V4Pool::from_frame(key, &other, &state, &info).err(),
        Some(Refusal::Degenerate(
            "the closure is not the pool's account's"
        ))
    );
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

/// **Every swap of the feed's frames is the program's number**, quoted on
/// the pool opened from the frame's closure, the state before the swap and
/// the pool's account: what the trader received for an exact input, what
/// it paid for an exact output, to the atom. Each frame reads as this
/// module's parts and is written back byte for byte, and the hash the feed
/// wrote is its closure's. The feed's earlier quoting code answered the
/// same number on each.
#[test]
fn every_swap_of_the_feeds_frames_is_the_programs_number() {
    let swaps = feed_swaps();
    assert!(swaps.len() >= 20, "{}", swaps.len());
    for swap in &swaps {
        let name = &swap.name;
        let frame: PoolFrame<RaydiumV4Frame> = serde_json::from_str(&swap.frame).unwrap();
        assert_eq!(serde_json::to_string(&frame).unwrap(), swap.frame, "{name}");
        let closure = frame.closure.as_ref().unwrap();
        assert_eq!(closure.hash(&frame.pool).ok(), frame.closure_hash, "{name}");
        let before: State = serde_json::from_value(swap.before.clone()).unwrap();
        let key: Address = frame.pool.parse().unwrap();
        let info = AmmInfo::decode(&swap.accounts[&key].data).unwrap();
        let pool = V4Pool::from_frame(key, closure, &before, &info).unwrap();
        let quoted = ask(
            &pool,
            &Nothing,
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
