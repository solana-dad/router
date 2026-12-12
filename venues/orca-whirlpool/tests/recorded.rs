//! **The program's own answers.** Five pools of mainnet, each recorded
//! with what a swap on it reads and with what the venue's program did with
//! a list of swaps on those accounts (`data/README.md`): a stable pair one
//! tick apart on arrays of fixed length, a pool with an adaptive fee under
//! zero on the tick scale, one over zero whose second mint withholds on
//! every transfer, a pool that spans the whole scale, and one whose price
//! is in an array the chain does not have.
//!
//! Every swap the program made is quoted to the atom, with the fee the
//! program's event stated, and declared at no less than it burnt; every
//! swap the program refused is refused.

use std::collections::HashMap;
use std::sync::Arc;

use dad_token::address::{TOKEN_2022_PROGRAM, TOKEN_PROGRAM};
use dad_venue::{
    Account, Accounts, Address, Candidate, Clock, Held, LegReq, Mode, Pool, Query, Refusal, Venue,
    Walk,
};
use dad_venue_orca_whirlpool::accounts::{Oracle, PoolState, TickArray};
use dad_venue_orca_whirlpool::program::{self, PROGRAM};
use dad_venue_orca_whirlpool::MODULE;

/// A pool as it was recorded.
struct Recorded {
    name: &'static str,
    pool: &'static str,
    pool_bytes: &'static [u8],
    /// The oracle's address, and its bytes where the chain had one.
    oracle: (&'static str, Option<&'static [u8]>),
    /// The tick arrays asked for at the slot, by their first tick: where
    /// the chain holds them, and their bytes where it had one.
    arrays: &'static [(i32, &'static str, Option<&'static [u8]>)],
    /// The two mints, in the pool's order, each with its token program
    /// and its bytes.
    mints: [(&'static str, Address, &'static [u8]); 2],
    clock: Clock,
    swaps: &'static str,
}

const STABLE: Recorded = Recorded {
    name: "stable",
    pool: "4fuUiYxTQ6QCrdSq9ouBYcTM7bqSwYTSyLueGZLTy4T4",
    pool_bytes: include_bytes!("data/stable/pool.bin"),
    oracle: ("3NxDBWt55DZnEwwQ2bhQ3xWG8Jd18TdUXAG4Zdr7jDai", None),
    arrays: &[
        (
            -176,
            "2B48L1ACPvVb67UKeSMkUGdzrnhvNMm6pFt2nspGKxs4",
            Some(include_bytes!("data/stable/tick-array_-176.bin")),
        ),
        (
            -88,
            "8kZSTVuV7C4GD9ZVR4wDtRSXv1SvsSQPfqUbthueRNGV",
            Some(include_bytes!("data/stable/tick-array_-88.bin")),
        ),
        (
            0,
            "FqFkv2xNNCUyx1RYV61pGZ9AMzGfgcD8uXC9zCF5JKnR",
            Some(include_bytes!("data/stable/tick-array_0.bin")),
        ),
        (
            88,
            "A7sdy3NoAZp49cQNpreMGARAb9QJjYrrSyDALhThgk3D",
            Some(include_bytes!("data/stable/tick-array_88.bin")),
        ),
        (
            176,
            "9opqNK3dWUijw8VNLtvne4juCTq1qADaph29tZqkoZHa",
            Some(include_bytes!("data/stable/tick-array_176.bin")),
        ),
    ],
    mints: [
        (
            "EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v",
            TOKEN_PROGRAM,
            include_bytes!("data/stable/mint-a.bin"),
        ),
        (
            "Es9vMFrzaCERmJfrF4H2FYD4KCoNkY11McCe8BenwNYB",
            TOKEN_PROGRAM,
            include_bytes!("data/stable/mint-b.bin"),
        ),
    ],
    clock: Clock {
        slot: 470_554_215,
        unix_timestamp: 1_794_922_886,
        epoch: 1_089,
    },
    swaps: include_str!("data/stable/swaps.tsv"),
};

