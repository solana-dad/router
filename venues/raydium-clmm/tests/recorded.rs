//! **The program's own answers.** Two pools of mainnet, each recorded with
//! what a swap on it reads and with what the venue's program did with a
//! list of swaps on those accounts (`data/README.md`): one with a dynamic
//! fee, limit orders on its ticks and its fee taken from token 1, one with
//! its fee taken from token 0.
//!
//! Every swap the program made is quoted to the atom, or is one this module
//! says it does not price; every swap the program refused is refused.

use std::collections::HashMap;
use std::sync::Arc;

use dad_token::address::TOKEN_PROGRAM;
use dad_venue::{
    Account, Accounts, Address, Candidate, Clock, Held, LegReq, Mode, Pool, Query, Quoted, Refusal,
    Venue, Walk,
};
use dad_venue_raydium_clmm::accounts::{FeeOn, PoolState, TickArray};
use dad_venue_raydium_clmm::program::{self, PROGRAM};
use dad_venue_raydium_clmm::MODULE;

/// A pool as it was recorded.
struct Recorded {
    name: &'static str,
    pool: &'static str,
    config: &'static str,
    extension: &'static str,
    /// The tick array held, by its first tick.
    array: (i32, &'static str),
    /// Asked for at the same slot, and not on chain.
    absent: [&'static str; 2],
    mints: [&'static str; 2],
    clock: Clock,
    pool_bytes: &'static [u8],
    config_bytes: &'static [u8],
    extension_bytes: &'static [u8],
    array_bytes: &'static [u8],
    mint_bytes: [&'static [u8]; 2],
    swaps: &'static str,
}

const DYNAMIC_FEE: Recorded = Recorded {
    name: "dynamic-fee",
    pool: "CZPArpHeaydywtv6kBtHcPCiq5MnKsTjZQ3h92tN94d5",
    config: "6tBc3ABLaYTTWu94DiRD5PWi92HML34UpAQ8pPTYgudw",
    extension: "88zvxmTDkMxaJvavgVMynTsV5RgwiKiTQoXPmPato9HE",
    array: (108_000, "D54cRzCgXm8U53Vz76wmXRFZCz9PkW7cBueh4T52b5kL"),
    absent: [
        "2gaZDhV9XMJNSHQzLL3uHWfSYyuHc5vHwpPMSdhSW2Xb",
        "7uB5ovo6aRV8npd6M3tRYfXCvDjRkG1Vw3pxB9WL3iyr",
    ],
    mints: [
        "So11111111111111111111111111111111111111112",
        "DwwAyG3VnLbbhBX96sSdGqhb475A2KQfM2F3Ncq9b59x",
    ],
    clock: Clock {
        slot: 460_516_600,
        unix_timestamp: 1_792_774_077,
        epoch: 1_066,
    },
    pool_bytes: include_bytes!("data/dynamic-fee/pool.bin"),
    config_bytes: include_bytes!("data/dynamic-fee/amm-config.bin"),
    extension_bytes: include_bytes!("data/dynamic-fee/bitmap-extension.bin"),
    array_bytes: include_bytes!("data/dynamic-fee/tick-array_108000.bin"),
    mint_bytes: [
        include_bytes!("data/dynamic-fee/mint-0.bin"),
        include_bytes!("data/dynamic-fee/mint-1.bin"),
    ],
    swaps: include_str!("data/dynamic-fee/swaps.tsv"),
};

const FEE_ON_TOKEN_0: Recorded = Recorded {
    name: "fee-on-token-0",
    pool: "HPrJgyZmzW11cptK8aJiHy3xTLqJBEwCLFBMxdmYC55j",
    config: "6tBc3ABLaYTTWu94DiRD5PWi92HML34UpAQ8pPTYgudw",
    extension: "HxB7BceqLn6kyWQe6pb8v64pv8m7bvp4mpdRRHcKn5fW",
    array: (28_800, "4n7ZVoFCopSBUiDUN2p8Gyf4x2FM4rahuG716sj645TR"),
    absent: [
        "89wCnYuRvTHkTUtzUb75QSPC856Nf2KcTb7hEcf33Y7V",
        "BfBtfApRLeVdLAtzwKV6637kNnFWUkcWxn6HzUaYbCJS",
    ],
    mints: [
        "degod39zqQWzpG6h4b7SJLLTCFE6FeZnZD8BwHBFxaN",
        "FtMhfAfh9fNRCz4wsKcrEHsGXNTrFPBRCtmh8KNq3fyJ",
    ],
    clock: Clock {
        slot: 460_516_601,
        unix_timestamp: 1_792_774_077,
        epoch: 1_066,
    },
    pool_bytes: include_bytes!("data/fee-on-token-0/pool.bin"),
    config_bytes: include_bytes!("data/fee-on-token-0/amm-config.bin"),
    extension_bytes: include_bytes!("data/fee-on-token-0/bitmap-extension.bin"),
    array_bytes: include_bytes!("data/fee-on-token-0/tick-array_28800.bin"),
    mint_bytes: [
        include_bytes!("data/fee-on-token-0/mint-0.bin"),
        include_bytes!("data/fee-on-token-0/mint-1.bin"),
    ],
    swaps: include_str!("data/fee-on-token-0/swaps.tsv"),
};

/// What the caller holds: the accounts recorded, and the two addresses the
/// chain did not have.
#[derive(Default)]
struct Chain {
    held: HashMap<Address, Account>,
    absent: Vec<Address>,
}

impl Accounts for Chain {
    fn get(&self, key: &Address) -> Held {
        match self.held.get(key) {
            Some(account) => Held::Present(account.clone()),
            None if self.absent.contains(key) => Held::Absent,
            None => Held::NotHeld,
        }
    }
}

fn key(text: &str) -> Address {
    text.parse().unwrap()
}

impl Recorded {
    fn chain(&self) -> Chain {
        let mut chain = Chain {
            absent: self.absent.map(key).to_vec(),
            ..Chain::default()
        };
        for (at, owner, bytes) in [
            (self.pool, PROGRAM, self.pool_bytes),
            (self.config, PROGRAM, self.config_bytes),
            (self.extension, PROGRAM, self.extension_bytes),
            (self.array.1, PROGRAM, self.array_bytes),
            (self.mints[0], TOKEN_PROGRAM, self.mint_bytes[0]),
            (self.mints[1], TOKEN_PROGRAM, self.mint_bytes[1]),
        ] {
            chain.held.insert(
                key(at),
                Account {
                    owner,
                    lamports: 1,
                    data: Arc::from(bytes),
                },
            );
        }
        chain
    }

    fn open(&self, chain: &Chain) -> Arc<dyn Pool> {
        MODULE
            .open(&Candidate::account(key(self.pool)), chain)
            .unwrap_or_else(|r| panic!("{}: {r}", self.name))
    }

    fn swaps(&self) -> Vec<Swap> {
        self.swaps
            .lines()
            .filter(|line| !line.starts_with('#'))
            .map(|line| {
                let cells: Vec<&str> = line.split('\t').collect();
                let number = |cell: &str| cell.parse::<u64>().unwrap();
                Swap {
                    input: key(self.mints[cells[0].parse::<usize>().unwrap()]),
                    mode: match cells[1] {
                        "in" => Mode::ExactIn,
                        "out" => Mode::ExactOut,
                        other => panic!("{other}"),
                    },
                    amount: number(cells[2]),
                    program: match cells[3] {
                        "fails" => Did::Failed,
                        taken => Did::Moved {
                            taken: number(taken),
                            paid: number(cells[4]),
                            units: number(cells[5]),
                        },
                    },
                }
            })
            .collect()
    }
}

/// One swap of the list, and what the program did with it.
struct Swap {
    input: Address,
    mode: Mode,
    amount: u64,
    program: Did,
}

enum Did {
    /// The swap landed: what it took, what it paid, the compute it burnt.
    Moved {
        taken: u64,
        paid: u64,
        units: u64,
    },
    Failed,
}

#[derive(Debug, Default, PartialEq, Eq)]
struct Tally {
    /// Quoted to the atom of what the program moved.
    exact: u32,
    /// Of those, exact-out swaps and swaps of more than one turn.
    exact_out: u32,
    walked: u32,
    /// A swap this module does not price: an exact-out with the fee taken
    /// from the output.
    not_priced: u32,
    /// The program refused, and so does the module; of those, the ones
    /// refused with the name of the array the walk would read next.
    refused: u32,
    named_the_array: u32,
    /// Legs declared under what the program burnt, and the furthest one in
    /// thousandths of what it declared.
    short_of_compute: u32,
    furthest_over: u64,
    /// The least a leg declared over what the program burnt, of those
    /// declared at no less.
    least_room: Option<u64>,
}

fn hold(pool: &Recorded) -> Tally {
    let chain = pool.chain();
    let opened = pool.open(&chain);
    let mut tally = Tally::default();
    for swap in pool.swaps() {
        let what = format!(
            "{} {:?} {} of {}",
            pool.name, swap.mode, swap.amount, swap.input
        );
        let quoted = opened.quote(&Query {
            accounts: &chain,
            clock: &pool.clock,
            input: swap.input,
            amount: swap.amount,
            mode: swap.mode,
            walk: Walk::WIDEST,
        });
        match (&swap.program, quoted) {
            (Did::Moved { taken, paid, units }, Ok(quoted)) => {
                let want = match swap.mode {
                    Mode::ExactIn => *paid,
                    Mode::ExactOut => *taken,
                };
                assert_eq!(quoted.amount, want, "{what}");
                tally.exact += 1;
                tally.exact_out += u32::from(swap.mode == Mode::ExactOut);
                tally.walked += u32::from(quoted.walk_steps > Some(1));
                // The leg of that quote, declared from the turns it walked.
                let trader = Address::new_from_array([7; 32]);
                let leg = opened
                    .leg(
                        &LegReq {
                            trader,
                            recipient: trader,
                            payer: trader,
                            input: swap.input,
                            output: opened.pair().other(&swap.input).unwrap().mint,
                            amount_in: *taken,
                            amount_out: *paid,
                            slippage_bps: 0,
                            mode: swap.mode,
                            walk_steps: quoted.walk_steps,
                            walk: Walk::WIDEST,
                        },
                        &chain,
                        &pool.clock,
                    )
                    .unwrap_or_else(|d| panic!("{what}: {d}"));
                let declared = u64::from(leg.compute_units);
                if *units > declared {
                    tally.short_of_compute += 1;
                    tally.furthest_over = tally
                        .furthest_over
                        .max((*units - declared) * 1_000 / declared);
                } else {
                    let room = declared - *units;
                    tally.least_room = Some(tally.least_room.map_or(room, |least| least.min(room)));
                }
            }
            // Not priced, whatever the program did with it.
            (_, Err(Refusal::Unsupported(_))) => {
                assert!(
                    swap.mode == Mode::ExactOut && !opened.quotes_exact_out(&swap.input),
                    "{what}"
                );
                tally.not_priced += 1;
            }
            (Did::Moved { taken, paid, .. }, Err(refusal)) => {
                panic!("{what}: {refusal} where the program took {taken} and paid {paid}")
            }
            (Did::Failed, Ok(quoted)) => {
                panic!("{what}: {quoted:?} where the program failed")
            }
            (Did::Failed, Err(refusal)) => {
                match refusal {
                    Refusal::NoDepth => {}
                    // The array the walk would need next, by its name: one
                    // the chain does not have, or one the pool was
                    // recorded without.
                    Refusal::Absent(_) | Refusal::NotHeld(_) => tally.named_the_array += 1,
                    other => panic!("{what}: {other}"),
                }
                tally.refused += 1;
            }
        }
    }
    tally
}

/// The two pools are what the lists are for: a dynamic fee, limit orders
/// on ticks and the fee from token 1 on the first; the fee from token 0 on
/// the second. The addresses recorded are the ones the module derives.
#[test]
fn the_recorded_pools_are_the_kinds_they_are_for() {
    for (pool, fee_on, dynamic, ticks_with_orders) in [
        (&DYNAMIC_FEE, FeeOn::Token1, true, 6),
        (&FEE_ON_TOKEN_0, FeeOn::Token0, false, 0),
    ] {
        let state = PoolState::decode(pool.pool_bytes).unwrap();
        assert_eq!(state.fee_on, Some(fee_on), "{}", pool.name);
        assert_eq!(state.dynamic_fee.is_some(), dynamic, "{}", pool.name);
        assert_eq!(state.tick_spacing, 120);
        assert_eq!(state.amm_config, key(pool.config));
        assert_eq!(
            [state.token_mint_0, state.token_mint_1],
            pool.mints.map(key)
        );
        let pool_key = key(pool.pool);
        assert_eq!(
            program::bitmap_extension(&pool_key),
            Some(key(pool.extension))
        );
        assert_eq!(
            program::tick_array(&pool_key, pool.array.0),
            Some(key(pool.array.1))
        );
        let array = TickArray::decode(pool.array_bytes).unwrap();
        assert_eq!((array.pool, array.start_tick), (pool_key, pool.array.0));
        let orders = (0..60)
            .filter(|i| array.tick(*i).unwrap().unfilled_orders != Some(0))
            .count();
        assert_eq!(orders, ticks_with_orders, "{}", pool.name);
        // The two arrays the chain did not have are the next one each way.
        let span = state.array_span();
        let mut next = [pool.array.0 - span, pool.array.0 + span]
            .map(|start| program::tick_array(&pool_key, start).unwrap());
        next.sort();
        let mut absent = pool.absent.map(key);
        absent.sort();
        assert_eq!(next, absent, "{}", pool.name);
    }
}

/// **Every swap the program made is quoted to the atom**, in both modes
/// and on walks of many turns; the ones it refused are refused. The one
/// kind this module does not price, an exact-out where the fee comes from
/// the output, is said so and counted.
#[test]
fn every_recorded_swap_is_the_programs_number_or_is_refused_with_it() {
    let dynamic = hold(&DYNAMIC_FEE);
    let token_0 = hold(&FEE_ON_TOKEN_0);
    assert_eq!(
        (dynamic.exact, dynamic.exact_out, dynamic.walked),
        (36, 9, 6),
        "{dynamic:?}"
    );
    assert_eq!(
        (dynamic.not_priced, dynamic.refused, dynamic.named_the_array),
        (26, 15, 0),
        "{dynamic:?}"
    );
    assert_eq!(
        (token_0.exact, token_0.exact_out, token_0.walked),
        (20, 0, 0),
        "{token_0:?}"
    );
    assert_eq!(
        (token_0.not_priced, token_0.refused, token_0.named_the_array),
        (23, 11, 6),
        "{token_0:?}"
    );
}

/// The groups a dynamic fee counts are of the pool's own tick spacing: a
/// fee config that says another one changes no quote.
#[test]
fn the_walk_counts_groups_of_the_pools_own_spacing() {
    let mut config = DYNAMIC_FEE.config_bytes.to_vec();
    assert_eq!(config[51..53], 120u16.to_le_bytes());
    config[51..53].copy_from_slice(&60u16.to_le_bytes());
    let other = Recorded {
        config_bytes: config.leak(),
        ..DYNAMIC_FEE
    };
    assert_eq!(hold(&other), hold(&DYNAMIC_FEE));
}

/// **A leg is declared at no less than the program burnt, on its own
/// answers.** On the pool with a dynamic fee the walks of eleven turns
/// burn the most past the fixed part, 12,227 units a turn more than a
/// walk of one: a leg there declares 12,300 a turn, and its swaps come
/// 18,904 units under their legs at the closest, the limit orders on
/// the recorded array's ticks counted. On the other pool the closest is
/// 13,940 under. The units are the program's answers, which
/// count its swap and one instruction of the compute budget.
#[test]
fn the_declared_compute_holds_the_programs_own_answers() {
    let dynamic = hold(&DYNAMIC_FEE);
    assert_eq!(
        (
            dynamic.short_of_compute,
            dynamic.furthest_over,
            dynamic.least_room
        ),
        (0, 0, Some(18_904))
    );
    let token_0 = hold(&FEE_ON_TOKEN_0);
    assert_eq!(
        (
            token_0.short_of_compute,
            token_0.furthest_over,
            token_0.least_room
        ),
        (0, 0, Some(13_940))
    );
}

/// Every swap of the list, as a quote on `pool`.
fn quotes(pool: &Recorded, chain: &Chain, opened: &dyn Pool) -> Vec<Result<Quoted, Refusal>> {
    pool.swaps()
        .iter()
        .map(|swap| {
            opened.quote(&Query {
                accounts: chain,
                clock: &pool.clock,
                input: swap.input,
                amount: swap.amount,
                mode: swap.mode,
                walk: Walk::WIDEST,
            })
        })
        .collect()
}

/// What a pool answers besides its quotes: who it is, what a swap each way
/// reads, and the leg of a swap each way.
fn answers(pool: &Recorded, chain: &Chain, opened: &dyn Pool) -> String {
    let trader = key("7oPa2PHQdZmjSPqvpZN7MQxnC7Dcf3uL4oLqknGLk2S3");
    let pair = opened.pair();
    let each: Vec<String> = [pair.base.mint, pair.quote.mint]
        .into_iter()
        .map(|input| {
            let leg = opened.leg(
                &LegReq {
                    trader,
                    recipient: trader,
                    payer: trader,
                    input,
                    output: pair.other(&input).unwrap().mint,
                    amount_in: 1_000_000,
                    amount_out: 1,
                    slippage_bps: 50,
                    mode: Mode::ExactIn,
                    walk_steps: Some(1),
                    walk: Walk::WIDEST,
                },
                chain,
                &pool.clock,
            );
            format!(
                "{:?} {:?} {leg:?}",
                opened.quotes_exact_out(&input),
                opened.reads(&input, Walk::WIDEST, chain)
            )
        })
        .collect();
    format!("{} {pair:?} {each:?}", opened.key())
}

/// **A pool opened again answers as one opened from nothing**, on the same
/// accounts: the same quotes for every swap of the list, the same reads,
/// the same legs. And it is the account as it is now that is read: with
/// its swaps disabled, with another owner, not held, or with a mint not
/// held, both answer the same pool or the same refusal.
#[test]
fn a_pool_opened_again_answers_as_one_opened_from_nothing() {
    for pool in [&DYNAMIC_FEE, &FEE_ON_TOKEN_0] {
        let mut chain = pool.chain();
        let first = pool.open(&chain);
        // Quoted first, so that it has kept what its walks derived.
        let told = quotes(pool, &chain, first.as_ref());
        assert!(told.iter().any(Result::is_ok), "{}", pool.name);
        let again = first.reopen(&chain).expect("the module opens a pool again");
        let again = again.unwrap_or_else(|r| panic!("{}: {r}", pool.name));
        let fresh = pool.open(&chain);
        assert_eq!(quotes(pool, &chain, again.as_ref()), told, "{}", pool.name);
        assert_eq!(quotes(pool, &chain, fresh.as_ref()), told, "{}", pool.name);
        assert_eq!(
            answers(pool, &chain, again.as_ref()),
            answers(pool, &chain, fresh.as_ref()),
            "{}",
            pool.name
        );

        // The account written since: swaps disabled.
        let at = key(pool.pool);
        let written = chain.held[&at].clone();
        let mut bytes = written.data.to_vec();
        bytes[389] |= PoolState::SWAP_DISABLED;
        chain.held.insert(
            at,
            Account {
                data: Arc::from(bytes),
                ..written.clone()
            },
        );
        let again = first.reopen(&chain).unwrap().unwrap();
        let fresh = pool.open(&chain);
        let refused = quotes(pool, &chain, again.as_ref());
        assert!(
            refused
                .iter()
                .all(|r| matches!(r, Err(Refusal::Inactive(_)))),
            "{}: {refused:?}",
            pool.name
        );
        assert_eq!(
            quotes(pool, &chain, fresh.as_ref()),
            refused,
            "{}",
            pool.name
        );
        // The pool it was opened from still answers its own state.
        assert_eq!(quotes(pool, &chain, first.as_ref()), told, "{}", pool.name);

        // A refusal for a refusal.
        let candidate = Candidate::account(at);
        let both = |chain: &Chain| {
            let again = first.reopen(chain).unwrap().err();
            let fresh = MODULE.open(&candidate, chain).err();
            assert_eq!(again, fresh, "{}", pool.name);
            again
        };
        chain.held.insert(
            at,
            Account {
                owner: TOKEN_PROGRAM,
                ..written.clone()
            },
        );
        assert!(matches!(both(&chain), Some(Refusal::Degenerate(_))));
        chain.held.remove(&at);
        assert_eq!(both(&chain), Some(Refusal::NotHeld(at)));
        chain.held.insert(at, written);
        assert_eq!(both(&chain), None);
        for mint in pool.mints.map(key) {
            let held = chain.held.remove(&mint).unwrap();
            assert_eq!(both(&chain), Some(Refusal::NotHeld(mint)));
            chain.held.insert(mint, held);
        }
    }
}

/// **A pool derives an address once.** Opening one derives its bitmap
/// extension's. The first walk that comes to an array derives that
/// array's; after it, no quote, no list of reads and no pool opened again
/// from this one at the same price derives anything. A pool opened from
/// nothing starts over.
#[test]
fn a_pool_derives_an_address_once() {
    use dad_token::pda::count::derived;
    for pool in [&DYNAMIC_FEE, &FEE_ON_TOKEN_0] {
        let chain = pool.chain();
        let mut before = derived();
        let mut since = || {
            let now = derived();
            let delta = now - before;
            before = now;
            delta
        };
        let first = pool.open(&chain);
        assert_eq!(since(), 1, "{}: the bitmap extension", pool.name);
        let told = quotes(pool, &chain, first.as_ref());
        let walked = since();
        assert!((1..=8).contains(&walked), "{}: {walked}", pool.name);
        // Every swap again, and the reads each way: all kept.
        assert_eq!(quotes(pool, &chain, first.as_ref()), told);
        let pair = first.pair();
        for input in [pair.base.mint, pair.quote.mint] {
            first.reads(&input, Walk(3), &chain);
        }
        assert_eq!(since(), 0, "{}: quoted and read again", pool.name);
        // Opened again, twice over: nothing is derived, and the quotes
        // derive nothing.
        let again = first.reopen(&chain).unwrap().unwrap();
        let again = again.reopen(&chain).unwrap().unwrap();
        assert_eq!(since(), 0, "{}: opened again", pool.name);
        assert_eq!(quotes(pool, &chain, again.as_ref()), told);
        assert_eq!(since(), 0, "{}: quoted after opening again", pool.name);
        // From nothing, it is derived again.
        let fresh = pool.open(&chain);
        assert_eq!(since(), 1, "{}: opened from nothing", pool.name);
        assert_eq!(quotes(pool, &chain, fresh.as_ref()), told);
        assert_eq!(since(), walked, "{}: a new pool's walks", pool.name);
    }
}
