//! Module checks on recorded accounts and the program's paid amounts.

use std::collections::BTreeMap;
use std::sync::Arc;

use dad_token::address::TOKEN_PROGRAM;
use dad_venue::{
    check, Account, Accounts, Address, Candidate, Clock, Held, Kept, LegReq, Mode, Pool, Query,
    Refusal, Venue, Walk,
};
use dad_venue_token_swap::{SwapPool, MODULE, PROGRAM};

struct Chain(BTreeMap<Address, Account>);

impl Accounts for Chain {
    fn get(&self, key: &Address) -> Held {
        self.0
            .get(key)
            .map_or(Held::NotHeld, |a| Held::Present(a.clone()))
    }
}

type Recorded = (Address, Address, u64, &'static [u8]);

struct Fixture {
    name: &'static str,
    slot: u64,
    epoch: u64,
    unix_timestamp: i64,
    accounts: &'static [Recorded],
}

impl Fixture {
    fn chain(&self) -> Chain {
        Chain(
            self.accounts
                .iter()
                .map(|(key, owner, lamports, data)| {
                    (
                        *key,
                        Account {
                            owner: *owner,
                            lamports: *lamports,
                            data: Arc::from(*data),
                        },
                    )
                })
                .collect(),
        )
    }

    fn pool(&self) -> Address {
        self.accounts[0].0
    }

    fn clock(&self) -> Clock {
        Clock {
            slot: self.slot,
            epoch: self.epoch,
            unix_timestamp: self.unix_timestamp,
        }
    }
}

const FIXTURES: &[Fixture] = &[
    Fixture {
        name: "token-swap-constant-price",
        slot: 483957277,
        epoch: 1120,
        unix_timestamp: 1797803424,
        accounts: &[
            (
                Address::from_str_const("7vPdSoji5erW6GkdJypCiuAktSBRXexJEsUwiaCMJ4Jm"),
                PROGRAM,
                3145920,
                include_bytes!("data/7vPdSoji5erW6GkdJypCiuAktSBRXexJEsUwiaCMJ4Jm.bin"),
            ),
            (
                Address::from_str_const("FHWXnjTXLhEjvex3UiXcZ2fMvDGVoMpUgsZc3F8MokWs"),
                TOKEN_PROGRAM,
                106199953,
                include_bytes!("data/FHWXnjTXLhEjvex3UiXcZ2fMvDGVoMpUgsZc3F8MokWs.bin"),
            ),
            (
                Address::from_str_const("BGDudZCqaN9aKSFfNX6q4F2f97Y5HbL871weY3pvShS4"),
                TOKEN_PROGRAM,
                2039280,
                include_bytes!("data/BGDudZCqaN9aKSFfNX6q4F2f97Y5HbL871weY3pvShS4.bin"),
            ),
            (
                Address::from_str_const("FauikY6xnaFs86GqHchRFr4mPrDdbjDWsNzuN6AhVr5i"),
                TOKEN_PROGRAM,
                1461600,
                include_bytes!("data/FauikY6xnaFs86GqHchRFr4mPrDdbjDWsNzuN6AhVr5i.bin"),
            ),
        ],
    },
    Fixture {
        name: "token-swap-empty",
        slot: 483957164,
        epoch: 1120,
        unix_timestamp: 1797803399,
        accounts: &[
            (
                Address::from_str_const("9zexr3LRzG3W6d2MGarNySR7i4WpMQzcLncXEYaSh2o"),
                PROGRAM,
                3145920,
                include_bytes!("data/9zexr3LRzG3W6d2MGarNySR7i4WpMQzcLncXEYaSh2o.bin"),
            ),
            (
                Address::from_str_const("5NTFC49nESA4dETZYCj2cgrVYwPvvVVxrCxtbNrKvTVi"),
                TOKEN_PROGRAM,
                2039280,
                include_bytes!("data/5NTFC49nESA4dETZYCj2cgrVYwPvvVVxrCxtbNrKvTVi.bin"),
            ),
            (
                Address::from_str_const("fUFuaYpCPp9QdSpHqje5LgUQHAuUnCJuCcvLW1Wfb9i"),
                TOKEN_PROGRAM,
                2039280,
                include_bytes!("data/fUFuaYpCPp9QdSpHqje5LgUQHAuUnCJuCcvLW1Wfb9i.bin"),
            ),
            (
                Address::from_str_const("G3Bx2XuqpxxNetYX8EtR5N5uo481uSX2ezC5QtDraY6t"),
                TOKEN_PROGRAM,
                1461600,
                include_bytes!("data/G3Bx2XuqpxxNetYX8EtR5N5uo481uSX2ezC5QtDraY6t.bin"),
            ),
        ],
    },
    Fixture {
        name: "token-swap-owner-fee-only",
        slot: 483956297,
        epoch: 1120,
        unix_timestamp: 1797803214,
        accounts: &[
            (
                Address::from_str_const("E2VW1AjtT2GrhqkEm9bnH7y7wa99EKqbj3mcby2mgbVZ"),
                PROGRAM,
                3145920,
                include_bytes!("data/E2VW1AjtT2GrhqkEm9bnH7y7wa99EKqbj3mcby2mgbVZ.bin"),
            ),
            (
                Address::from_str_const("BBScyDxva8QM4T2HvEQ4tTYNSX9PZAHsqQDgrjLWjGTH"),
                TOKEN_PROGRAM,
                2039280,
                include_bytes!("data/BBScyDxva8QM4T2HvEQ4tTYNSX9PZAHsqQDgrjLWjGTH.bin"),
            ),
            (
                Address::from_str_const("AgFdWGPStHAG2DqDYWz2BjCsuN2Qx6RxRZ3o4nfznXhR"),
                TOKEN_PROGRAM,
                2039280,
                include_bytes!("data/AgFdWGPStHAG2DqDYWz2BjCsuN2Qx6RxRZ3o4nfznXhR.bin"),
            ),
            (
                Address::from_str_const("7PTFJrLLmswuQBuqEXV5qE61YuFwdwetd5apE9erWc6r"),
                TOKEN_PROGRAM,
                1461600,
                include_bytes!("data/7PTFJrLLmswuQBuqEXV5qE61YuFwdwetd5apE9erWc6r.bin"),
            ),
        ],
    },
    Fixture {
        name: "token-swap-sol-usdt",
        slot: 483956505,
        epoch: 1120,
        unix_timestamp: 1797803258,
        accounts: &[
            (
                Address::from_str_const("HChRYaZ38LLk4CjZZrKJh6AYxfSSpoMUWkmi7My4xoMr"),
                PROGRAM,
                3145920,
                include_bytes!("data/HChRYaZ38LLk4CjZZrKJh6AYxfSSpoMUWkmi7My4xoMr.bin"),
            ),
            (
                Address::from_str_const("EJPN4HyyaTRTgWrg8KsSX7Px1e1LZ8g8NLyUfvwAgvCv"),
                TOKEN_PROGRAM,
                483875885,
                include_bytes!("data/EJPN4HyyaTRTgWrg8KsSX7Px1e1LZ8g8NLyUfvwAgvCv.bin"),
            ),
            (
                Address::from_str_const("33223mxBFmmwVxxbDAGrtiFLR3ftePtMydMFEF2YtQn2"),
                TOKEN_PROGRAM,
                2039285,
                include_bytes!("data/33223mxBFmmwVxxbDAGrtiFLR3ftePtMydMFEF2YtQn2.bin"),
            ),
            (
                Address::from_str_const("61H5x1o2nYCYSenR2nSrLQDsdweSqmk2pAMmYEFHxDyQ"),
                TOKEN_PROGRAM,
                1461600,
                include_bytes!("data/61H5x1o2nYCYSenR2nSrLQDsdweSqmk2pAMmYEFHxDyQ.bin"),
            ),
        ],
    },
    Fixture {
        name: "token-swap-thin",
        slot: 483957036,
        epoch: 1120,
        unix_timestamp: 1797803372,
        accounts: &[
            (
                Address::from_str_const("5AYrGfn7y7jX7nn1tvipmPNFr5nxZH61maDfMBQkt6Uw"),
                PROGRAM,
                3145920,
                include_bytes!("data/5AYrGfn7y7jX7nn1tvipmPNFr5nxZH61maDfMBQkt6Uw.bin"),
            ),
            (
                Address::from_str_const("CHPgTeqAMvx6uqFayPUNUiXy84dSvoCQE13e1dE4UTCi"),
                TOKEN_PROGRAM,
                2039280,
                include_bytes!("data/CHPgTeqAMvx6uqFayPUNUiXy84dSvoCQE13e1dE4UTCi.bin"),
            ),
            (
                Address::from_str_const("6DgF1TuEGKncn7FHcF74ohm1AwURhc21AdRMv3zN48sB"),
                TOKEN_PROGRAM,
                2039280,
                include_bytes!("data/6DgF1TuEGKncn7FHcF74ohm1AwURhc21AdRMv3zN48sB.bin"),
            ),
            (
                Address::from_str_const("9GKswPrK3UU92uBdjibYTguPqCXUE2SWNxqVKqp8tJzY"),
                TOKEN_PROGRAM,
                1461600,
                include_bytes!("data/9GKswPrK3UU92uBdjibYTguPqCXUE2SWNxqVKqp8tJzY.bin"),
            ),
        ],
    },
    Fixture {
        name: "token-swap-usdc-usdt",
        slot: 483956914,
        epoch: 1120,
        unix_timestamp: 1797803346,
        accounts: &[
            (
                Address::from_str_const("3JDYBMGi2gY4AWvCr9f1tCjkF5uwUCS3MLTiADZ4kZf7"),
                PROGRAM,
                3145920,
                include_bytes!("data/3JDYBMGi2gY4AWvCr9f1tCjkF5uwUCS3MLTiADZ4kZf7.bin"),
            ),
            (
                Address::from_str_const("7KgPhgb7uaSFWDrh9qF6UWrP64Kgn5pMDwVdZi3X5fN7"),
                TOKEN_PROGRAM,
                2039280,
                include_bytes!("data/7KgPhgb7uaSFWDrh9qF6UWrP64Kgn5pMDwVdZi3X5fN7.bin"),
            ),
            (
                Address::from_str_const("7SUN8YpJAt9GjyGKdWqyPZ3mH2jYgwuYNnRfXvui2xif"),
                TOKEN_PROGRAM,
                2039280,
                include_bytes!("data/7SUN8YpJAt9GjyGKdWqyPZ3mH2jYgwuYNnRfXvui2xif.bin"),
            ),
            (
                Address::from_str_const("E2w4meu62oGGTpv6zbJSxBgVzxFFExYoXHa8WdLWdagA"),
                TOKEN_PROGRAM,
                1461600,
                include_bytes!("data/E2w4meu62oGGTpv6zbJSxBgVzxFFExYoXHa8WdLWdagA.bin"),
            ),
        ],
    },
];

#[test]
fn exact_in_matches_the_amounts_the_program_debits_and_credits() {
    let rows = include_str!("data/swaps.in");
    assert_eq!(rows.lines().count(), 70);
    let mut left = 0;
    for fixture in FIXTURES {
        let chain = fixture.chain();
        let pool = SwapPool::at(MODULE, fixture.pool(), &chain).unwrap();
        let pair = pool.pair();
        let clock = fixture.clock();
        for row in rows.lines() {
            let fields: Vec<_> = row.split_ascii_whitespace().collect();
            if fields[0] != fixture.name {
                continue;
            }
            let input = if fields[1] == "true" {
                pair.base.mint
            } else {
                pair.quote.mint
            };
            let query = Query {
                accounts: &chain,
                clock: &clock,
                input,
                amount: fields[2].parse().unwrap(),
                mode: Mode::ExactIn,
                walk: Walk::WIDEST,
            };
            let got = pool.priced(&query);
            if fields[3] == "no_depth" {
                assert_eq!(got, Err(Refusal::NoDepth), "{row}");
            } else {
                let got = got.unwrap();
                assert_eq!(got.pays, fields[3].parse::<u64>().unwrap(), "{row}");
                let fees = got.trade_fee + got.owner_fee;
                assert_eq!(fees, fields[4].parse::<u64>().unwrap(), "{row}");
                assert_eq!(got.takes, fields[5].parse::<u64>().unwrap(), "{row}");
                // A swap that leaves some of its input was said to.
                if got.takes < query.amount {
                    assert_eq!(pool.keeps_input(&query), Kept::Dust, "{row}");
                    left += 1;
                }
            }
        }
    }
    assert_eq!(left, 31, "swaps that left some of their input");
}

#[test]
fn holds_the_module_contract() {
    MODULE.row().of(MODULE.info()).unwrap();
    for fixture in FIXTURES {
        let chain = fixture.chain();
        let clock = fixture.clock();
        let pool = MODULE
            .open(&Candidate::account(fixture.pool()), &chain)
            .unwrap();
        check::bytes(&MODULE, &*pool, &chain, &clock).unwrap();
        let pair = pool.pair();
        let amounts = [1, 1_000, 10_000, 1_000_000, 100_000_000];
        check::worked_out(&*pool, &amounts, &chain, &clock).unwrap();
        for (input, output) in [
            (pair.base.mint, pair.quote.mint),
            (pair.quote.mint, pair.base.mint),
        ] {
            check::spot(&*pool, &input, &amounts, Walk::WIDEST, &chain, &clock).unwrap();
            for amount in amounts {
                let q = Query {
                    accounts: &chain,
                    clock: &clock,
                    input,
                    amount,
                    mode: Mode::ExactIn,
                    walk: Walk::WIDEST,
                };
                if let Ok(quote) = pool.quote(&q) {
                    let trader = Address::new_from_array([50; 32]);
                    let recipient = Address::new_from_array([51; 32]);
                    let req = LegReq {
                        trader,
                        recipient: trader,
                        payer: trader,
                        input,
                        output,
                        amount_in: amount,
                        amount_out: quote.amount,
                        slippage_bps: 0,
                        mode: Mode::ExactIn,
                        walk_steps: None,
                        walk: Walk::WIDEST,
                    };
                    check::descriptor(&MODULE, &*pool, &req, &recipient, &chain, &clock).unwrap();
                }
            }
        }
    }
}