const ADAPTIVE: Recorded = Recorded {
    name: "adaptive",
    pool: "2jZ6KxhLVMVVhTXBGTBJkq7bSbYGwsZBvnXDmnh7FtfS",
    pool_bytes: include_bytes!("data/adaptive/pool.bin"),
    oracle: (
        "E9HtN3WVKzAx9FtSuWBXsEWK8hWMwf8tq9a4pQiDEirx",
        Some(include_bytes!("data/adaptive/oracle.bin")),
    ),
    arrays: &[
        (
            -50_688,
            "62cHWrCJpbPqu6sEtN52ET6cytGRGYH2Drdu95kQM5zG",
            Some(include_bytes!("data/adaptive/tick-array_-50688.bin")),
        ),
        (
            -42_240,
            "HEJz3y5K8QSHizPEAPgtHwAkSbwintmds2agRB77EzE6",
            Some(include_bytes!("data/adaptive/tick-array_-42240.bin")),
        ),
        (
            -33_792,
            "8axTGZ6sR1CCKGKUqubQRKaT1cQ7NtQEeJ747BG7Yxtt",
            Some(include_bytes!("data/adaptive/tick-array_-33792.bin")),
        ),
        (
            -25_344,
            "HJe9pKwakDcxHWfJ3wkrQ6LhC1iC9aZvk2Tn9c7poGha",
            Some(include_bytes!("data/adaptive/tick-array_-25344.bin")),
        ),
        (
            -16_896,
            "AyqmNTtpyfa8FuVxq6stYhVERutnkeoD3JK1TALGL3th",
            Some(include_bytes!("data/adaptive/tick-array_-16896.bin")),
        ),
    ],
    mints: [
        (
            "So11111111111111111111111111111111111111112",
            TOKEN_PROGRAM,
            include_bytes!("data/adaptive/mint-a.bin"),
        ),
        (
            "EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v",
            TOKEN_PROGRAM,
            include_bytes!("data/adaptive/mint-b.bin"),
        ),
    ],
    clock: Clock {
        slot: 470_554_530,
        unix_timestamp: 1_794_922_955,
        epoch: 1_089,
    },
    swaps: include_str!("data/adaptive/swaps.tsv"),
};

const TRANSFER_FEE: Recorded = Recorded {
    name: "transfer-fee",
    pool: "GVJ3uPdWMQto2NeC3KPcxGGZAUDGgxTWYQ519b7YKAyy",
    pool_bytes: include_bytes!("data/transfer-fee/pool.bin"),
    oracle: (
        "HpCwgBuFzRGt26nSVAAC2zVPDFNYcinbycBiBkj2dz91",
        Some(include_bytes!("data/transfer-fee/oracle.bin")),
    ),
    arrays: &[
        (
            22_528,
            "CmEFstNnV9Kgox6eMWasHCKFgZ2oVJRZfh75HqRoH9fW",
            Some(include_bytes!("data/transfer-fee/tick-array_22528.bin")),
        ),
        (
            45_056,
            "9SwruqaZw1JBZr3JHj1t16u4HFmPmpocvSFyAszcQeb1",
            Some(include_bytes!("data/transfer-fee/tick-array_45056.bin")),
        ),
        (
            67_584,
            "Aa1oWwsdPoBEGugcWhKLA55awxBgHyQaBSXZQ6Y88u5J",
            Some(include_bytes!("data/transfer-fee/tick-array_67584.bin")),
        ),
        (
            90_112,
            "2YmjBQ4hKANcF2ftQa6YeWVZFqy2mrJP4z42HkRRGnXQ",
            Some(include_bytes!("data/transfer-fee/tick-array_90112.bin")),
        ),
        (
            112_640,
            "sXGTdhtjW85F3v7TsJX9fnhy57c4GxhryuEGZzqRxng",
            Some(include_bytes!("data/transfer-fee/tick-array_112640.bin")),
        ),
    ],
    mints: [
        (
            "So11111111111111111111111111111111111111112",
            TOKEN_PROGRAM,
            include_bytes!("data/transfer-fee/mint-a.bin"),
        ),
        (
            "HcRLc9VDgjLeK154xDawfb1dmVJ98DoSqcwTHGqiDeJR",
            TOKEN_2022_PROGRAM,
            include_bytes!("data/transfer-fee/mint-b.bin"),
        ),
    ],
    clock: Clock {
        slot: 470_555_076,
        unix_timestamp: 1_794_923_070,
        epoch: 1_089,
    },
    swaps: include_str!("data/transfer-fee/swaps.tsv"),
};

const SPLASH: Recorded = Recorded {
    name: "splash",
    pool: "BSddxwYW73as8852ZTHRH13pbZEmZ96NBjayc5mSVtkZ",
    pool_bytes: include_bytes!("data/splash/pool.bin"),
    oracle: ("A4GJjZTtFc2TnwpAuEYDqcmnUSqruEkrEexocQ1b8hVp", None),
    arrays: &[
        (
            -2_894_848,
            "HguvUisdT1aHjFoJQYAuqtD3d93uL1QvvMAajDFK3dZi",
            Some(include_bytes!("data/splash/tick-array_-2894848.bin")),
        ),
        (
            0,
            "93u8nsxaTeMfzCN36q6HeyaubUKFMrmL2wPKeYvUHZQU",
            Some(include_bytes!("data/splash/tick-array_0.bin")),
        ),
    ],
    mints: [
        (
            "So11111111111111111111111111111111111111112",
            TOKEN_PROGRAM,
            include_bytes!("data/splash/mint-a.bin"),
        ),
        (
            "EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v",
            TOKEN_PROGRAM,
            include_bytes!("data/splash/mint-b.bin"),
        ),
    ],
    clock: Clock {
        slot: 470_554_380,
        unix_timestamp: 1_794_922_921,
        epoch: 1_089,
    },
    swaps: include_str!("data/splash/swaps.tsv"),
};

