//! The pool's parts in a pool frame, and a pool opened from them: what
//! travels is what the feed writes, and a pool opened from its frames
//! answers as the same pool opened from its accounts, as far as its frames
//! say.

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use dad_frame::{Atoms, Kind, PoolFrame, SignedAtoms};
use dad_token::address::{RENT_SYSVAR, TOKEN_2022_PROGRAM, TOKEN_PROGRAM, WRAPPED_SOL_MINT};
use dad_venue::{
    Account, Address, Clock, Decline, LegReq, Mode, Pool, Query, Quoted, Refusal, Venue, Walk,
};
use dad_venue_pumpswap::accounts::PoolState;
use dad_venue_pumpswap::frame::{Closure, PumpSwapFrame, State};
use dad_venue_pumpswap::program::{FEE_CONFIG, FEE_PROGRAM, GLOBAL_CONFIG, PROGRAM};
use dad_venue_pumpswap::{CreatorRate, PumpSwapPool, MODULE};

const GLOBAL_CONFIG_BYTES: &[u8] = include_bytes!("data/global-config.bin");
const FEE_CONFIG_BYTES: &[u8] = include_bytes!("data/fee-config.bin");
const TOKEN_POOL: &[u8] = include_bytes!("data/pool-token-quoted.bin");
const TOKEN_POOL_BASE_VAULT: &[u8] = include_bytes!("data/pool-token-quoted-base-vault.bin");
const TOKEN_POOL_QUOTE_VAULT: &[u8] = include_bytes!("data/pool-token-quoted-quote-vault.bin");
const TOKEN_POOL_BASE_MINT: &[u8] = include_bytes!("data/pool-token-quoted-base-mint.bin");
const TOKEN_POOL_QUOTE_MINT: &[u8] = include_bytes!("data/pool-token-quoted-quote-mint.bin");
const SOL_POOL: &[u8] = include_bytes!("data/pool-sol-quoted.bin");
const SOL_POOL_BASE_VAULT: &[u8] = include_bytes!("data/pool-sol-quoted-base-vault.bin");
const SOL_POOL_QUOTE_VAULT: &[u8] = include_bytes!("data/pool-sol-quoted-quote-vault.bin");
const SOL_POOL_BASE_MINT: &[u8] = include_bytes!("data/pool-sol-quoted-base-mint.bin");

const fn at(s: &str) -> Address {
    Address::from_str_const(s)
}

const TOKEN_POOL_KEY: Address = at("Cb7ZRgPLhji3Th7htXyKEqbXvNjPpeTvckXuWakBUhXu");
const SOL_POOL_KEY: Address = at("2eSL31JZrUWq6wrtjbWd5ySeaTCMzb3myNy9keLEeCiL");

const CLOCK: Clock = Clock {
    slot: 469_176_470,
    unix_timestamp: 1_794_600_000,
    epoch: 1_086,
};

type Chain = HashMap<Address, Account>;

fn with(mut chain: Chain, key: Address, owner: Address, data: &[u8], lamports: u64) -> Chain {
    chain.insert(
        key,
        Account {
            data: Arc::from(data),
            owner,
            lamports,
        },
    );
    chain
}

fn rent_sysvar() -> Vec<u8> {
    let mut d = 3_480u64.to_le_bytes().to_vec();
    d.extend_from_slice(&2.0f64.to_le_bytes());
    d.push(50);
    d
}

/// A mint of the token program with no extension: 82 bytes, initialized.
fn plain_mint() -> Vec<u8> {
    let mut d = vec![0u8; 82];
    d[44] = 9;
    d[45] = 1;
    d
}

fn configs() -> Chain {
    let chain = with(Chain::new(), GLOBAL_CONFIG, PROGRAM, GLOBAL_CONFIG_BYTES, 1);
    let chain = with(chain, FEE_CONFIG, FEE_PROGRAM, FEE_CONFIG_BYTES, 1);
    with(chain, RENT_SYSVAR, Address::default(), &rent_sysvar(), 1)
}