const ABSENT_ARRAYS: Recorded = Recorded {
    name: "absent-arrays",
    pool: "CS4Dqxz4T8sSv32SJ8rb9TH6BDLumjgYbdSRJVJtEzYy",
    pool_bytes: include_bytes!("data/absent-arrays/pool.bin"),
    oracle: ("HEj7acDvanFJRNqm2ub1zD7CezVptN2iPNaQFKmbMq8F", None),
    arrays: &[
        (47_872, "tZoUb7ZV1bQo34xeiTxDb5L7X8n9VNuqV5nLMqKoYU9", None),
        (48_576, "EW6FQC4vssrGoYqzWbdNL885UVDfaysDy1fpmV1MAXds", None),
        (49_280, "7Mk1GJmCqEPD1jGBboBoP6CUYjdzorhFdGLmdh9uTEvz", None),
        (
            49_984,
            "ExCpmD7GtMXS99SXFBEBTQZkjctiR7kd2ysphV9bcork",
            Some(include_bytes!("data/absent-arrays/tick-array_49984.bin")),
        ),
        (
            50_688,
            "FGtMcGwUxtVVR3QuekuBUCvBy9k2jQXevFnct7ppheLf",
            Some(include_bytes!("data/absent-arrays/tick-array_50688.bin")),
        ),
    ],
    mints: [
        (
            "So11111111111111111111111111111111111111112",
            TOKEN_PROGRAM,
            include_bytes!("data/absent-arrays/mint-a.bin"),
        ),
        (
            "8ZZanFyAvTnHu7tarkmpSQ7koAjf5XWfhKs49FjZCSNm",
            TOKEN_PROGRAM,
            include_bytes!("data/absent-arrays/mint-b.bin"),
        ),
    ],
    clock: Clock {
        slot: 470_555_455,
        unix_timestamp: 1_794_923_151,
        epoch: 1_089,
    },
    swaps: include_str!("data/absent-arrays/swaps.tsv"),
};

const POOLS: [&Recorded; 5] = [&STABLE, &ADAPTIVE, &TRANSFER_FEE, &SPLASH, &ABSENT_ARRAYS];

/// What the caller holds: the accounts recorded, and the addresses the
/// chain did not have at the slot.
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
        let mut chain = Chain::default();
        let mut hold = |at: &str, owner: Address, bytes: &[u8]| {
            chain.held.insert(
                key(at),
                Account {
                    owner,
                    lamports: 1,
                    data: Arc::from(bytes),
                },
            );
        };
        hold(self.pool, PROGRAM, self.pool_bytes);
        for (mint, owner, bytes) in self.mints {
            hold(mint, owner, bytes);
        }
        if let (at, Some(bytes)) = self.oracle {
            hold(at, PROGRAM, bytes);
        }
        for (_, at, bytes) in self.arrays {
            if let Some(bytes) = bytes {
                hold(at, PROGRAM, bytes);
            }
        }
        if self.oracle.1.is_none() {
            chain.absent.push(key(self.oracle.0));
        }
        for (_, at, bytes) in self.arrays {
            if bytes.is_none() {
                chain.absent.push(key(at));
            }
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
                    input: key(match cells[0] {
                        "a" => self.mints[0].0,
                        "b" => self.mints[1].0,
                        other => panic!("{other}"),
                    }),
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
                            fee: number(cells[5]),
                            turns: number(cells[6]),
                            units: number(cells[7]),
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
    /// The swap landed: what it took, what it paid, the fee its event
    /// stated, the turns the module's quote walked when it was recorded,
    /// and the compute it burnt.
    Moved {
        taken: u64,
        paid: u64,
        fee: u64,
        turns: u64,
        units: u64,
    },
    Failed,
}