/// A recorded pool, as the chain held all of it: the chain and the pool's
/// account.
fn recorded(sol: bool) -> (Chain, Address, PoolState) {
    let (key, pool, base_vault, quote_vault, base_mint) = if sol {
        (
            SOL_POOL_KEY,
            SOL_POOL,
            SOL_POOL_BASE_VAULT,
            SOL_POOL_QUOTE_VAULT,
            SOL_POOL_BASE_MINT,
        )
    } else {
        (
            TOKEN_POOL_KEY,
            TOKEN_POOL,
            TOKEN_POOL_BASE_VAULT,
            TOKEN_POOL_QUOTE_VAULT,
            TOKEN_POOL_BASE_MINT,
        )
    };
    let state = PoolState::decode(pool).unwrap();
    let chain = with(configs(), key, PROGRAM, pool, 5_752_474);
    let chain = with(chain, state.base_mint, TOKEN_2022_PROGRAM, base_mint, 1);
    let chain = if sol {
        with(chain, WRAPPED_SOL_MINT, TOKEN_PROGRAM, &plain_mint(), 1)
    } else {
        with(
            chain,
            state.quote_mint,
            TOKEN_2022_PROGRAM,
            TOKEN_POOL_QUOTE_MINT,
            1,
        )
    };
    let quote_program = if sol {
        TOKEN_PROGRAM
    } else {
        TOKEN_2022_PROGRAM
    };
    let chain = with(
        chain,
        state.pool_base_token_account,
        TOKEN_2022_PROGRAM,
        base_vault,
        1,
    );
    let chain = with(
        chain,
        state.pool_quote_token_account,
        quote_program,
        quote_vault,
        1,
    );
    (chain, key, state)
}

fn balance(chain: &Chain, vault: &Address) -> u64 {
    u64::from_le_bytes(chain[vault].data[64..72].try_into().unwrap())
}

/// The closure a feed writes of a pool.
fn closure(chain: &Chain, state: &PoolState) -> Closure {
    Closure {
        base_mint: state.base_mint.to_string(),
        quote_mint: state.quote_mint.to_string(),
        pool_base_vault: state.pool_base_token_account.to_string(),
        pool_quote_vault: state.pool_quote_token_account.to_string(),
        coin_creator: state.coin_creator.unwrap_or_default().to_string(),
        base_token_program: chain[&state.base_mint].owner.to_string(),
        quote_token_program: chain[&state.quote_mint].owner.to_string(),
        is_cashback: state.is_cashback_coin.unwrap_or(false),
        is_mayhem_mode: state.is_mayhem_mode,
        base_decimals: 6,
        quote_decimals: 9,
        missing: Vec::new(),
    }
}

/// The state a feed writes of a pool after a swap: the base vault, the
/// quote vault less the coin creator's fees it holds, and the virtual
/// reserve plus those fees.
fn state(chain: &Chain, state: &PoolState) -> State {
    let creator_fees = state.creator_fees.unwrap_or(0);
    State {
        base_reserve: Atoms(balance(chain, &state.pool_base_token_account)),
        quote_reserve: Atoms(balance(chain, &state.pool_quote_token_account) - creator_fees),
        virtual_quote_reserves: Some(SignedAtoms(
            state.virtual_quote_reserves.unwrap_or(0) + i128::from(creator_fees),
        )),
    }
}

/// The chain without the pool's account and its vaults: what a reader of
/// its frames holds.
fn without_the_pool(chain: &Chain, key: Address, state: &PoolState) -> Chain {
    let mut held = chain.clone();
    for gone in [
        key,
        state.pool_base_token_account,
        state.pool_quote_token_account,
    ] {
        held.remove(&gone);
    }
    held
}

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

// --- what travels -----------------------------------------------------------------

#[test]
fn a_pools_frames_read_as_its_parts_and_are_written_back_byte_for_byte() {
    let text = feed_swaps().remove(0).frame;
    let frame: PoolFrame<PumpSwapFrame> = serde_json::from_str(&text).unwrap();
    assert_eq!(frame.kind, Kind::Swap);
    assert_eq!(frame.venue, MODULE.info().name);
    assert_eq!(serde_json::to_string(&frame).unwrap(), text);
    let fees = frame.fees.clone().unwrap();
    assert!(fees.market_cap.is_some());
    // A state without its virtual reserve is written without it, and
    // opens no pool.
    let (chain, key, account) = recorded(true);
    let mut bare = state(&chain, &account);
    bare.virtual_quote_reserves = None;
    let text = serde_json::to_string(&bare).unwrap();
    assert!(!text.contains("virtual"), "{text}");
    assert_eq!(
        PumpSwapPool::from_frame(
            key,
            &closure(&chain, &account),
            &bare,
            CreatorRate::Known(0),
            &without_the_pool(&chain, key, &account),
        )
        .err(),
        Some(Refusal::Degenerate(
            "the state does not state the pool's virtual quote reserve"
        ))
    );
    // A frame of another venue is not this pool's.
    let foreign = feed_swaps()
        .remove(0)
        .frame
        .replace("\"PumpSwap\"", "\"AnotherVenue\"");
    assert!(serde_json::from_str::<PoolFrame<PumpSwapFrame>>(&foreign).is_err());
}

/// The hash moves with every field, a closure without its mayhem flag has
/// none, and a `config` frame changes the coin creator and nothing else.
#[test]
fn the_closure_hashes_whole_and_changes_only_its_coin_creator() {
    let (chain, key, account) = recorded(false);
    let whole = closure(&chain, &account);
    let pool = key.to_string();
    let hash = whole.hash(&pool).unwrap();
    let other = Closure {
        is_cashback: !whole.is_cashback,
        ..whole.clone()
    };
    assert_ne!(other.hash(&pool).unwrap(), hash);
    let lacking = Closure {
        is_mayhem_mode: None,
        missing: vec!["isMayhemMode".to_string()],
        ..whole.clone()
    };
    assert_eq!(
        lacking.hash(&pool),
        Err(dad_frame::ClosureError::Incomplete)
    );
    let set = BTreeMap::from([("coinCreator".to_string(), pool.clone())]);
    let changed = whole.with_set(&set).unwrap();
    assert_eq!(changed.coin_creator, pool);
    assert_ne!(changed.hash(&pool).unwrap(), hash);
    let set = BTreeMap::from([("baseMint".to_string(), pool.clone())]);
    assert_eq!(whole.with_set(&set), None);
}

// --- a pool opened from its frames ------------------------------------------------

/// **The pool opened from its frames quotes as the pool opened from its
/// accounts**, on both recorded pools, at every size from an atom to past
/// what the pool holds, each way and each mode, the vaults and the pool's
/// account not held; and builds the same leg where the caller holds the
/// pool's account, which it reads for its length. But for what its frames
/// do not say: the protocol's fees the quote vault holds, which no sale is
/// paid out of. A sale that would take them is refused by the program and
/// quoted here; every other answer is the same.
#[test]
fn a_pool_from_its_frames_is_the_pool_from_its_accounts() {
    let mut compared = 0;
    let mut paid_from_the_fees = 0;
    for sol in [true, false] {
        let (chain, key, account) = recorded(sol);
        let held = without_the_pool(&chain, key, &account);
        let rate = CreatorRate::Known(account.creator_fee_bps.unwrap_or(0));
        let framed = PumpSwapPool::from_frame(
            key,
            &closure(&chain, &account),
            &state(&chain, &account),
            rate,
            &held,
        )
        .unwrap();
        let opened = PumpSwapPool::at(key, &chain).unwrap();
        assert_eq!(framed.pair(), opened.pair());
        let protocol_fees = account.protocol_fees.unwrap_or(0);
        for input in [account.base_mint, account.quote_mint] {
            for mode in [Mode::ExactIn, Mode::ExactOut] {
                for amount in (0..64)
                    .map(|bits| 1u64 << bits)
                    .chain([u64::MAX, 3, 999_999])
                {
                    let from_frames = ask(&framed, &held, &CLOCK, input, amount, mode);
                    let from_accounts = ask(&opened, &chain, &CLOCK, input, amount, mode);
                    compared += 1;
                    if from_frames == from_accounts {
                        continue;
                    }
                    // Only a sale the vault pays out of the protocol's fees.
                    assert!(protocol_fees > 0, "{key} {input} {amount} {mode:?}");
                    assert_eq!(input, account.base_mint);
                    assert_eq!(from_accounts, Err(Refusal::NoDepth));
                    assert!(from_frames.is_ok(), "{from_frames:?}");
                    paid_from_the_fees += 1;
                }
            }
            let trader = Address::new_from_array([50; 32]);
            let req = LegReq {
                trader,
                recipient: trader,
                payer: trader,
                input,
                output: framed.pair().other(&input).unwrap().mint,
                amount_in: 1_000_000,
                amount_out: 1,
                slippage_bps: 100,
                mode: Mode::ExactIn,
                walk_steps: None,
                walk: Walk::WIDEST,
            };
            // Without the pool's account, the leg names it.
            assert_eq!(
                framed.leg(&req, &held, &CLOCK).err(),
                Some(Decline::NotHeld(key))
            );
            let mut with_the_pool = held.clone();
            with_the_pool.insert(key, chain[&key].clone());
            let leg = framed.leg(&req, &with_the_pool, &CLOCK).unwrap();
            let same = opened.leg(&req, &chain, &CLOCK).unwrap();
            assert_eq!(leg.swap, same.swap);
            assert_eq!(leg.compute_units, same.compute_units);
            assert_eq!(leg.payer_rent, same.payer_rent);
        }
        // It reads neither vault, and the pool's account for a leg.
        let reads = framed.reads(&account.quote_mint, Walk::WIDEST, &held);
        assert!(reads.contains(&key));
        assert!(!reads.contains(&account.pool_base_token_account));
        assert!(!reads.contains(&account.pool_quote_token_account));
    }
    assert!(compared > 500, "{compared}");
    assert!(paid_from_the_fees < 10, "{paid_from_the_fees}");
}