#[derive(Debug, Default, PartialEq, Eq)]
struct Tally {
    /// Quoted to the atom of what the program moved, with its fee.
    exact: u32,
    /// Of those: swaps that pin their output, swaps of more than one
    /// turn, and swaps quoted at nothing.
    exact_out: u32,
    walked: u32,
    for_nothing: u32,
    /// The program refused, and so does the module.
    refused: u32,
    /// The furthest a leg declares over what the program burnt, in
    /// thousandths of the burn.
    furthest_over: u64,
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
            (
                Did::Moved {
                    taken,
                    paid,
                    fee,
                    turns,
                    units,
                },
                Ok(quoted),
            ) => {
                let want = match swap.mode {
                    Mode::ExactIn => *paid,
                    Mode::ExactOut => *taken,
                };
                assert_eq!(quoted.amount, want, "{what}");
                assert_eq!(quoted.fee_amount, *fee, "{what}: the fee");
                assert_eq!(quoted.fee_mint, swap.input, "{what}: the fee's mint");
                assert_eq!(quoted.walk_steps, Some(*turns as u16), "{what}: the turns");
                tally.exact += 1;
                tally.exact_out += u32::from(swap.mode == Mode::ExactOut);
                tally.walked += u32::from(*turns > 1);
                tally.for_nothing += u32::from(quoted.amount == 0);
                // The leg of that quote, declared from the turns it walked:
                // no less than the program burnt.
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
                assert!(
                    declared >= *units,
                    "{what}: declared {declared}, and the program burnt {units}"
                );
                tally.furthest_over = tally.furthest_over.max((declared - units) * 1_000 / units);
            }
            (Did::Moved { taken, paid, .. }, Err(refusal)) => {
                panic!("{what}: {refusal} where the program took {taken} and paid {paid}")
            }
            (Did::Failed, Ok(quoted)) => {
                panic!("{what}: {quoted:?} where the program failed")
            }
            (Did::Failed, Err(refusal)) => {
                assert_eq!(refusal, Refusal::NoDepth, "{what}");
                tally.refused += 1;
            }
        }
    }
    tally
}

/// The five pools are what the lists are for, and the addresses recorded
/// are the ones the module derives: the oracle's, and each tick array's
/// by its first tick, under zero and over it.
#[test]
fn the_recorded_pools_are_the_kinds_they_are_for() {
    for (pool, spacing, tier, adaptive, dynamic_arrays, absent_arrays) in [
        (&STABLE, 1, 1, false, 0, 0),
        (&ADAPTIVE, 96, 1_031, true, 3, 0),
        (&TRANSFER_FEE, 256, 1_033, true, 5, 0),
        (&SPLASH, 32_896, 32_896, false, 0, 0),
        (&ABSENT_ARRAYS, 8, 8, false, 2, 3),
    ] {
        let state = PoolState::decode(pool.pool_bytes).unwrap();
        assert_eq!(
            (state.tick_spacing, state.fee_tier_index),
            (spacing, tier),
            "{}",
            pool.name
        );
        assert_eq!(
            [state.token_mint_a, state.token_mint_b],
            [key(pool.mints[0].0), key(pool.mints[1].0)]
        );
        let pool_key = key(pool.pool);
        assert_eq!(
            program::oracle(&pool_key).map(|(at, _)| at),
            Some(key(pool.oracle.0)),
            "{}",
            pool.name
        );
        assert_eq!(pool.oracle.1.is_some(), adaptive, "{}", pool.name);
        if let Some(bytes) = pool.oracle.1 {
            assert_eq!(Oracle::decode(bytes).unwrap().whirlpool, pool_key);
        }
        let (mut dynamic, mut absent) = (0, 0);
        for (start_tick, at, bytes) in pool.arrays {
            assert_eq!(
                program::tick_array(&pool_key, *start_tick).map(|(at, _)| at),
                Some(key(at)),
                "{}: the array of {start_tick}",
                pool.name
            );
            match bytes {
                Some(bytes) => {
                    let array = TickArray::decode(bytes).unwrap();
                    assert_eq!((array.whirlpool, array.start_tick), (pool_key, *start_tick));
                    dynamic += usize::from(array.is_dynamic());
                }
                None => absent += 1,
            }
        }
        assert_eq!(
            (dynamic, absent),
            (dynamic_arrays, absent_arrays),
            "{}",
            pool.name
        );
    }
}

/// **Every swap of the five lists is quoted as the program answered it.**
#[test]
fn every_recorded_swap_is_quoted_as_the_program_answered_it() {
    let tallies: Vec<(&str, Tally)> = POOLS.iter().map(|pool| (pool.name, hold(pool))).collect();
    for (name, tally) in &tallies {
        println!("{name}: {tally:?}");
    }
    let total = tallies.iter().fold((0, 0, 0, 0, 0), |sum, (_, tally)| {
        (
            sum.0 + tally.exact,
            sum.1 + tally.exact_out,
            sum.2 + tally.walked,
            sum.3 + tally.for_nothing,
            sum.4 + tally.refused,
        )
    });
    assert_eq!(
        total,
        (466, 213, 65, 23, 254),
        "exact, pinned, walked, for nothing, refused"
    );
    // What a leg declares is over the burn on every swap, and by this
    // much at the furthest, in thousandths of the burn: a swap of dust
    // on the widest pool, declared at the bits of the costliest tick it
    // could land on.
    let furthest: Vec<u64> = tallies
        .iter()
        .map(|(_, tally)| tally.furthest_over)
        .collect();
    assert_eq!(furthest, [448, 397, 506, 600, 437]);
}