/// The next swap's frame moves the pool, and nothing else of it; a
/// deposit's, which does not state the virtual reserve, does not.
#[test]
fn the_next_frame_moves_the_pool() {
    let (chain, key, account) = recorded(true);
    let held = without_the_pool(&chain, key, &account);
    let rate = CreatorRate::Known(0);
    let first = state(&chain, &account);
    let pool =
        PumpSwapPool::from_frame(key, &closure(&chain, &account), &first, rate, &held).unwrap();
    let mut next = first.clone();
    next.base_reserve = Atoms(next.base_reserve.0 / 2);
    let moved = pool.with_state(&next, rate).unwrap();
    let again =
        PumpSwapPool::from_frame(key, &closure(&chain, &account), &next, rate, &held).unwrap();
    let quote = |pool: &PumpSwapPool| {
        ask(
            pool,
            &held,
            &CLOCK,
            account.quote_mint,
            1_000_000,
            Mode::ExactIn,
        )
    };
    assert!(quote(&moved).unwrap().amount < quote(&pool).unwrap().amount);
    assert_eq!(quote(&moved), quote(&again));
    next.virtual_quote_reserves = None;
    assert!(pool.with_state(&next, rate).is_err());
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
/// the pool opened from the frame's closure and the state before the swap,
/// with the configs and the mints as they were (the base mint's supply the
/// one its event states): what the trader received for an exact input,
/// what it paid for an exact output, to the atom. The creator rate is the
/// pool's account's, and again what the swap's own frame says it was
/// charged. Each frame reads as this module's parts and is written back
/// byte for byte, and the hash the feed wrote is its closure's. The feed's
/// earlier quoting code answered the same number on each.
#[test]
fn every_swap_of_the_feeds_frames_is_the_programs_number() {
    let swaps = feed_swaps();
    assert!(swaps.len() >= 100, "{}", swaps.len());
    let mut on_the_charged_rate = 0;
    for swap in &swaps {
        let name = &swap.name;
        let frame: PoolFrame<PumpSwapFrame> = serde_json::from_str(&swap.frame).unwrap();
        assert_eq!(serde_json::to_string(&frame).unwrap(), swap.frame, "{name}");
        let mut closure = frame.closure.clone().unwrap();
        assert_eq!(closure.hash(&frame.pool).ok(), frame.closure_hash, "{name}");
        let key: Address = frame.pool.parse().unwrap();
        let account = PoolState::decode(&swap.accounts[&key].data).unwrap();
        // A swap of the second family names no fee recipient to tell a
        // mayhem pool by: its frame leaves the flag out, and the pool's
        // account says it.
        if closure.is_mayhem_mode.is_none() {
            closure.is_mayhem_mode = account.is_mayhem_mode;
            closure.missing.clear();
        }
        let before: State = serde_json::from_value(swap.before.clone()).unwrap();
        let held = without_the_pool(&swap.accounts, key, &account);
        let mut rates = vec![CreatorRate::Known(account.creator_fee_bps.unwrap_or(0))];
        rates.extend(frame.fees.as_ref().and_then(|fees| fees.creator_rate()));
        on_the_charged_rate += rates.len() - 1;
        for rate in rates {
            let pool = PumpSwapPool::from_frame(key, &closure, &before, rate, &held)
                .unwrap_or_else(|r| panic!("{name}: {r}"));
            let quoted = ask(
                &pool,
                &held,
                &swap.clock,
                swap.input,
                swap.amount,
                swap.mode,
            )
            .unwrap_or_else(|r| panic!("{name} {rate:?}: {r}"));
            assert_eq!(quoted.amount, swap.program, "{name} {rate:?}");
        }
        assert_eq!(swap.earlier, Ok(swap.program), "{name}");
    }
    assert!(on_the_charged_rate >= 100, "{on_the_charged_rate}");
}
